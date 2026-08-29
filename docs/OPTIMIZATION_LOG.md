# Optimization Log

| Issue | Location | Estimated gain | Risk | Test command | Baseline | Result | Status |
|---|---|---:|---|---|---:|---:|---|
| Typed frontier projection overhead | `crates/gd-search/src/archive.rs` | Preserve fixed eight-value point | Low | `cargo test --release -p gd-search diverse::tests::exact_hypervolume_dimension_baseline -- --ignored --nocapture` | 2D 0.064 ms, 3D 0.606 ms, 4D 8.959 ms | 2D 0.081 ms, 3D 0.609 ms, 4D 9.337 ms | ✅ No HV code change; host variance |
| Checkpoint JSON and I/O under archive mutex | `crates/gd-search/src/diverse.rs` (`SharedArchive::maybe_checkpoint`) | Remove serialization and durable-I/O contention | Medium | `cargo test --release -p gd-search diverse::tests::checkpoint_lock_hold_baseline -- --ignored --nocapture` | 1,024 entries / 954,829 bytes: 43.041-44.667 ms lock wait | 40.739-40.817 ms snapshot-only lock wait (5.2-8.8% lower); writer is lock-free | ✅ Applied |
| Unbounded exact-HV dimensions | `crates/gd-search/src/diverse.rs` (`hv_recursive`) | Prevent impractical recursive growth | Low | `cargo test --release -p gd-search diverse::tests::exact_hypervolume_dimension_baseline -- --ignored --nocapture` | 64 points: 3D 0.77 ms; 4D 11.34 ms; 5D 165.22 ms; 6D 2.75 s | Exact-HV requests capped at 4 dimensions; default remains 3 | ✅ Applied |
| Repeated archive bounds scans | `crates/gd-search/src/archive.rs` (`Archive::weighted_best`) | O(n²·d) to O(n·d) | Low | `cargo test --release -p gd-search archive::tests::weighted_best_large_archive_benchmark -- --ignored --nocapture` | 125.08 ms/selection | 42.000 µs/selection (host variance) | ✅ Applied |
| Gear-bonus snapshot lock contention | `crates/gd-evaluator/src/gearbonus.rs` (`BonusCache::get`) | Resolve independent addon candidates in parallel | Low | Release `gd-cli swap` with `/tmp/gear-one-14-env.json` and a 120 s cap | No report in 120.02 s | 68.45 s, 96,979 evaluations, report written | ✅ Applied (>43% faster) |
| Owner gear repair breadth | `crates/gd-cli/src/gearswap.rs` (`DEFAULT_REPAIR_BEAM`) | Bound coupled repair after exact Tier-0 scoring | Low | Release `gd-cli swap` with the 4,281-row owner inventory | Beam 8: no report in 180.02 s | Beam 1: 101.35 s, 135,014 evaluations, report written | ✅ Applied (>43% faster) |
| Complete owner pair oracle outer loop | `crates/gd-cli/src/gearswap.rs` (`oracle_process_shard`) | Use idle cores while preserving exact pair results | Medium | Release focused oracle test, 256 synthetic pairs | Serial: 0.965 s | Parallel: 0.304 s, same counters and best pair | ✅ Applied (68.5% lower wall time) |

The exact-hypervolume baseline uses 64 deterministic points with distinct
coordinates. Two warm runs on 2026-08-11 measured 0.67-0.77 ms at 3D,
11.34-12.69 ms at 4D, 148.71-165.22 ms at 5D, and 2.21-2.75 s at 6D. The
recursive sweep clones and re-sorts growing active sets at each dimension, so
runtime also rises sharply with front size. Four dimensions are the largest
supported exact calculation until a different algorithm has its own measured
performance bound.

The checkpoint benchmark constructs a deterministic 1,024-entry nondominated
archive and measures the median time a competing thread waits for the global
archive mutex across seven checkpoints. The pre-change implementation cloned
the discovered view, constructed and serialized JSON, and called `fs::write`
while holding the mutex. Two pre-change release runs measured 43.041 ms and
44.667 ms. The repaired path retains only the consistency-required deep
snapshot clone under the mutex; JSON construction and durable file I/O happen
after release. Two post-change runs measured 40.817 ms and 40.739 ms. The
remaining hold is dominated by cloning 1,024 full builds; changing archive
entry ownership to reduce that copy would be a broader archive redesign.

The benchmark constructs a deterministic 4,096-entry nondominated archive that
spans all eight dimensions, then reports the median of seven `weighted_best`
calls. The baseline was measured twice on 2026-08-11: 125.32 ms and 125.08 ms.
The optimized implementation precomputes each dimension's bounds once; two
post-change runs measured 47.71 µs and 41.79 µs. The table uses the slower
post-change result. The focused selector tests returned the same entries before
and after this performance-only change.

The gear-swap benchmark uses 14 exact physical rows, one for each equipped
slot. This keeps candidate count fixed while exercising the complete
augment-by-component repair grid. The old single-entry cache held one mutex
while it resolved every distinct gear state, so parallel candidates ran in
series. The replacement uses 16 bounded shards. Equal source lists still
resolve once, while independent source lists can resolve in parallel. The
baseline produced no report before the 120.02-second cap. The changed build
completed the same command in 68.45 seconds and wrote a 96,979-evaluation
report. Cache identity, concurrent reuse, evaluator tests, and gear-swap tests
guard result equivalence.

The owner gear-swap benchmark scores all 4,281 exact physical rows at Tier 0.
Coupled addon, attribute, and skill repair then runs for the configured number
of candidates in each slot. A repair beam of eight did not finish before the
180.02-second cap. A beam of one completed in 101.35 seconds and wrote a
135,014-evaluation report. The JSON and Markdown reports include the selected
beam and the exact evaluated and skipped counts. Users can request a wider,
slower repair beam explicitly.

The owner pair oracle is a validation path, not a production optimization.
The smallest real owner shard covered Ring 1 by Ring 2. It contained 23,409
raw assignments. The run took 15,889 seconds, used 52.1 CPU-hours, and reached
3.34 GB of resident memory. It published no shard because output is atomic.
The complete owner oracle is deferred after owner review. It is not required
to trust the bounded production path. No speculative ordering, pruning, or
production cap change was applied.

The oracle now evaluates independent outer candidate groups in parallel. Each
group keeps the shared repair and evaluator path. The groups are collected in
candidate order, and the final counters and best-pair selection use the same
deterministic reduction as the serial reference. A release test with 256
synthetic pairs measured 0.965 seconds in the serial path and 0.304 seconds
in the parallel path. The counters, pair ordinals, and best tie-break matched.
Before another complete owner run, the validation command needs observable
progress and finer resumable shards. This is validation infrastructure work,
not a player-facing gear-search blocker.
