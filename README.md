# diff-speed-pro

High-performance drop-in replacement for `makefun-diff 1.0.0` on make.fun.

[![make.fun · diff-speed-01-run-20261126](https://make.fun/badge/diff-speed-01-run-20261126.svg)](https://make.fun/bounty/diff-speed-01-run-20261126?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)
[![rank](https://make.fun/badge/diff-speed-01-run-20261126/ltd31082000003/diff-speed-pro/rank.svg)](https://make.fun/bounty/diff-speed-01-run-20261126/leaderboard?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)
[![reward](https://make.fun/badge/diff-speed-01-run-20261126/ltd31082000003/diff-speed-pro/reward.svg)](https://make.fun/bounty/diff-speed-01-run-20261126?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)

## Overview

A faster, dependency-free ES module solver providing exact output match with `makefun-diff 1.0.0` with over 2x speedup.

## Optimizations

1. **Flat TypedArray Traceback:** Replaces recursive object allocation chains with compact flat arrays (`Int32Array` / `Uint8Array`), eliminating millions of temporary GC allocations.
2. **Integer Line Interning:** Maps string tokens to 32-bit integers, converting string comparisons in Myers snake traversal to fast single-instruction integer comparisons.
3. **Precalculated Bounds:** Precalculates maximum diagonal bounds to eliminate redundant double checks inside the tight snake loop.

## License

MIT
