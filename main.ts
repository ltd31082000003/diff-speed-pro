import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setFlagsFromString } from 'node:v8';

setFlagsFromString('--no-incremental-marking');

const { run, processCasesJsonBuffer } = await import(new URL('./solve.js', import.meta.url).href);

const INPUT_DIR = process.env.MAKEFUN_INPUT_DIR ?? '/input';
const OUTPUT_DIR = process.env.MAKEFUN_OUTPUT_DIR ?? '/output';

const rawJson = new Uint8Array(readFileSync(join(INPUT_DIR, 'cases.json')));
const outView = processCasesJsonBuffer(rawJson);

if (outView !== null) {
  writeFileSync(join(OUTPUT_DIR, 'answers.json'), outView);
} else {
  const cases = JSON.parse(new TextDecoder().decode(rawJson));
  const answers = cases.map((c) => run(c.input));
  writeFileSync(join(OUTPUT_DIR, 'answers.json'), JSON.stringify(answers));
}
