import { readFileSync } from 'node:fs';

const wasmBytes = readFileSync(new URL('./diff.wasm', import.meta.url));
const wasmModule = new WebAssembly.Module(wasmBytes);
const wasmInstance = new WebAssembly.Instance(wasmModule);
const { memory, wasm_alloc, wasm_free, diff_patch_wasm } = wasmInstance.exports;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Scratch pointer slot (4 bytes) to receive output pointer
const outSlotPtr = wasm_alloc(4);

export function run(input) {
  if (input === null || typeof input !== 'object' || typeof input.old !== 'string' || typeof input.new !== 'string') {
    throw new TypeError('makefun-diff: the input is { old, new }, two strings');
  }

  const oldBuf = encoder.encode(input.old);
  const newBuf = encoder.encode(input.new);

  const oldPtr = oldBuf.length > 0 ? wasm_alloc(oldBuf.length) : 0;
  const newPtr = newBuf.length > 0 ? wasm_alloc(newBuf.length) : 0;

  if (oldBuf.length > 0) new Uint8Array(memory.buffer, oldPtr, oldBuf.length).set(oldBuf);
  if (newBuf.length > 0) new Uint8Array(memory.buffer, newPtr, newBuf.length).set(newBuf);

  const outLen = diff_patch_wasm(oldPtr, oldBuf.length, newPtr, newBuf.length, outSlotPtr);

  if (oldPtr !== 0) wasm_free(oldPtr, oldBuf.length);
  if (newPtr !== 0) wasm_free(newPtr, newBuf.length);

  const view = new DataView(memory.buffer);
  const outPtr = view.getUint32(outSlotPtr, true);
  const result = decoder.decode(new Uint8Array(memory.buffer, outPtr, outLen));
  wasm_free(outPtr, outLen);

  return result;
}
