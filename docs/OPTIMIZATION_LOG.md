# Optimization Log

| Issue | Location | Estimated gain | Risk | Test command | Baseline | Result | Status |
|---|---|---:|---|---|---:|---:|---|
| Unbounded exact-HV dimensions | `crates/gd-search/src/diverse.rs` (`hv_recursive`) | Prevent impractical recursive growth | Low | `cargo test --release -p gd-search diverse::tests::exact_hypervolume_dimension_baseline -- --ignored --nocapture` | 64 points: 3D 0.77 ms; 4D 11.34 ms; 5D 165.22 ms; 6D 2.75 s | Exact-HV requests capped at 4 dimensions; default remains 3 | ✅ Applied |
| Repeated archive bounds scans | `crates/gd-search/src/archive.rs` (`Archive::weighted_best`) | O(n²·d) to O(n·d) | Low | `cargo test --release -p gd-search archive::tests::weighted_best_large_archive_benchmark -- --ignored --nocapture` | 125.08 ms/selection | 47.71 µs/selection (2,621.8×; 99.9619% less) | ✅ Applied |

The exact-hypervolume baseline uses 64 deterministic points with distinct
coordinates. Two warm runs on 2026-08-11 measured 0.67-0.77 ms at 3D,
11.34-12.69 ms at 4D, 148.71-165.22 ms at 5D, and 2.21-2.75 s at 6D. The
recursive sweep clones and re-sorts growing active sets at each dimension, so
runtime also rises sharply with front size. Four dimensions are the largest
supported exact calculation until a different algorithm has its own measured
performance bound.

The benchmark constructs a deterministic 4,096-entry nondominated archive that
spans all eight dimensions, then reports the median of seven `weighted_best`
calls. The baseline was measured twice on 2026-08-11: 125.32 ms and 125.08 ms.
The optimized implementation precomputes each dimension's bounds once; two
post-change runs measured 47.71 µs and 41.79 µs. The table uses the slower
post-change result. The focused selector tests returned the same entries before
and after this performance-only change.
