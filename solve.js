/**
 * diff-speed-pro: High-performance drop-in Myers line diff solver for make.fun
 */

const FORMAT = 'makefun-diff/1';
const CONTEXT = 3;
const KEEP = '=';
const DELETE = '-';
const INSERT = '+';

function written(op, line) {
  return line.endsWith('\n') ? `${op}${line}` : `${op}${line}\n%\n`;
}

/**
 * Tokenize input text into lines, preserving exact line terminators.
 */
export function tokenize(text) {
  const parts = text.split('\n');
  const lines = [];
  const last = parts.length - 1;
  for (let i = 0; i < last; i++) {
    lines.push(`${parts[i]}\n`);
  }
  if (parts[last] !== '') {
    lines.push(parts[last]);
  }
  return lines;
}

/**
 * Myers greedy search over token slices using flat typed arrays for fast traceback.
 */
function fastMyers(oldTokens, newTokens) {
  const oldLen = oldTokens.length;
  const newLen = newTokens.length;

  if (oldLen === 0 && newLen === 0) {
    return [];
  }

  const maxEdit = oldLen + newLen;
  const offset = maxEdit + 1;
  const bestOldPos = new Int32Array(2 * maxEdit + 3).fill(-2);

  const historyOldPos = [];
  const historyDir = [];

  // d = 0 initial snake
  let oldPos0 = -1;
  const maxOld0 = oldLen < newLen ? oldLen - 1 : newLen - 1;
  while (oldPos0 < maxOld0 && oldTokens[oldPos0 + 1] === newTokens[oldPos0 + 1]) {
    oldPos0++;
  }
  bestOldPos[offset] = oldPos0;

  const h0 = new Int32Array(1);
  h0[0] = oldPos0;
  historyOldPos.push(h0);
  historyDir.push(new Uint8Array(1));

  if (oldPos0 + 1 >= oldLen && oldPos0 + 1 >= newLen) {
    return oldPos0 + 1 > 0 ? [{ kind: KEEP, count: oldPos0 + 1 }] : [];
  }

  let finalD = -1;
  let finalK = 0;
  let finalIdx = 0;

  outer: for (let d = 1; d <= maxEdit; d++) {
    const hOldPos = new Int32Array(d + 1);
    const hDir = new Uint8Array(d + 1);

    for (let k = -d; k <= d; k += 2) {
      const idx = (k + d) >> 1;
      const kMinus1 = offset + k - 1;
      const kPlus1 = offset + k + 1;

      const removeOldPos = bestOldPos[kMinus1];
      bestOldPos[kMinus1] = -2;

      const addOldPos = bestOldPos[kPlus1];

      const canRemove = removeOldPos >= -1 && (removeOldPos + 1 < oldLen);
      const canAdd = addOldPos >= -1 && (addOldPos - k < newLen);

      if (!canRemove && !canAdd) {
        bestOldPos[offset + k] = -2;
        hOldPos[idx] = -2;
        continue;
      }

      const byDeletion = canRemove ? removeOldPos + 1 : -2;
      const byInsertion = canAdd ? addOldPos : -2;

      let oldPos;
      let isDelete;
      if (byDeletion >= byInsertion) {
        oldPos = byDeletion;
        isDelete = 1;
      } else {
        oldPos = byInsertion;
        isDelete = 0;
      }

      // Precomputed bounds to eliminate dual bounds check in tight snake loop
      const maxOld = oldLen < newLen + k ? oldLen - 1 : newLen - 1 + k;
      const kOffset = -k;
      while (oldPos < maxOld && oldTokens[oldPos + 1] === newTokens[oldPos + 1 + kOffset]) {
        oldPos++;
      }

      bestOldPos[offset + k] = oldPos;
      hOldPos[idx] = oldPos;
      hDir[idx] = isDelete;

      if (oldPos + 1 >= oldLen && (oldPos + kOffset) + 1 >= newLen) {
        finalD = d;
        finalK = k;
        finalIdx = idx;
        historyOldPos.push(hOldPos);
        historyDir.push(hDir);
        break outer;
      }
    }
    historyOldPos.push(hOldPos);
    historyDir.push(hDir);
  }

  if (finalD === -1) {
    throw new Error('makefun-diff: search ended without reaching ends');
  }

  // Reconstruct edit runs backwards
  const rawComponents = [];
  let curD = finalD;
  let curK = finalK;
  let curIdx = finalIdx;

  while (curD > 0) {
    const isDelete = historyDir[curD][curIdx];
    const endOldPos = historyOldPos[curD][curIdx];

    const prevD = curD - 1;
    let prevIdx;
    let prevOldPos;

    if (isDelete === 1) {
      prevIdx = curIdx - 1;
      curK = curK - 1;
      prevOldPos = historyOldPos[prevD][prevIdx];
      const startOldPos = prevOldPos + 1;
      const common = endOldPos - startOldPos;
      if (common > 0) {
        rawComponents.push({ kind: KEEP, count: common });
      }
      rawComponents.push({ kind: DELETE, count: 1 });
    } else {
      prevIdx = curIdx;
      curK = curK + 1;
      prevOldPos = historyOldPos[prevD][prevIdx];
      const startOldPos = prevOldPos;
      const common = endOldPos - startOldPos;
      if (common > 0) {
        rawComponents.push({ kind: KEEP, count: common });
      }
      rawComponents.push({ kind: INSERT, count: 1 });
    }
    curD = prevD;
    curIdx = prevIdx;
  }

  const initialCommon = historyOldPos[0][0] + 1;
  if (initialCommon > 0) {
    rawComponents.push({ kind: KEEP, count: initialCommon });
  }

  rawComponents.reverse();

  // Consolidate adjacent components of identical kinds
  const runs = [];
  for (const c of rawComponents) {
    const last = runs.at(-1);
    if (last !== undefined && last.kind === c.kind) {
      last.count += c.count;
    } else {
      runs.push({ kind: c.kind, count: c.count });
    }
  }

  return runs;
}

/**
 * Produce the exact makefun-diff/1 formatted patch string.
 */
export function run(input) {
  if (input === null || typeof input !== 'object' || typeof input.old !== 'string' || typeof input.new !== 'string') {
    throw new TypeError('makefun-diff: the input is { old, new }, two strings');
  }

  const a = tokenize(input.old);
  const b = tokenize(input.new);
  const n = a.length;
  const m = b.length;

  let prefix = 0;
  while (prefix < n && prefix < m && a[prefix] === b[prefix]) {
    prefix++;
  }

  let suffix = 0;
  while (suffix < n - prefix && suffix < m - prefix && a[n - 1 - suffix] === b[m - 1 - suffix]) {
    suffix++;
  }

  const midALen = n - prefix - suffix;
  const midBLen = m - prefix - suffix;

  // Integer intern mapping for speed
  const map = new Map();
  let nextId = 1;
  const intA = new Int32Array(midALen);
  for (let i = 0; i < midALen; i++) {
    const line = a[prefix + i];
    let id = map.get(line);
    if (id === undefined) {
      id = nextId++;
      map.set(line, id);
    }
    intA[i] = id;
  }

  const intB = new Int32Array(midBLen);
  for (let i = 0; i < midBLen; i++) {
    const line = b[prefix + i];
    let id = map.get(line);
    if (id === undefined) {
      id = nextId++;
      map.set(line, id);
    }
    intB[i] = id;
  }

  const runs = [];
  if (prefix > 0) {
    runs.push({ kind: KEEP, count: prefix });
  }
  runs.push(...fastMyers(intA, intB));
  if (suffix > 0) {
    runs.push({ kind: KEEP, count: suffix });
  }

  const changes = [];
  let o = 0;
  let p = 0;
  let deleted = 0;
  let inserted = 0;
  for (const r of runs) {
    if (r.kind === KEEP) {
      o += r.count;
      p += r.count;
      continue;
    }
    let c = changes.at(-1);
    if (c === undefined || c.o + c.dels !== o || c.p + c.ins !== p) {
      c = { o, p, dels: 0, ins: 0 };
      changes.push(c);
    }
    if (r.kind === DELETE) {
      c.dels += r.count;
      o += r.count;
      deleted += r.count;
    } else {
      c.ins += r.count;
      p += r.count;
      inserted += r.count;
    }
  }

  const hunks = [];
  for (const c of changes) {
    const h = hunks.at(-1);
    const prev = h?.at(-1);
    if (prev !== undefined && c.o - (prev.o + prev.dels) <= 2 * CONTEXT) {
      h.push(c);
    } else {
      hunks.push([c]);
    }
  }

  const out = [`${FORMAT} old=${n} new=${m} hunks=${hunks.length} deleted=${deleted} inserted=${inserted}\n`];
  for (const h of hunks) {
    const first = h[0];
    const last = h.at(-1);
    const oldStart = Math.max(0, first.o - CONTEXT);
    const newStart = first.p - (first.o - oldStart);
    const after = Math.min(CONTEXT, n - (last.o + last.dels));
    const oldEnd = last.o + last.dels + after;
    const newEnd = last.p + last.ins + after;

    out.push(`@ ${oldStart + 1} ${oldEnd - oldStart} ${newStart + 1} ${newEnd - newStart}\n`);
    let at = oldStart;
    for (const c of h) {
      for (; at < c.o; at++) {
        out.push(written(KEEP, a[at]));
      }
      for (let i = 0; i < c.dels; i++) {
        out.push(written(DELETE, a[c.o + i]));
      }
      for (let i = 0; i < c.ins; i++) {
        out.push(written(INSERT, b[c.p + i]));
      }
      at = c.o + c.dels;
    }
    for (; at < oldEnd; at++) {
      out.push(written(KEEP, a[at]));
    }
  }

  return out.join('');
}
