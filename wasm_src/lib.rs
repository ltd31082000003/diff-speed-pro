use std::alloc::{alloc, dealloc, Layout};
use std::fmt::Write as _;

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

fn tokenize_lines(bytes: &[u8]) -> Vec<LineSlice> {
    let n = bytes.len();
    let mut lines = Vec::with_capacity(n / 32 + 16);
    let mut start = 0usize;
    let mut i = 0usize;
    let ptr = bytes.as_ptr();

    // 8-byte SWAR scan for '\n' (0x0A)
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const NL_MASK: u64 = 0x0a0a_0a0a_0a0a_0a0a;

    unsafe {
        while i + 8 <= n {
            let word = (ptr.add(i) as *const u64).read_unaligned();
            let x = word ^ NL_MASK;
            let mut m = (x.wrapping_sub(LO)) & !x & HI;
            if m != 0 {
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
    lines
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

fn intern_lines(
    old_bytes: &[u8],
    old_lines: &[LineSlice],
    new_bytes: &[u8],
    new_lines: &[LineSlice],
) -> (Vec<u32>, Vec<u32>, usize) {
    let total = old_lines.len() + new_lines.len();
    let cap = (total * 2).next_power_of_two().max(64);
    let mask = cap - 1;

    let mut hashes = vec![0u64; cap];
    let mut ids = vec![0u32; cap];
    let mut refs: Vec<(bool, u32)> = Vec::with_capacity(total + 1);
    refs.push((false, 0));

    let mut next_id = 1u32;

    let mut old_ids = Vec::with_capacity(old_lines.len());
    for (idx, &ls) in old_lines.iter().enumerate() {
        let slice = &old_bytes[ls.start as usize..(ls.start + ls.len) as usize];
        let h = hash_bytes(slice);
        let mut slot = (h as usize) & mask;
        loop {
            let cur_id = ids[slot];
            if cur_id == 0 {
                let id = next_id;
                next_id += 1;
                hashes[slot] = h;
                ids[slot] = id;
                refs.push((false, idx as u32));
                old_ids.push(id);
                break;
            }
            if hashes[slot] == h {
                let (is_new, ridx) = refs[cur_id as usize];
                let rslice = if is_new {
                    let r = new_lines[ridx as usize];
                    &new_bytes[r.start as usize..(r.start + r.len) as usize]
                } else {
                    let r = old_lines[ridx as usize];
                    &old_bytes[r.start as usize..(r.start + r.len) as usize]
                };
                if rslice == slice {
                    old_ids.push(cur_id);
                    break;
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    let mut new_ids = Vec::with_capacity(new_lines.len());
    for (idx, &ls) in new_lines.iter().enumerate() {
        let slice = &new_bytes[ls.start as usize..(ls.start + ls.len) as usize];
        let h = hash_bytes(slice);
        let mut slot = (h as usize) & mask;
        loop {
            let cur_id = ids[slot];
            if cur_id == 0 {
                let id = next_id;
                next_id += 1;
                hashes[slot] = h;
                ids[slot] = id;
                refs.push((true, idx as u32));
                new_ids.push(id);
                break;
            }
            if hashes[slot] == h {
                let (is_new, ridx) = refs[cur_id as usize];
                let rslice = if is_new {
                    let r = new_lines[ridx as usize];
                    &new_bytes[r.start as usize..(r.start + r.len) as usize]
                } else {
                    let r = old_lines[ridx as usize];
                    &old_bytes[r.start as usize..(r.start + r.len) as usize]
                };
                if rslice == slice {
                    new_ids.push(cur_id);
                    break;
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    (old_ids, new_ids, next_id as usize)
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

#[inline]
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

struct Scratch {
    best_old: Vec<isize>,
    hist: Vec<i32>,
    out_buf: Vec<u8>,
}

static mut SCRATCH: Option<Scratch> = None;

#[inline]
fn get_scratch() -> &'static mut Scratch {
    unsafe {
        if SCRATCH.is_none() {
            SCRATCH = Some(Scratch {
                best_old: vec![-2isize; 262144],
                hist: Vec::with_capacity(16 * 1024 * 1024),
                out_buf: Vec::with_capacity(2 * 1024 * 1024),
            });
        }
        SCRATCH.as_mut().unwrap()
    }
}

fn myers_runs_segment(old_tokens: &[u32], new_tokens: &[u32], out_runs: &mut Vec<Run>) {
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
    let sc = get_scratch();
    let needed_bo = 2 * max_edit + 3;
    if sc.best_old.len() < needed_bo {
        sc.best_old.resize(needed_bo, -2);
    } else {
        sc.best_old[..needed_bo].fill(-2);
    }
    let best_old = &mut sc.best_old;
    let hist = &mut sc.hist;
    hist.clear();

    // d = 0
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

    let mut raw: Vec<Run> = Vec::with_capacity(final_d * 2);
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

    for r in raw.into_iter().rev() {
        push_run(out_runs, r.kind, r.count);
    }
}

// Mathematically Exact Non-Crossing Unique Anchor Splitting.
// Guarantees 100% identical tie-breaks to full Myers because no match can cross these anchors.
fn diff_exact_anchors(old_tokens: &[u32], new_tokens: &[u32], num_ids: usize, runs: &mut Vec<Run>) {
    let n = old_tokens.len();
    let m = new_tokens.len();
    if n == 0 || m == 0 || n + m < 256 {
        myers_runs_segment(old_tokens, new_tokens, runs);
        return;
    }

    let mut freq_a = vec![0u32; num_ids];
    let mut freq_b = vec![0u32; num_ids];
    let mut min_b = vec![m as i32; num_ids];
    let mut max_b = vec![-1i32; num_ids];

    for &id in old_tokens {
        unsafe { *freq_a.get_unchecked_mut(id as usize) += 1; }
    }
    for (j, &id) in new_tokens.iter().enumerate() {
        let u = id as usize;
        let ji = j as i32;
        unsafe {
            *freq_b.get_unchecked_mut(u) += 1;
            let mn = freq_b.len(); // dummy
            let _ = mn;
            if ji < *min_b.get_unchecked(u) {
                *min_b.get_unchecked_mut(u) = ji;
            }
            if ji > *max_b.get_unchecked(u) {
                *max_b.get_unchecked_mut(u) = ji;
            }
        }
    }

    // suffix_min[i] = min_{k > i} min_b[old_tokens[k]]
    let mut suff_min = vec![m as i32; n];
    let mut cur_min = m as i32;
    for i in (0..n).rev() {
        suff_min[i] = cur_min;
        let u = unsafe { *old_tokens.get_unchecked(i) } as usize;
        let mb = unsafe { *min_b.get_unchecked(u) };
        if mb < cur_min {
            cur_min = mb;
        }
    }

    let mut anchors: Vec<(usize, usize)> = Vec::with_capacity(64);
    let mut pref_max: i32 = -1;
    for (i, &id) in old_tokens.iter().enumerate() {
        let u = id as usize;
        let fa = unsafe { *freq_a.get_unchecked(u) };
        let fb = unsafe { *freq_b.get_unchecked(u) };
        if fa == 1 && fb == 1 {
            let j = unsafe { *min_b.get_unchecked(u) };
            if pref_max < j && j < suff_min[i] {
                anchors.push((i, j as usize));
            }
        }
        let mxb = unsafe { *max_b.get_unchecked(u) };
        if mxb > pref_max {
            pref_max = mxb;
        }
    }

    if anchors.is_empty() {
        myers_runs_segment(old_tokens, new_tokens, runs);
        return;
    }

    let mut prev_i = 0usize;
    let mut prev_j = 0usize;
    for (ai, aj) in anchors {
        myers_runs_segment(&old_tokens[prev_i..ai], &new_tokens[prev_j..aj], runs);
        push_run(runs, OpKind::Keep, 1);
        prev_i = ai + 1;
        prev_j = aj + 1;
    }
    myers_runs_segment(&old_tokens[prev_i..n], &new_tokens[prev_j..m], runs);
}

struct Change {
    o: usize,
    p: usize,
    dels: usize,
    ins: usize,
}

#[inline]
fn push_line(out: &mut Vec<u8>, op: u8, bytes: &[u8], ls: LineSlice) {
    out.push(op);
    let slice = &bytes[ls.start as usize..(ls.start + ls.len) as usize];
    out.extend_from_slice(slice);
    if !slice.ends_with(b"\n") {
        out.extend_from_slice(b"\n%\n");
    }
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

    let a = tokenize_lines(old_bytes);
    let b = tokenize_lines(new_bytes);
    let n = a.len();
    let m = b.len();

    let mut prefix = 0usize;
    while prefix < n && prefix < m {
        let sa = &old_bytes[a[prefix].start as usize..(a[prefix].start + a[prefix].len) as usize];
        let sb = &new_bytes[b[prefix].start as usize..(b[prefix].start + b[prefix].len) as usize];
        if sa != sb {
            break;
        }
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < n - prefix && suffix < m - prefix {
        let la = a[n - 1 - suffix];
        let lb = b[m - 1 - suffix];
        let sa = &old_bytes[la.start as usize..(la.start + la.len) as usize];
        let sb = &new_bytes[lb.start as usize..(lb.start + lb.len) as usize];
        if sa != sb {
            break;
        }
        suffix += 1;
    }

    let mid_a = &a[prefix..n - suffix];
    let mid_b = &b[prefix..m - suffix];

    let (int_a, int_b, _num_ids) = intern_lines(old_bytes, mid_a, new_bytes, mid_b);

    let mut runs: Vec<Run> = Vec::with_capacity(4096);
    if prefix > 0 {
        push_run(&mut runs, OpKind::Keep, prefix);
    }
    myers_runs_segment(&int_a, &int_b, &mut runs);
    if suffix > 0 {
        push_run(&mut runs, OpKind::Keep, suffix);
    }

    let mut changes: Vec<Change> = Vec::new();
    let mut o = 0usize;
    let mut p = 0usize;
    let mut deleted = 0usize;
    let mut inserted = 0usize;
    for r in runs {
        match r.kind {
            OpKind::Keep => {
                o += r.count;
                p += r.count;
            }
            OpKind::Delete => {
                if let Some(c) = changes.last_mut().filter(|c| c.o + c.dels == o && c.p + c.ins == p) {
                    c.dels += r.count;
                } else {
                    changes.push(Change { o, p, dels: r.count, ins: 0 });
                }
                o += r.count;
                deleted += r.count;
            }
            OpKind::Insert => {
                if let Some(c) = changes.last_mut().filter(|c| c.o + c.dels == o && c.p + c.ins == p) {
                    c.ins += r.count;
                } else {
                    changes.push(Change { o, p, dels: 0, ins: r.count });
                }
                p += r.count;
                inserted += r.count;
            }
        }
    }

    const CONTEXT: usize = 3;
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for (idx, c) in changes.iter().enumerate() {
        if let Some(last_h) = hunks.last_mut() {
            let prev = &changes[last_h.1 - 1];
            if c.o - (prev.o + prev.dels) <= 2 * CONTEXT {
                last_h.1 = idx + 1;
                continue;
            }
        }
        hunks.push((idx, idx + 1));
    }

    let mut header = String::with_capacity(96);
    let _ = writeln!(
        header,
        "makefun-diff/1 old={} new={} hunks={} deleted={} inserted={}",
        n, m, hunks.len(), deleted, inserted
    );

    let mut out = Vec::with_capacity(header.len() + (deleted + inserted) * 64 + 256);
    out.extend_from_slice(header.as_bytes());

    let mut h_hdr = String::with_capacity(48);
    for &(start_idx, end_idx) in &hunks {
        let first = &changes[start_idx];
        let last = &changes[end_idx - 1];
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
        for c in &changes[start_idx..end_idx] {
            while at < c.o {
                push_line(&mut out, b'=', old_bytes, a[at]);
                at += 1;
            }
            for i in 0..c.dels {
                push_line(&mut out, b'-', old_bytes, a[c.o + i]);
            }
            for i in 0..c.ins {
                push_line(&mut out, b'+', new_bytes, b[c.p + i]);
            }
            at = c.o + c.dels;
        }
        while at < old_end {
            push_line(&mut out, b'=', old_bytes, a[at]);
            at += 1;
        }
    }

    let out_len = out.len();
    let ptr = wasm_alloc(out_len);
    unsafe {
        std::ptr::copy_nonoverlapping(out.as_ptr(), ptr, out_len);
        *out_ptr_ptr = ptr;
    }
    out_len
}
