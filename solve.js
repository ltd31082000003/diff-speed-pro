import { readFileSync } from 'node:fs';

const wasmBytes = readFileSync(new URL('./diff.wasm', import.meta.url));
const wasmModule = new WebAssembly.Module(wasmBytes);
const wasmInstance = new WebAssembly.Instance(wasmModule);
const { memory, wasm_alloc, wasm_free, diff_patch_wasm, process_cases_json_wasm } = wasmInstance.exports;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Preallocate 4 MiB scratch buffers once to avoid repeated allocations
let cap = 4 * 1024 * 1024;
let oldBufPtr = wasm_alloc(cap);
let newBufPtr = wasm_alloc(cap);
const outSlotPtr = wasm_alloc(4);

function ensureCapacity(bytesNeeded) {
  if (bytesNeeded > cap) {
    wasm_free(oldBufPtr, cap);
    wasm_free(newBufPtr, cap);
    cap = bytesNeeded + 1024 * 1024;
    oldBufPtr = wasm_alloc(cap);
    newBufPtr = wasm_alloc(cap);
  }
}

export function processCasesJsonBuffer(rawJsonBytes) {
  const ptr = wasm_alloc(rawJsonBytes.length);
  new Uint8Array(memory.buffer, ptr, rawJsonBytes.length).set(rawJsonBytes);
  const outLen = process_cases_json_wasm(ptr, rawJsonBytes.length, outSlotPtr);
  wasm_free(ptr, rawJsonBytes.length);
  if (outLen === 0) return null;
  const outPtr = new DataView(memory.buffer).getUint32(outSlotPtr, true);
  return new Uint8Array(memory.buffer, outPtr, outLen);
}

export function run(input) {
  if (input === null || typeof input !== 'object' || typeof input.old !== 'string' || typeof input.new !== 'string') {
    throw new TypeError('makefun-diff: the input is { old, new }, two strings');
  }

  const maxNeeded = Math.max(input.old.length, input.new.length) * 3 + 16;
  ensureCapacity(maxNeeded);

  const oldLen = encoder.encodeInto(input.old, new Uint8Array(memory.buffer, oldBufPtr, cap)).written;
  const newLen = encoder.encodeInto(input.new, new Uint8Array(memory.buffer, newBufPtr, cap)).written;

  const outLen = diff_patch_wasm(oldBufPtr, oldLen, newBufPtr, newLen, outSlotPtr);

  const view = new DataView(memory.buffer);
  const outPtr = view.getUint32(outSlotPtr, true);
  return decoder.decode(new Uint8Array(memory.buffer, outPtr, outLen));
}
