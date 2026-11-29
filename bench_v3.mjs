import { readFileSync } from 'node:fs';
import { performance } from 'node:perf_hooks';
import { run } from './solve.js';

const cases = JSON.parse(readFileSync('C:/Users/Admin/.gemini/antigravity/scratch/diff-speed-01-run-20261126-kit/diff-speed-01-run-20261126-kit/practice/input/cases.json', 'utf8'));
const expected = JSON.parse(readFileSync('C:/Users/Admin/.gemini/antigravity/scratch/diff-speed-01-run-20261126-kit/diff-speed-01-run-20261126-kit/practice/reference/expected.json', 'utf8'));

// Warmup
run({ old: 'a\nb\n', new: 'a\nc\n' });

let totalMs = 0;
let allMatch = true;
for (let i = 0; i < cases.length; i++) {
  const t0 = performance.now();
  const got = run(cases[i].input);
  const dt = performance.now() - t0;
  totalMs += dt;
  const ok = got === expected.cases[i].output;
  if (!ok) allMatch = false;
  console.log(`${cases[i].id}: match=${ok}, time=${dt.toFixed(2)} ms`);
}
console.log(`ALL MATCH: ${allMatch} | TOTAL TIME: ${totalMs.toFixed(2)} ms`);
