use std::alloc::{alloc, dealloc, Layout};
use std::fmt::Write as _;

const MIN_U: usize = 8;

#[no_mangle]
pub extern "C" fn wasm_alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let layout = Layout::from_size_align(size, 16).unwrap();
    unsafe { alloc(layout) }
}

#[no_mangle]
pub extern "C" fn wasm_free(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let layout = Layout::from_size_align(size, 16).unwrap();
    unsafe { dealloc(ptr, layout) }
}

#[derive(Clone, Copy)]
struct LineSlice {
    start: u32,
    len: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Keep,
    Delete,
    Insert,
}

#[derive(Clone, Copy)]
struct Run {
    kind: OpKind,
    count: usize,
}

struct Change {
    o: usize,
    p: usize,
    dels: usize,
    ins: usize,
}

struct Scratch {
    lines_a: Vec<LineSlice>,
    lines_b: Vec<LineSlice>,
    hashes: Vec<u64>,
    ids: Vec<u32>,
    refs: Vec<(bool, u32)>,
    old_ids: Vec<u32>,
    new_ids: Vec<u32>,

    freq_a: Vec<u32>,
    freq_b: Vec<u32>,
    pos_b: Vec<u32>,
    pairs: Vec<(u32, u32)>,
    tails: Vec<u32>,
    tail_idx: Vec<u32>,
    prev_link: Vec<u32>,
    in_lis: Vec<u8>,
    lis: Vec<(usize, usize)>,
    non_lis: Vec<(u32, u32)>,
    suff_min_nl: Vec<u32>,
    cuts: Vec<(usize, usize)>,

    runs: Vec<Run>,
    raw_runs: Vec<Run>,
    changes: Vec<Change>,
    hunks: Vec<(usize, usize)>,

    best_old: Vec<isize>,
    hist: Vec<i32>,
    d_meta: Vec<(usize, isize)>,
    scratch_v: Vec<isize>,

    old_raw_buf: Vec<u8>,
    new_raw_buf: Vec<u8>,
    out_buf: Vec<u8>,
    out_json_buf: Vec<u8>,
}

static mut SCRATCH: Option<Scratch> = None;

#[inline]
fn get_scratch() -> &'static mut Scratch {
    unsafe {
        if SCRATCH.is_none() {
            SCRATCH = Some(Scratch {
                lines_a: Vec::with_capacity(40960),
                lines_b: Vec::with_capacity(40960),
                hashes: vec![0u64; 131072],
                ids: vec![0u32; 131072],
                refs: Vec::with_capacity(65536),
                old_ids: Vec::with_capacity(40960),
                new_ids: Vec::with_capacity(40960),

                freq_a: Vec::with_capacity(65536),
                freq_b: Vec::with_capacity(65536),
                pos_b: Vec::with_capacity(65536),
                pairs: Vec::with_capacity(32768),
                tails: Vec::with_capacity(32768),
                tail_idx: Vec::with_capacity(32768),
                prev_link: Vec::with_capacity(32768),
                in_lis: Vec::with_capacity(32768),
                lis: Vec::with_capacity(32768),
                non_lis: Vec::with_capacity(2048),
                suff_min_nl: Vec::with_capacity(2048),
                cuts: Vec::with_capacity(2048),

                runs: Vec::with_capacity(8192),
                raw_runs: Vec::with_capacity(4096),
                changes: Vec::with_capacity(4096),
                hunks: Vec::with_capacity(2048),

                best_old: vec![-2isize; 262144],
                hist: Vec::with_capacity(256 * 1024),
                d_meta: Vec::with_capacity(8192),
                scratch_v: Vec::with_capacity(512),

                old_raw_buf: Vec::with_capacity(2 * 1024 * 1024),
                new_raw_buf: Vec::with_capacity(2 * 1024 * 1024),
                out_buf: Vec::with_capacity(2 * 1024 * 1024),
                out_json_buf: Vec::with_capacity(4 * 1024 * 1024),
            });
        }
        SCRATCH.as_mut().unwrap()
    }
}

fn tokenize_lines_into(bytes: &[u8], lines: &mut Vec<LineSlice>) {
    lines.clear();
    let n = bytes.len();
    let cap_need = n / 24 + 16;
    if lines.capacity() < cap_need {
        lines.reserve(cap_need - lines.capacity());
    }
    let mut start = 0usize;
    let mut i = 0usize;
    let ptr = bytes.as_ptr();

    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const NL_MASK: u64 = 0x0a0a_0a0a_0a0a_0a0a;

    unsafe {
        while i + 8 <= n {
            let word = (ptr.add(i) as *const u64).read_unaligned();
            let x = word ^ NL_MASK;
            let mut m = (x.wrapping_sub(LO)) & !x & HI;
            while m != 0 {
                let tz = m.trailing_zeros() as usize;
                let pos = i + (tz >> 3);
                lines.push(LineSlice {
                    start: start as u32,
                    len: (pos + 1 - start) as u32,
                });
                start = pos + 1;
                m &= m - 1;
            }
            i += 8;
        }
        while i < n {
            if *ptr.add(i) == b'\n' {
                lines.push(LineSlice {
                    start: start as u32,
                    len: (i + 1 - start) as u32,
                });
                start = i + 1;
            }
            i += 1;
        }
    }
    if start < n {
        lines.push(LineSlice {
            start: start as u32,
            len: (n - start) as u32,
        });
    }
}

#[inline]
fn hash_bytes(b: &[u8]) -> u64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    let len = b.len();
    let ptr = b.as_ptr();
    let mut i = 0usize;
    unsafe {
        while i + 8 <= len {
            let w = (ptr.add(i) as *const u64).read_unaligned();
            h = (h ^ w).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            i += 8;
        }
        while i < len {
            h = (h ^ (*ptr.add(i) as u64)).wrapping_mul(0x94d0_49bb_1331_11eb);
            i += 1;
        }
    }
    h ^ (h >> 30)
}

fn intern_lines_into(
    old_bytes: &[u8],
    old_lines: &[LineSlice],
    new_bytes: &[u8],
    new_lines: &[LineSlice],
    sc: &mut Scratch,
) -> usize {
    let total = old_lines.len() + new_lines.len();
    let cap = (total * 2).next_power_of_two().max(64);
    let mask = cap - 1;

    if sc.hashes.len() < cap {
        sc.hashes.resize(cap, 0);
        sc.ids.resize(cap, 0);
    } else {
        sc.ids[..cap].fill(0);
    }

    let hashes = &mut sc.hashes;
    let ids = &mut sc.ids;
    let refs = &mut sc.refs;
    refs.clear();
    refs.push((false, 0));

    let old_ids = &mut sc.old_ids;
    let new_ids = &mut sc.new_ids;
    old_ids.clear();
    new_ids.clear();

    let mut next_id = 1u32;

    for (idx, &ls) in old_lines.iter().enumerate() {
        let slice = unsafe { old_bytes.get_unchecked(ls.start as usize..(ls.start + ls.len) as usize) };
        let h = hash_bytes(slice);
        let mut slot = (h as usize) & mask;
        loop {
            let cur_id = unsafe { *ids.get_unchecked(slot) };
            if cur_id == 0 {
                let id = next_id;
                next_id += 1;
                unsafe {
                    *hashes.get_unchecked_mut(slot) = h;
                    *ids.get_unchecked_mut(slot) = id;
                }
                refs.push((false, idx as u32));
                old_ids.push(id);
                break;
            }
            if unsafe { *hashes.get_unchecked(slot) } == h {
                let (_, ridx) = unsafe { *refs.get_unchecked(cur_id as usize) };
                let r = unsafe { *old_lines.get_unchecked(ridx as usize) };
                let rslice = unsafe { old_bytes.get_unchecked(r.start as usize..(r.start + r.len) as usize) };
                if rslice == slice {
                    old_ids.push(cur_id);
                    break;
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    for (idx, &ls) in new_lines.iter().enumerate() {
        let slice = unsafe { new_bytes.get_unchecked(ls.start as usize..(ls.start + ls.len) as usize) };
        let h = hash_bytes(slice);
        let mut slot = (h as usize) & mask;
        loop {
            let cur_id = unsafe { *ids.get_unchecked(slot) };
            if cur_id == 0 {
                let id = next_id;
                next_id += 1;
                unsafe {
                    *hashes.get_unchecked_mut(slot) = h;
                    *ids.get_unchecked_mut(slot) = id;
                }
                refs.push((true, idx as u32));
                new_ids.push(id);
                break;
            }
            if unsafe { *hashes.get_unchecked(slot) } == h {
                let (is_new, ridx) = unsafe { *refs.get_unchecked(cur_id as usize) };
                let rslice = if is_new {
                    let r = unsafe { *new_lines.get_unchecked(ridx as usize) };
                    unsafe { new_bytes.get_unchecked(r.start as usize..(r.start + r.len) as usize) }
                } else {
                    let r = unsafe { *old_lines.get_unchecked(ridx as usize) };
                    unsafe { old_bytes.get_unchecked(r.start as usize..(r.start + r.len) as usize) }
                };
                if rslice == slice {
                    new_ids.push(cur_id);
                    break;
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    next_id as usize
}

#[inline(always)]
fn push_run(runs: &mut Vec<Run>, kind: OpKind, count: usize) {
    if count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.kind == kind {
            last.count += count;
            return;
        }
    }
    runs.push(Run { kind, count });
}

fn myers_runs_segment(
    old_tokens: &[u32],
    new_tokens: &[u32],
    best_old: &mut Vec<isize>,
    hist: &mut Vec<i32>,
    raw: &mut Vec<Run>,
    out_runs: &mut Vec<Run>,
) {
    let old_len = old_tokens.len() as isize;
    let new_len = new_tokens.len() as isize;
    if old_len == 0 && new_len == 0 {
        return;
    }
    if old_len == 0 {
        push_run(out_runs, OpKind::Insert, new_len as usize);
        return;
    }
    if new_len == 0 {
        push_run(out_runs, OpKind::Delete, old_len as usize);
        return;
    }

    let max_edit = (old_len + new_len) as usize;
    let offset = (max_edit + 1) as isize;
    let needed_bo = 2 * max_edit + 3;
    if best_old.len() < needed_bo {
        best_old.fill(-2);
        best_old.resize(needed_bo, -2);
    } else {
        best_old[..needed_bo].fill(-2);
    }
    hist.clear();

    let mut old_pos0: isize = -1;
    let max_old0 = (old_len.min(new_len)) - 1;
    unsafe {
        let op = old_tokens.as_ptr();
        let np = new_tokens.as_ptr();
        while old_pos0 < max_old0 && *op.offset(old_pos0 + 1) == *np.offset(old_pos0 + 1) {
            old_pos0 += 1;
        }
    }
    best_old[offset as usize] = old_pos0;
    hist.push((old_pos0 as i32) << 1);

    if old_pos0 + 1 >= old_len && old_pos0 + 1 >= new_len {
        if old_pos0 + 1 > 0 {
            push_run(out_runs, OpKind::Keep, (old_pos0 + 1) as usize);
        }
        return;
    }

    let mut final_d = 0usize;
    let mut final_idx = 0usize;

    unsafe {
        let op = old_tokens.as_ptr();
        let np = new_tokens.as_ptr();
        let bo = best_old.as_mut_ptr();

        'outer: for d in 1..=max_edit {
            let d_isize = d as isize;
            let needed = d + 1;
            if hist.capacity() - hist.len() < needed {
                hist.reserve(needed.max(hist.len()));
            }
            let h_ptr = hist.as_mut_ptr().add(hist.len());
            let mut h_idx = 0usize;

            let mut k = -d_isize;
            while k <= d_isize {
                let k_minus1 = offset + k - 1;
                let k_plus1 = offset + k + 1;

                let remove_old = *bo.offset(k_minus1);
                *bo.offset(k_minus1) = -2;
                let add_old = *bo.offset(k_plus1);

                let can_remove = remove_old >= -1 && (remove_old + 1 < old_len);
                let can_add = add_old >= -1 && (add_old - k < new_len);

                if !can_remove && !can_add {
                    *bo.offset(offset + k) = -2;
                    *h_ptr.add(h_idx) = -4;
                    h_idx += 1;
                    k += 2;
                    continue;
                }

                let by_del = if can_remove { remove_old + 1 } else { -2 };
                let by_ins = if can_add { add_old } else { -2 };

                let (mut old_pos, is_del) = if by_del >= by_ins {
                    (by_del, 1i32)
                } else {
                    (by_ins, 0i32)
                };

                let max_old = (old_len.min(new_len + k)) - 1;
                let np_k = np.offset(-k);
                while old_pos < max_old && *op.offset(old_pos + 1) == *np_k.offset(old_pos + 1) {
                    old_pos += 1;
                }

                *bo.offset(offset + k) = old_pos;
                *h_ptr.add(h_idx) = ((old_pos as i32) << 1) | is_del;
                h_idx += 1;

                if old_pos + 1 >= old_len && (old_pos - k + 1) >= new_len {
                    hist.set_len(hist.len() + h_idx);
                    final_d = d;
                    final_idx = ((k + d_isize) >> 1) as usize;
                    break 'outer;
                }

                k += 2;
            }
            hist.set_len(hist.len() + h_idx);
        }
    }

    raw.clear();
    let mut cur_d = final_d;
    let mut cur_idx = final_idx;

    while cur_d > 0 {
        let cur_base = (cur_d * (cur_d + 1)) >> 1;
        let packed = unsafe { *hist.get_unchecked(cur_base + cur_idx) };
        let is_del = packed & 1;
        let end_old = (packed >> 1) as isize;
        let prev_d = cur_d - 1;
        let prev_base = (prev_d * (prev_d + 1)) >> 1;

        if is_del == 1 {
            let prev_idx = cur_idx - 1;
            let prev_old = (unsafe { *hist.get_unchecked(prev_base + prev_idx) } >> 1) as isize;
            let common = end_old - (prev_old + 1);
            if common > 0 {
                raw.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            raw.push(Run { kind: OpKind::Delete, count: 1 });
            cur_idx = prev_idx;
        } else {
            let prev_idx = cur_idx;
            let prev_old = (unsafe { *hist.get_unchecked(prev_base + prev_idx) } >> 1) as isize;
            let common = end_old - prev_old;
            if common > 0 {
                raw.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            raw.push(Run { kind: OpKind::Insert, count: 1 });
            cur_idx = prev_idx;
        }
        cur_d = prev_d;
    }

    let initial_common = ((hist[0] >> 1) as isize) + 1;
    if initial_common > 0 {
        raw.push(Run { kind: OpKind::Keep, count: initial_common as usize });
    }

    for i in (0..raw.len()).rev() {
        let r = unsafe { *raw.get_unchecked(i) };
        push_run(out_runs, r.kind, r.count);
    }
}

fn myers_dist_only(a: &[u32], b: &[u32], scratch_v: &mut Vec<isize>) -> usize {
    let n = a.len() as isize;
    let m = b.len() as isize;
    if n == 0 {
        return m as usize;
    }
    if m == 0 {
        return n as usize;
    }
    let max_d = (n + m) as usize;
    let off = (max_d + 1) as isize;
    let need = 2 * max_d + 3;
    if scratch_v.len() < need {
        scratch_v.fill(-2);
        scratch_v.resize(need, -2);
    } else {
        scratch_v[..need].fill(-2);
    }
    let v = scratch_v.as_mut_ptr();
    let ap = a.as_ptr();
    let bp = b.as_ptr();

    unsafe {
        let mut x0: isize = -1;
        let max_x0 = n.min(m) - 1;
        while x0 < max_x0 && *ap.offset(x0 + 1) == *bp.offset(x0 + 1) {
            x0 += 1;
        }
        *v.offset(off) = x0;
        if x0 + 1 >= n && x0 + 1 >= m {
            return 0;
        }
        for d in 1..=max_d {
            let di = d as isize;
            let mut k = -di;
            while k <= di {
                let rem = *v.offset(off + k - 1);
                let add = *v.offset(off + k + 1);
                let can_rem = rem >= -1 && rem + 1 < n;
                let can_add = add >= -1 && add - k < m;
                if !can_rem && !can_add {
                    *v.offset(off + k) = -2;
                    k += 2;
                    continue;
                }
                let by_del = if can_rem { rem + 1 } else { -2 };
                let by_ins = if can_add { add } else { -2 };
                let mut x = if by_del >= by_ins { by_del } else { by_ins };
                let mx = n.min(m + k) - 1;
                let bp_k = bp.offset(-k);
                while x < mx && *ap.offset(x + 1) == *bp_k.offset(x + 1) {
                    x += 1;
                }
                *v.offset(off + k) = x;
                if x + 1 >= n && x - k + 1 >= m {
                    return d;
                }
                k += 2;
            }
        }
    }
    max_d
}

fn myers_diamond_fallback(sc: &mut Scratch) {
    let old_tokens = unsafe { std::slice::from_raw_parts(sc.old_ids.as_ptr(), sc.old_ids.len()) };
    let new_tokens = unsafe { std::slice::from_raw_parts(sc.new_ids.as_ptr(), sc.new_ids.len()) };
    let n_usize = old_tokens.len();
    let m_usize = new_tokens.len();

    let mut u_lis = 0usize;
    let mut pi = 0usize;
    let mut pj = 0usize;
    for &(ai, aj) in &sc.lis {
        u_lis += myers_dist_only(&old_tokens[pi..ai], &new_tokens[pj..aj], &mut sc.scratch_v);
        pi = ai + 1;
        pj = aj + 1;
    }
    u_lis += myers_dist_only(&old_tokens[pi..n_usize], &new_tokens[pj..m_usize], &mut sc.scratch_v);

    let old_len = n_usize as isize;
    let new_len = m_usize as isize;
    let target_k = old_len - new_len;
    let u_isize = u_lis as isize;

    let max_edit = n_usize + m_usize;
    let offset = (max_edit + 1) as isize;
    let needed_bo = 2 * max_edit + 3;
    if sc.best_old.len() < needed_bo {
        sc.best_old.fill(-2);
        sc.best_old.resize(needed_bo, -2);
    } else {
        sc.best_old[..needed_bo].fill(-2);
    }
    let best_old = &mut sc.best_old;
    let hist = &mut sc.hist;
    let d_meta = &mut sc.d_meta;
    hist.clear();
    d_meta.clear();

    let mut old_pos0: isize = -1;
    let max_old0 = (old_len.min(new_len)) - 1;
    unsafe {
        let op = old_tokens.as_ptr();
        let np = new_tokens.as_ptr();
        while old_pos0 < max_old0 && *op.offset(old_pos0 + 1) == *np.offset(old_pos0 + 1) {
            old_pos0 += 1;
        }
    }
    best_old[offset as usize] = old_pos0;
    d_meta.push((0, 0));
    hist.push((old_pos0 as i32) << 1);

    if old_pos0 + 1 >= old_len && old_pos0 + 1 >= new_len {
        if old_pos0 + 1 > 0 {
            push_run(&mut sc.runs, OpKind::Keep, (old_pos0 + 1) as usize);
        }
        return;
    }

    let mut final_d = 0usize;
    let mut final_idx = 0usize;
    let mut prev_k_lo = 0isize;
    let mut prev_k_hi = 0isize;

    unsafe {
        let op = old_tokens.as_ptr();
        let np = new_tokens.as_ptr();
        let bo = best_old.as_mut_ptr();

        'outer: for d in 1..=u_lis {
            let d_isize = d as isize;
            let rem_steps = u_isize - d_isize;

            let mut k_lo = (-d_isize).max(target_k - rem_steps).max(prev_k_lo - 1);
            let mut k_hi = d_isize.min(target_k + rem_steps).min(prev_k_hi + 1);
            if ((k_lo ^ d_isize) & 1) != 0 {
                k_lo += 1;
            }
            if ((k_hi ^ d_isize) & 1) != 0 {
                k_hi -= 1;
            }
            if k_lo > k_hi {
                break;
            }

            let count = ((k_hi - k_lo) >> 1) as usize + 1;
            if hist.capacity() - hist.len() < count {
                hist.reserve(count.max(hist.len()));
            }
            let h_base = hist.len();
            d_meta.push((h_base, k_lo));
            let h_ptr = hist.as_mut_ptr().add(h_base);
            let mut h_idx = 0usize;

            let mut k = k_lo;
            while k <= k_hi {
                let k_minus1 = offset + k - 1;
                let k_plus1 = offset + k + 1;
                let remove_old = *bo.offset(k_minus1);
                let add_old = *bo.offset(k_plus1);

                let can_remove = remove_old >= -1 && (remove_old + 1 < old_len);
                let can_add = add_old >= -1 && (add_old - k < new_len);

                if !can_remove && !can_add {
                    *bo.offset(offset + k) = -2;
                    *h_ptr.add(h_idx) = -4;
                    h_idx += 1;
                    k += 2;
                    continue;
                }

                let by_del = if can_remove { remove_old + 1 } else { -2 };
                let by_ins = if can_add { add_old } else { -2 };
                let (mut old_pos, is_del) = if by_del >= by_ins { (by_del, 1i32) } else { (by_ins, 0i32) };

                let max_old = (old_len.min(new_len + k)) - 1;
                let np_k = np.offset(-k);
                while old_pos < max_old && *op.offset(old_pos + 1) == *np_k.offset(old_pos + 1) {
                    old_pos += 1;
                }

                *bo.offset(offset + k) = old_pos;
                *h_ptr.add(h_idx) = ((old_pos as i32) << 1) | is_del;
                h_idx += 1;

                if old_pos + 1 >= old_len && (old_pos - k + 1) >= new_len {
                    hist.set_len(h_base + h_idx);
                    final_d = d;
                    final_idx = ((k - k_lo) >> 1) as usize;
                    break 'outer;
                }

                k += 2;
            }
            hist.set_len(h_base + h_idx);

            let mut pk = prev_k_lo;
            while pk <= prev_k_hi {
                *bo.offset(offset + pk) = -2;
                pk += 2;
            }
            prev_k_lo = k_lo;
            prev_k_hi = k_hi;
        }
    }

    if final_d == 0 {
        myers_runs_segment(old_tokens, new_tokens, &mut sc.best_old, &mut sc.hist, &mut sc.raw_runs, &mut sc.runs);
        return;
    }

    sc.raw_runs.clear();
    let mut cur_d = final_d;
    let mut cur_idx = final_idx;

    while cur_d > 0 {
        let (cur_base, cur_k_lo) = unsafe { *d_meta.get_unchecked(cur_d) };
        let packed = unsafe { *hist.get_unchecked(cur_base + cur_idx) };
        let is_del = packed & 1;
        let end_old = (packed >> 1) as isize;
        let cur_k = cur_k_lo + ((cur_idx as isize) << 1);

        let prev_d = cur_d - 1;
        let (prev_base, prev_k_lo) = unsafe { *d_meta.get_unchecked(prev_d) };

        if is_del == 1 {
            let prev_k = cur_k - 1;
            let prev_idx = ((prev_k - prev_k_lo) >> 1) as usize;
            let prev_old = (unsafe { *hist.get_unchecked(prev_base + prev_idx) } >> 1) as isize;
            let common = end_old - (prev_old + 1);
            if common > 0 {
                sc.raw_runs.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            sc.raw_runs.push(Run { kind: OpKind::Delete, count: 1 });
            cur_idx = prev_idx;
        } else {
            let prev_k = cur_k + 1;
            let prev_idx = ((prev_k - prev_k_lo) >> 1) as usize;
            let prev_old = (unsafe { *hist.get_unchecked(prev_base + prev_idx) } >> 1) as isize;
            let common = end_old - prev_old;
            if common > 0 {
                sc.raw_runs.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            sc.raw_runs.push(Run { kind: OpKind::Insert, count: 1 });
            cur_idx = prev_idx;
        }
        cur_d = prev_d;
    }

    let initial_common = ((hist[0] >> 1) as isize) + 1;
    if initial_common > 0 {
        sc.raw_runs.push(Run { kind: OpKind::Keep, count: initial_common as usize });
    }

    for i in (0..sc.raw_runs.len()).rev() {
        let r = unsafe { *sc.raw_runs.get_unchecked(i) };
        push_run(&mut sc.runs, r.kind, r.count);
    }
}

fn myers_snake_cuts(num_ids: usize, sc: &mut Scratch) {
    let n_usize = sc.old_ids.len();
    let m_usize = sc.new_ids.len();
    let old_tokens = unsafe { std::slice::from_raw_parts(sc.old_ids.as_ptr(), n_usize) };
    let new_tokens = unsafe { std::slice::from_raw_parts(sc.new_ids.as_ptr(), m_usize) };

    if n_usize == 0 || m_usize == 0 || n_usize + m_usize < 256 {
        myers_runs_segment(old_tokens, new_tokens, &mut sc.best_old, &mut sc.hist, &mut sc.raw_runs, &mut sc.runs);
        return;
    }

    if sc.freq_a.len() < num_ids {
        sc.freq_a.resize(num_ids, 0);
        sc.freq_b.resize(num_ids, 0);
        sc.pos_b.resize(num_ids, 0);
    } else {
        sc.freq_a[..num_ids].fill(0);
        sc.freq_b[..num_ids].fill(0);
    }

    for &id in old_tokens {
        unsafe { *sc.freq_a.get_unchecked_mut(id as usize) += 1; }
    }
    for (j, &id) in new_tokens.iter().enumerate() {
        let u = id as usize;
        unsafe {
            *sc.freq_b.get_unchecked_mut(u) += 1;
            *sc.pos_b.get_unchecked_mut(u) = j as u32;
        }
    }

    sc.pairs.clear();
    for (i, &id) in old_tokens.iter().enumerate() {
        let u = id as usize;
        if unsafe { *sc.freq_a.get_unchecked(u) == 1 && *sc.freq_b.get_unchecked(u) == 1 } {
            sc.pairs.push((i as u32, unsafe { *sc.pos_b.get_unchecked(u) }));
        }
    }
    if sc.pairs.is_empty() {
        myers_runs_segment(old_tokens, new_tokens, &mut sc.best_old, &mut sc.hist, &mut sc.raw_runs, &mut sc.runs);
        return;
    }

    let p_len = sc.pairs.len();
    sc.tails.clear();
    sc.tail_idx.clear();
    if sc.prev_link.len() < p_len {
        sc.prev_link.resize(p_len, u32::MAX);
    } else {
        sc.prev_link[..p_len].fill(u32::MAX);
    }
    if sc.in_lis.len() < p_len {
        sc.in_lis.resize(p_len, 0);
    } else {
        sc.in_lis[..p_len].fill(0);
    }

    for (idx, &(_, j)) in sc.pairs.iter().enumerate() {
        let pos = sc.tails.partition_point(|&t| t < j);
        if pos == sc.tails.len() {
            sc.tails.push(j);
            sc.tail_idx.push(idx as u32);
        } else {
            sc.tails[pos] = j;
            sc.tail_idx[pos] = idx as u32;
        }
        if pos > 0 {
            sc.prev_link[idx] = sc.tail_idx[pos - 1];
        }
    }

    sc.lis.clear();
    let mut cur_link = *sc.tail_idx.last().unwrap();
    while cur_link != u32::MAX {
        let ci = cur_link as usize;
        sc.in_lis[ci] = 1;
        let p = sc.pairs[ci];
        sc.lis.push((p.0 as usize, p.1 as usize));
        cur_link = sc.prev_link[ci];
    }
    sc.lis.reverse();

    // Non-LIS unique pairs (moved-block crossing guard)
    sc.non_lis.clear();
    for (idx, &(pi, pj)) in sc.pairs.iter().enumerate() {
        if sc.in_lis[idx] == 0 {
            sc.non_lis.push((pi, pj));
        }
    }

    let nl_len = sc.non_lis.len();
    sc.suff_min_nl.clear();
    if nl_len > 0 {
        sc.suff_min_nl.resize(nl_len, u32::MAX);
        let mut cur_min = u32::MAX;
        for k in (0..nl_len).rev() {
            let jv = sc.non_lis[k].1;
            if jv < cur_min {
                cur_min = jv;
            }
            sc.suff_min_nl[k] = cur_min;
        }
    }

    sc.cuts.clear();
    let mut nl_ptr = 0usize;
    let mut cur_pref_max: i64 = -1;

    let lis_len = sc.lis.len();
    let mut r = 0usize;
    while r < lis_len {
        let mut end = r;
        let diag = (sc.lis[r].0 as isize) - (sc.lis[r].1 as isize);
        while end + 1 < lis_len && ((sc.lis[end + 1].0 as isize) - (sc.lis[end + 1].1 as isize)) == diag {
            let mut ok = true;
            for x in (sc.lis[end].0 + 1)..sc.lis[end + 1].0 {
                if unsafe { *old_tokens.get_unchecked(x) != *new_tokens.get_unchecked((x as isize - diag) as usize) } {
                    ok = false;
                    break;
                }
            }
            if !ok {
                break;
            }
            end += 1;
        }

        if end - r + 1 >= MIN_U {
            let mid = (r + end) >> 1;
            let (mid_i, mid_j) = sc.lis[mid];
            while nl_ptr < nl_len && (sc.non_lis[nl_ptr].0 as usize) < mid_i {
                let jv = sc.non_lis[nl_ptr].1 as i64;
                if jv > cur_pref_max {
                    cur_pref_max = jv;
                }
                nl_ptr += 1;
            }
            let suff_min = if nl_ptr < nl_len { sc.suff_min_nl[nl_ptr] as i64 } else { i64::MAX };
            let mj = mid_j as i64;
            if cur_pref_max < mj && mj < suff_min {
                sc.cuts.push((mid_i, mid_j));
            }
        }
        r = end + 1;
    }

    if sc.cuts.is_empty() {
        myers_diamond_fallback(sc);
        return;
    }

    let mut pi = 0usize;
    let mut pj = 0usize;
    let cuts_slice = unsafe { std::slice::from_raw_parts(sc.cuts.as_ptr(), sc.cuts.len()) };
    for &(ai, aj) in cuts_slice {
        myers_runs_segment(
            &old_tokens[pi..ai],
            &new_tokens[pj..aj],
            &mut sc.best_old,
            &mut sc.hist,
            &mut sc.raw_runs,
            &mut sc.runs,
        );
        push_run(&mut sc.runs, OpKind::Keep, 1);
        pi = ai + 1;
        pj = aj + 1;
    }
    myers_runs_segment(
        &old_tokens[pi..n_usize],
        &new_tokens[pj..m_usize],
        &mut sc.best_old,
        &mut sc.hist,
        &mut sc.raw_runs,
        &mut sc.runs,
    );
}

#[inline(always)]
fn push_line_raw(out: &mut Vec<u8>, op: u8, bytes: &[u8], ls: LineSlice) {
    out.push(op);
    let slice = unsafe { bytes.get_unchecked(ls.start as usize..(ls.start + ls.len) as usize) };
    out.extend_from_slice(slice);
    if !slice.ends_with(b"\n") {
        out.extend_from_slice(b"\n%\n");
    }
}

#[inline(always)]
fn push_json_escaped_bytes(out: &mut Vec<u8>, src: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in src {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            0..=0x1f => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0xf) as usize]);
            }
            _ => out.push(b),
        }
    }
}

#[inline(always)]
fn push_line_json_escaped(out: &mut Vec<u8>, op: u8, bytes: &[u8], ls: LineSlice) {
    out.push(op);
    let slice = unsafe { bytes.get_unchecked(ls.start as usize..(ls.start + ls.len) as usize) };
    push_json_escaped_bytes(out, slice);
    if !slice.ends_with(b"\n") {
        out.extend_from_slice(b"\\n%\\n");
    }
}

fn diff_bytes_core(old_bytes: &[u8], new_bytes: &[u8], sc: &mut Scratch) -> (usize, usize, usize, usize) {
    let lines_a_ptr = &mut sc.lines_a as *mut Vec<LineSlice>;
    let lines_b_ptr = &mut sc.lines_b as *mut Vec<LineSlice>;
    unsafe {
        tokenize_lines_into(old_bytes, &mut *lines_a_ptr);
        tokenize_lines_into(new_bytes, &mut *lines_b_ptr);
    }
    let a = unsafe { std::slice::from_raw_parts(sc.lines_a.as_ptr(), sc.lines_a.len()) };
    let b = unsafe { std::slice::from_raw_parts(sc.lines_b.as_ptr(), sc.lines_b.len()) };
    let n = a.len();
    let m = b.len();

    let mut prefix = 0usize;
    while prefix < n && prefix < m {
        let sa = unsafe { old_bytes.get_unchecked(a[prefix].start as usize..(a[prefix].start + a[prefix].len) as usize) };
        let sb = unsafe { new_bytes.get_unchecked(b[prefix].start as usize..(b[prefix].start + b[prefix].len) as usize) };
        if sa != sb {
            break;
        }
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < n - prefix && suffix < m - prefix {
        let la = a[n - 1 - suffix];
        let lb = b[m - 1 - suffix];
        let sa = unsafe { old_bytes.get_unchecked(la.start as usize..(la.start + la.len) as usize) };
        let sb = unsafe { new_bytes.get_unchecked(lb.start as usize..(lb.start + lb.len) as usize) };
        if sa != sb {
            break;
        }
        suffix += 1;
    }

    let mid_a = &a[prefix..n - suffix];
    let mid_b = &b[prefix..m - suffix];
    let num_ids = intern_lines_into(old_bytes, mid_a, new_bytes, mid_b, sc);

    sc.runs.clear();
    if prefix > 0 {
        push_run(&mut sc.runs, OpKind::Keep, prefix);
    }
    myers_snake_cuts(num_ids, sc);
    if suffix > 0 {
        push_run(&mut sc.runs, OpKind::Keep, suffix);
    }

    sc.changes.clear();
    let mut o = 0usize;
    let mut p = 0usize;
    let mut deleted = 0usize;
    let mut inserted = 0usize;
    for idx in 0..sc.runs.len() {
        let r = unsafe { *sc.runs.get_unchecked(idx) };
        match r.kind {
            OpKind::Keep => {
                o += r.count;
                p += r.count;
            }
            OpKind::Delete => {
                if let Some(c) = sc.changes.last_mut().filter(|c| c.o + c.dels == o && c.p + c.ins == p) {
                    c.dels += r.count;
                } else {
                    sc.changes.push(Change { o, p, dels: r.count, ins: 0 });
                }
                o += r.count;
                deleted += r.count;
            }
            OpKind::Insert => {
                if let Some(c) = sc.changes.last_mut().filter(|c| c.o + c.dels == o && c.p + c.ins == p) {
                    c.ins += r.count;
                } else {
                    sc.changes.push(Change { o, p, dels: 0, ins: r.count });
                }
                p += r.count;
                inserted += r.count;
            }
        }
    }

    const CONTEXT: usize = 3;
    sc.hunks.clear();
    for (idx, c) in sc.changes.iter().enumerate() {
        if let Some(last_h) = sc.hunks.last_mut() {
            let prev = &sc.changes[last_h.1 - 1];
            if c.o - (prev.o + prev.dels) <= 2 * CONTEXT {
                last_h.1 = idx + 1;
                continue;
            }
        }
        sc.hunks.push((idx, idx + 1));
    }

    (n, m, deleted, inserted)
}

fn diff_bytes_to_patch(old_bytes: &[u8], new_bytes: &[u8], sc: &mut Scratch) {
    let (n, m, deleted, inserted) = diff_bytes_core(old_bytes, new_bytes, sc);
    let out = unsafe { &mut *(&mut sc.out_buf as *mut Vec<u8>) };
    out.clear();

    let mut header = String::with_capacity(96);
    let _ = writeln!(
        header,
        "makefun-diff/1 old={} new={} hunks={} deleted={} inserted={}",
        n, m, sc.hunks.len(), deleted, inserted
    );

    out.reserve(header.len() + (deleted + inserted) * 64 + 256);
    out.extend_from_slice(header.as_bytes());

    const CONTEXT: usize = 3;
    let a = &sc.lines_a;
    let b = &sc.lines_b;
    let mut h_hdr = String::with_capacity(48);
    for &(start_idx, end_idx) in &sc.hunks {
        let first = &sc.changes[start_idx];
        let last = &sc.changes[end_idx - 1];
        let old_start = first.o.saturating_sub(CONTEXT);
        let new_start = first.p - (first.o - old_start);
        let after = CONTEXT.min(n - (last.o + last.dels));
        let old_end = last.o + last.dels + after;
        let new_end = last.p + last.ins + after;

        h_hdr.clear();
        let _ = writeln!(
            h_hdr,
            "@ {} {} {} {}",
            old_start + 1,
            old_end - old_start,
            new_start + 1,
            new_end - new_start
        );
        out.extend_from_slice(h_hdr.as_bytes());

        let mut at = old_start;
        for c in &sc.changes[start_idx..end_idx] {
            while at < c.o {
                push_line_raw(out, b'=', old_bytes, a[at]);
                at += 1;
            }
            for i in 0..c.dels {
                push_line_raw(out, b'-', old_bytes, a[c.o + i]);
            }
            for i in 0..c.ins {
                push_line_raw(out, b'+', new_bytes, b[c.p + i]);
            }
            at = c.o + c.dels;
        }
        while at < old_end {
            push_line_raw(out, b'=', old_bytes, a[at]);
            at += 1;
        }
    }
}

fn diff_bytes_to_json_escaped(old_bytes: &[u8], new_bytes: &[u8], sc: &mut Scratch) {
    let (n, m, deleted, inserted) = diff_bytes_core(old_bytes, new_bytes, sc);
    let out = unsafe { &mut *(&mut sc.out_json_buf as *mut Vec<u8>) };

    let mut header = String::with_capacity(96);
    let _ = write!(
        header,
        "\"makefun-diff/1 old={} new={} hunks={} deleted={} inserted={}\\n",
        n, m, sc.hunks.len(), deleted, inserted
    );
    out.reserve(header.len() + (deleted + inserted) * 64 + 256);
    out.extend_from_slice(header.as_bytes());

    const CONTEXT: usize = 3;
    let a = &sc.lines_a;
    let b = &sc.lines_b;
    let mut h_hdr = String::with_capacity(48);
    for &(start_idx, end_idx) in &sc.hunks {
        let first = &sc.changes[start_idx];
        let last = &sc.changes[end_idx - 1];
        let old_start = first.o.saturating_sub(CONTEXT);
        let new_start = first.p - (first.o - old_start);
        let after = CONTEXT.min(n - (last.o + last.dels));
        let old_end = last.o + last.dels + after;
        let new_end = last.p + last.ins + after;

        h_hdr.clear();
        let _ = write!(
            h_hdr,
            "@ {} {} {} {}\\n",
            old_start + 1,
            old_end - old_start,
            new_start + 1,
            new_end - new_start
        );
        out.extend_from_slice(h_hdr.as_bytes());

        let mut at = old_start;
        for c in &sc.changes[start_idx..end_idx] {
            while at < c.o {
                push_line_json_escaped(out, b'=', old_bytes, a[at]);
                at += 1;
            }
            for i in 0..c.dels {
                push_line_json_escaped(out, b'-', old_bytes, a[c.o + i]);
            }
            for i in 0..c.ins {
                push_line_json_escaped(out, b'+', new_bytes, b[c.p + i]);
            }
            at = c.o + c.dels;
        }
        while at < old_end {
            push_line_json_escaped(out, b'=', old_bytes, a[at]);
            at += 1;
        }
    }
    out.push(b'"');
}

#[inline]
fn hex_val(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

fn parse_hex4(s: &[u8]) -> Option<u32> {
    if s.len() < 4 {
        return None;
    }
    Some((hex_val(s[0])? << 12) | (hex_val(s[1])? << 8) | (hex_val(s[2])? << 4) | hex_val(s[3])?)
}

fn unescape_json_str(src: &[u8], dst: &mut Vec<u8>) -> bool {
    dst.clear();
    dst.reserve(src.len());
    let mut i = 0usize;
    let n = src.len();
    let ptr = src.as_ptr();
    while i < n {
        let mut run_start = i;
        while i < n && unsafe { *ptr.add(i) } != b'\\' {
            i += 1;
        }
        if i > run_start {
            dst.extend_from_slice(&src[run_start..i]);
        }
        if i >= n {
            break;
        }
        i += 1;
        if i >= n {
            return false;
        }
        let esc = unsafe { *ptr.add(i) };
        i += 1;
        match esc {
            b'"' => dst.push(b'"'),
            b'\\' => dst.push(b'\\'),
            b'/' => dst.push(b'/'),
            b'b' => dst.push(0x08),
            b'f' => dst.push(0x0c),
            b'n' => dst.push(b'\n'),
            b'r' => dst.push(b'\r'),
            b't' => dst.push(b'\t'),
            b'u' => {
                let Some(code) = parse_hex4(&src[i..]) else { return false; };
                i += 4;
                if (0xD800..=0xDBFF).contains(&code) {
                    if i + 6 <= n && src[i] == b'\\' && src[i + 1] == b'u' {
                        if let Some(low) = parse_hex4(&src[i + 2..]) {
                            if (0xDC00..=0xDFFF).contains(&low) {
                                i += 6;
                                let cp = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    let mut buf = [0u8; 4];
                                    dst.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                                    continue;
                                }
                            }
                        }
                    }
                    return false;
                } else if (0xDC00..=0xDFFF).contains(&code) {
                    return false;
                } else if let Some(ch) = char::from_u32(code) {
                    let mut buf = [0u8; 4];
                    dst.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        let _ = &mut run_start;
    }
    true
}

#[inline]
fn skip_ws(buf: &[u8], mut i: usize) -> usize {
    let n = buf.len();
    while i < n {
        let c = unsafe { *buf.get_unchecked(i) };
        if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' {
            i += 1;
        } else {
            break;
        }
    }
    i
}

#[inline]
fn scan_string_end(buf: &[u8], mut i: usize) -> isize {
    let n = buf.len();
    i += 1;
    while i < n {
        let c = unsafe { *buf.get_unchecked(i) };
        if c == b'"' {
            return i as isize;
        }
        if c == b'\\' {
            i += 2;
        } else {
            i += 1;
        }
    }
    -1
}

fn skip_json_value(buf: &[u8], mut i: usize) -> Option<usize> {
    let n = buf.len();
    i = skip_ws(buf, i);
    if i >= n {
        return None;
    }
    let c = buf[i];
    if c == b'"' {
        let end = scan_string_end(buf, i);
        return if end < 0 { None } else { Some((end as usize) + 1) };
    }
    if c == b'{' || c == b'[' {
        let mut depth = 0i32;
        while i < n {
            let ch = buf[i];
            if ch == b'"' {
                let end = scan_string_end(buf, i);
                if end < 0 {
                    return None;
                }
                i = (end as usize) + 1;
                continue;
            }
            if ch == b'{' || ch == b'[' {
                depth += 1;
            } else if ch == b'}' || ch == b']' {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            i += 1;
        }
        return None;
    }
    while i < n {
        let ch = buf[i];
        if ch == b',' || ch == b'}' || ch == b']' || ch == b' ' || ch == b'\t' || ch == b'\n' || ch == b'\r' {
            break;
        }
        i += 1;
    }
    Some(i)
}

#[no_mangle]
pub extern "C" fn process_cases_json_wasm(
    json_ptr: *const u8,
    json_len: usize,
    out_ptr_ptr: *mut *mut u8,
) -> usize {
    let buf = unsafe { std::slice::from_raw_parts(json_ptr, json_len) };
    let n = buf.len();
    let sc = get_scratch();
    sc.out_json_buf.clear();
    sc.out_json_buf.push(b'[');

    let mut i = skip_ws(buf, 0);
    if i >= n || buf[i] != b'[' {
        return 0;
    }
    i = skip_ws(buf, i + 1);
    if i < n && buf[i] == b']' {
        sc.out_json_buf.push(b']');
        unsafe { *out_ptr_ptr = sc.out_json_buf.as_mut_ptr(); }
        return sc.out_json_buf.len();
    }

    let mut case_idx = 0usize;
    while i < n {
        i = skip_ws(buf, i);
        if i >= n || buf[i] != b'{' {
            return 0;
        }
        i = skip_ws(buf, i + 1);
        let mut old_start: Option<usize> = None;
        let mut old_end: usize = 0;
        let mut new_start: Option<usize> = None;
        let mut new_end: usize = 0;

        while i < n && buf[i] != b'}' {
            i = skip_ws(buf, i);
            if i >= n || buf[i] != b'"' {
                return 0;
            }
            let k_start = i + 1;
            let k_end_i = scan_string_end(buf, i);
            if k_end_i < 0 {
                return 0;
            }
            let k_end = k_end_i as usize;
            let is_input = &buf[k_start..k_end] == b"input";
            i = skip_ws(buf, k_end + 1);
            if i >= n || buf[i] != b':' {
                return 0;
            }
            i = skip_ws(buf, i + 1);

            if is_input && i < n && buf[i] == b'{' {
                i = skip_ws(buf, i + 1);
                while i < n && buf[i] != b'}' {
                    i = skip_ws(buf, i);
                    if i >= n || buf[i] != b'"' {
                        return 0;
                    }
                    let ik_start = i + 1;
                    let ik_end_i = scan_string_end(buf, i);
                    if ik_end_i < 0 {
                        return 0;
                    }
                    let ik_end = ik_end_i as usize;
                    let key_slice = &buf[ik_start..ik_end];
                    let is_old = key_slice == b"old";
                    let is_new = key_slice == b"new";
                    i = skip_ws(buf, ik_end + 1);
                    if i >= n || buf[i] != b':' {
                        return 0;
                    }
                    i = skip_ws(buf, i + 1);
                    if (is_old || is_new) && i < n && buf[i] == b'"' {
                        let v_start = i + 1;
                        let v_end_i = scan_string_end(buf, i);
                        if v_end_i < 0 {
                            return 0;
                        }
                        let v_end = v_end_i as usize;
                        if is_old {
                            old_start = Some(v_start);
                            old_end = v_end;
                        } else {
                            new_start = Some(v_start);
                            new_end = v_end;
                        }
                        i = v_end + 1;
                    } else {
                        let Some(next_i) = skip_json_value(buf, i) else { return 0; };
                        i = next_i;
                    }
                    i = skip_ws(buf, i);
                    if i < n && buf[i] == b',' {
                        i += 1;
                    }
                }
                if i >= n || buf[i] != b'}' {
                    return 0;
                }
                i += 1;
            } else {
                let Some(next_i) = skip_json_value(buf, i) else { return 0; };
                i = next_i;
            }
            i = skip_ws(buf, i);
            if i < n && buf[i] == b',' {
                i += 1;
            }
        }
        if i >= n || buf[i] != b'}' {
            return 0;
        }
        i += 1;

        let (Some(os), Some(ns)) = (old_start, new_start) else {
            return 0;
        };
        if case_idx > 0 {
            sc.out_json_buf.push(b',');
        }
        if !unescape_json_str(&buf[os..old_end], &mut sc.old_raw_buf) {
            return 0;
        }
        if !unescape_json_str(&buf[ns..new_end], &mut sc.new_raw_buf) {
            return 0;
        }
        let old_bytes = unsafe { std::slice::from_raw_parts(sc.old_raw_buf.as_ptr(), sc.old_raw_buf.len()) };
        let new_bytes = unsafe { std::slice::from_raw_parts(sc.new_raw_buf.as_ptr(), sc.new_raw_buf.len()) };
        diff_bytes_to_json_escaped(old_bytes, new_bytes, sc);

        case_idx += 1;
        i = skip_ws(buf, i);
        if i < n && buf[i] == b',' {
            i += 1;
            continue;
        }
        if i < n && buf[i] == b']' {
            break;
        }
        return 0;
    }

    sc.out_json_buf.push(b']');
    unsafe {
        *out_ptr_ptr = sc.out_json_buf.as_mut_ptr();
    }
    sc.out_json_buf.len()
}

#[no_mangle]
pub extern "C" fn diff_patch_wasm(
    old_ptr: *const u8,
    old_len: usize,
    new_ptr: *const u8,
    new_len: usize,
    out_ptr_ptr: *mut *mut u8,
) -> usize {
    let old_bytes = unsafe { std::slice::from_raw_parts(old_ptr, old_len) };
    let new_bytes = unsafe { std::slice::from_raw_parts(new_ptr, new_len) };

    let sc = get_scratch();
    diff_bytes_to_patch(old_bytes, new_bytes, sc);

    unsafe {
        *out_ptr_ptr = sc.out_buf.as_mut_ptr();
    }
    sc.out_buf.len()
}
