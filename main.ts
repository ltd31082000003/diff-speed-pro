import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setFlagsFromString } from 'node:v8';

setFlagsFromString('--no-incremental-marking');

const { run, stageRawBytes, freeRawBytes, runRawJsonSlice } = await import(new URL('./solve.js', import.meta.url).href);

const INPUT_DIR = process.env.MAKEFUN_INPUT_DIR ?? '/input';
const OUTPUT_DIR = process.env.MAKEFUN_OUTPUT_DIR ?? '/output';

const rawJson = new Uint8Array(readFileSync(join(INPUT_DIR, 'cases.json')));
const len = rawJson.length;

function skipWs(buf, i) {
  while (i < len) {
    const c = buf[i];
    if (c === 32 || c === 9 || c === 10 || c === 13) i++;
    else break;
  }
  return i;
}

function scanStringEnd(buf, i) {
  // buf[i] is opening '"'; returns index of closing '"'
  i++;
  while (i < len) {
    const c = buf[i];
    if (c === 34) return i;
    if (c === 92) i += 2;
    else i++;
  }
  return -1;
}

function skipValue(buf, i) {
  i = skipWs(buf, i);
  const c = buf[i];
  if (c === 34) return scanStringEnd(buf, i) + 1;
  if (c === 123 || c === 91) {
    let depth = 0;
    while (i < len) {
      const ch = buf[i];
      if (ch === 34) {
        i = scanStringEnd(buf, i) + 1;
        continue;
      }
      if (ch === 123 || ch === 91) depth++;
      else if (ch === 125 || ch === 93) {
        depth--;
        if (depth === 0) return i + 1;
      }
      i++;
    }
    return len;
  }
  while (i < len) {
    const ch = buf[i];
    if (ch === 44 || ch === 125 || ch === 93 || ch === 32 || ch === 9 || ch === 10 || ch === 13) break;
    i++;
  }
  return i;
}

function parseTopCases(buf) {
  const cases = [];
  let i = skipWs(buf, 0);
  if (buf[i] !== 91) return null; // '['
  i = skipWs(buf, i + 1);
  if (buf[i] === 93) return cases;

  while (i < len) {
    i = skipWs(buf, i);
    const objStart = i;
    if (buf[i] !== 123) return null; // '{'
    i = skipWs(buf, i + 1);
    let oldStart = -1, oldEnd = -1, newStart = -1, newEnd = -1;

    while (i < len && buf[i] !== 125) {
      i = skipWs(buf, i);
      if (buf[i] !== 34) return null;
      const kStart = i + 1;
      const kEnd = scanStringEnd(buf, i);
      const isInput = kEnd - kStart === 5
        && buf[kStart] === 105 && buf[kStart + 1] === 110 && buf[kStart + 2] === 112
        && buf[kStart + 3] === 117 && buf[kStart + 4] === 116;
      i = skipWs(buf, kEnd + 1);
      if (buf[i] !== 58) return null; // ':'
      i = skipWs(buf, i + 1);

      if (isInput && buf[i] === 123) {
        i = skipWs(buf, i + 1);
        while (i < len && buf[i] !== 125) {
          i = skipWs(buf, i);
          if (buf[i] !== 34) return null;
          const ikStart = i + 1;
          const ikEnd = scanStringEnd(buf, i);
          const ikLen = ikEnd - ikStart;
          const isOld = ikLen === 3 && buf[ikStart] === 111 && buf[ikStart + 1] === 108 && buf[ikStart + 2] === 100;
          const isNew = ikLen === 3 && buf[ikStart] === 110 && buf[ikStart + 1] === 101 && buf[ikStart + 2] === 119;
          i = skipWs(buf, ikEnd + 1);
          if (buf[i] !== 58) return null;
          i = skipWs(buf, i + 1);
          if ((isOld || isNew) && buf[i] === 34) {
            const vStart = i + 1;
            const vEnd = scanStringEnd(buf, i);
            if (isOld) { oldStart = vStart; oldEnd = vEnd; }
            else { newStart = vStart; newEnd = vEnd; }
            i = vEnd + 1;
          } else {
            i = skipValue(buf, i);
          }
          i = skipWs(buf, i);
          if (buf[i] === 44) i++;
        }
        if (buf[i] !== 125) return null;
        i++;
      } else {
        i = skipValue(buf, i);
      }
      i = skipWs(buf, i);
      if (buf[i] === 44) i++;
    }
    if (buf[i] !== 125) return null;
    const objEnd = i + 1;
    cases.push({ objStart, objEnd, oldStart, oldEnd, newStart, newEnd });
    i = skipWs(buf, objEnd);
    if (buf[i] === 44) { i++; continue; }
    if (buf[i] === 93) break;
    return null;
  }
  return cases;
}

const parsedCases = parseTopCases(rawJson);
if (parsedCases === null) {
  const cases = JSON.parse(new TextDecoder().decode(rawJson));
  const answers = cases.map((c) => run(c.input));
  writeFileSync(join(OUTPUT_DIR, 'answers.json'), JSON.stringify(answers));
} else {
  const jsonPtr = stageRawBytes(rawJson);
  const parts = [Uint8Array.of(91)];
  let totalBytes = 1;
  const dec = new TextDecoder();
  const enc = new TextEncoder();

  for (let idx = 0; idx < parsedCases.length; idx++) {
    if (idx > 0) {
      parts.push(Uint8Array.of(44));
      totalBytes += 1;
    }
    const c = parsedCases[idx];
    let outSlice = null;
    if (c.oldStart >= 0 && c.newStart >= 0) {
      outSlice = runRawJsonSlice(jsonPtr, c.oldStart, c.oldEnd, c.newStart, c.newEnd);
    }
    if (outSlice === null) {
      const obj = JSON.parse(dec.decode(rawJson.subarray(c.objStart, c.objEnd)));
      outSlice = enc.encode(JSON.stringify(run(obj.input)));
    }
    parts.push(outSlice);
    totalBytes += outSlice.length;
  }
  freeRawBytes(jsonPtr, rawJson.length);

  parts.push(Uint8Array.of(93));
  totalBytes += 1;

  const outBuf = new Uint8Array(totalBytes);
  let offset = 0;
  for (const p of parts) {
    outBuf.set(p, offset);
    offset += p.length;
  }
  writeFileSync(join(OUTPUT_DIR, 'answers.json'), outBuf);
}
