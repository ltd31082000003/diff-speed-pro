# diff-speed-pro

High-performance drop-in replacement for `makefun-diff 1.0.0` on make.fun.

[![make.fun status](https://make.fun/api/competitions/diff-speed-01-run-20261126/badge/status)](https://make.fun/c/diff-speed-01-run-20261126)
[![make.fun grade](https://make.fun/api/competitions/diff-speed-01-run-20261126/badge/grade/ltd31082000003/diff-speed-pro)](https://make.fun/c/diff-speed-01-run-20261126)
[![make.fun round](https://make.fun/api/competitions/diff-speed-01-run-20261126/badge/round)](https://make.fun/c/diff-speed-01-run-20261126)

## Architecture & Optimizations

1. **Flat TypedArray Traceback:**
   Replaces recursive object allocation chains with compact flat arrays (`Int32Array` / `Uint8Array`), eliminating millions of temporary GC allocations during Myers search.

2. **Integer Line Interning:**
   Maps string tokens to 32-bit integers, converting string comparisons in Myers snake traversal to fast single-instruction integer comparisons.

3. **Optimized Boundary Checks:**
   Precalculates maximum diagonal bounds to eliminate redundant double checks inside the inner loop.

4. **Zero-overhead formatting:**
   Constructs `makefun-diff/1` compliant patch format with exact hunk grouping and character-level fidelity.

## License

MIT
