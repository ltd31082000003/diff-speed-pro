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
    let mut lines = Vec::with_capacity(bytes.len() / 32 + 16);
    let mut start = 0usize;
    let n = bytes.len();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            lines.push(LineSlice {
                start: start as u32,
                len: (i + 1 - start) as u32,
            });
            start = i + 1;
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
    let mut h: u64 = 0xcbf29ce484222325;
    for &byte in b {
        h ^= byte as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// Open-addressed hash table mapping unique lines to sequential u32 IDs
fn intern_lines(
    old_bytes: &[u8],
    old_lines: &[LineSlice],
    new_bytes: &[u8],
    new_lines: &[LineSlice],
) -> (Vec<u32>, Vec<u32>) {
    let total = old_lines.len() + new_lines.len();
    let cap = (total * 2).next_power_of_two().max(64);
    let mask = cap - 1;

    // Slot stores: (hash, id, is_new_flag_and_idx)
    // id == 0 means empty
    let mut hashes = vec![0u64; cap];
    let mut ids = vec![0u32; cap];
    let mut refs: Vec<(bool, u32)> = Vec::with_capacity(total + 1);
    refs.push((false, 0)); // dummy index 0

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

    (old_ids, new_ids)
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

fn myers_runs(old_tokens: &[u32], new_tokens: &[u32]) -> Vec<Run> {
    let old_len = old_tokens.len() as isize;
    let new_len = new_tokens.len() as isize;
    if old_len == 0 && new_len == 0 {
        return Vec::new();
    }

    let max_edit = (old_len + new_len) as usize;
    let offset = (max_edit + 1) as isize;
    let mut best_old = vec![-2isize; 2 * max_edit + 3];

    // Flattened history across d steps: pre-reserve 8M entries to avoid repeated reallocs
    let mut hist_old: Vec<i32> = Vec::with_capacity(8_000_000);
    let mut hist_dir: Vec<u8> = Vec::with_capacity(8_000_000);

    // d = 0
    let mut old_pos0: isize = -1;
    let max_old0 = (old_len.min(new_len)) - 1;
    while old_pos0 < max_old0 && old_tokens[(old_pos0 + 1) as usize] == new_tokens[(old_pos0 + 1) as usize] {
        old_pos0 += 1;
    }
    best_old[offset as usize] = old_pos0;
    hist_old.push(old_pos0 as i32);
    hist_dir.push(0);

    if old_pos0 + 1 >= old_len && old_pos0 + 1 >= new_len {
        return if old_pos0 + 1 > 0 {
            vec![Run { kind: OpKind::Keep, count: (old_pos0 + 1) as usize }]
        } else {
            Vec::new()
        };
    }

    let mut final_d = 0usize;
    let mut final_idx = 0usize;

    'outer: for d in 1..=max_edit {
        let d_isize = d as isize;
        let mut k = -d_isize;
        while k <= d_isize {
            let k_minus1 = (offset + k - 1) as usize;
            let k_plus1 = (offset + k + 1) as usize;

            let remove_old = best_old[k_minus1];
            best_old[k_minus1] = -2;
            let add_old = best_old[k_plus1];

            let can_remove = remove_old >= -1 && (remove_old + 1 < old_len);
            let can_add = add_old >= -1 && (add_old - k < new_len);

            if !can_remove && !can_add {
                best_old[(offset + k) as usize] = -2;
                hist_old.push(-2);
                hist_dir.push(0);
                k += 2;
                continue;
            }

            let by_del = if can_remove { remove_old + 1 } else { -2 };
            let by_ins = if can_add { add_old } else { -2 };

            let (mut old_pos, is_del) = if by_del >= by_ins {
                (by_del, 1u8)
            } else {
                (by_ins, 0u8)
            };

            let max_old = (old_len.min(new_len + k)) - 1;
            while old_pos < max_old && old_tokens[(old_pos + 1) as usize] == new_tokens[(old_pos + 1 - k) as usize] {
                old_pos += 1;
            }

            best_old[(offset + k) as usize] = old_pos;
            hist_old.push(old_pos as i32);
            hist_dir.push(is_del);

            if old_pos + 1 >= old_len && (old_pos - k + 1) >= new_len {
                final_d = d;
                final_idx = ((k + d_isize) >> 1) as usize;
                break 'outer;
            }

            k += 2;
        }
    }

    // Traceback
    let mut raw: Vec<Run> = Vec::with_capacity(final_d * 2);
    let mut cur_d = final_d;
    let mut cur_idx = final_idx;

    while cur_d > 0 {
        let cur_base = (cur_d * (cur_d + 1)) >> 1;
        let is_del = hist_dir[cur_base + cur_idx];
        let end_old = hist_old[cur_base + cur_idx] as isize;
        let prev_d = cur_d - 1;
        let prev_base = (prev_d * (prev_d + 1)) >> 1;

        if is_del == 1 {
            let prev_idx = cur_idx - 1;
            let prev_old = hist_old[prev_base + prev_idx] as isize;
            let common = end_old - (prev_old + 1);
            if common > 0 {
                raw.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            raw.push(Run { kind: OpKind::Delete, count: 1 });
            cur_idx = prev_idx;
        } else {
            let prev_idx = cur_idx;
            let prev_old = hist_old[prev_base + prev_idx] as isize;
            let common = end_old - prev_old;
            if common > 0 {
                raw.push(Run { kind: OpKind::Keep, count: common as usize });
            }
            raw.push(Run { kind: OpKind::Insert, count: 1 });
            cur_idx = prev_idx;
        }
        cur_d = prev_d;
    }

    let initial_common = (hist_old[0] as isize) + 1;
    if initial_common > 0 {
        raw.push(Run { kind: OpKind::Keep, count: initial_common as usize });
    }

    raw.reverse();
    let mut runs: Vec<Run> = Vec::with_capacity(raw.len());
    for r in raw {
        if let Some(last) = runs.last_mut() {
            if last.kind == r.kind {
                last.count += r.count;
                continue;
            }
        }
        runs.push(r);
    }
    runs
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

    let (int_a, int_b) = intern_lines(old_bytes, mid_a, new_bytes, mid_b);
    let mid_runs = myers_runs(&int_a, &int_b);

    let mut runs: Vec<Run> = Vec::with_capacity(mid_runs.len() + 2);
    if prefix > 0 {
        runs.push(Run { kind: OpKind::Keep, count: prefix });
    }
    runs.extend_from_slice(&mid_runs);
    if suffix > 0 {
        runs.push(Run { kind: OpKind::Keep, count: suffix });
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
