# Optimization Log

| Issue | Location | Estimated gain | Risk | Test command | Baseline | Result | Status |
|---|---|---:|---|---|---:|---:|---|
| Repeated archive bounds scans | `crates/gd-search/src/archive.rs` (`Archive::weighted_best`) | O(n²·d) to O(n·d) | Low | `cargo test --release -p gd-search archive::tests::weighted_best_large_archive_benchmark -- --ignored --nocapture` | 125.08 ms/selection | 47.71 µs/selection (2,621.8×; 99.9619% less) | ✅ Applied |

The benchmark constructs a deterministic 4,096-entry nondominated archive that
spans all eight dimensions, then reports the median of seven `weighted_best`
calls. The baseline was measured twice on 2026-08-11: 125.32 ms and 125.08 ms.
The optimized implementation precomputes each dimension's bounds once; two
post-change runs measured 47.71 µs and 41.79 µs. The table uses the slower
post-change result. The focused selector tests returned the same entries before
and after this performance-only change.
