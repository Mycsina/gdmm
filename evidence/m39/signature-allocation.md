# Devotion signatures retain identity with less allocation

## Result

The in-place implementation measured 2.39–2.44 times faster than the reference in two paired microbenchmark runs.
This result applies only to devotion signature construction. Product search speed remains unmeasured.

The implementation borrows the selected path list and allocates one value vector.
It sorts the values, then tags duplicate runs in place.
The previous implementation allocated path and output vectors and maintained an occurrence hash map.
No arithmetic formula, hash component, or serialized identity changed.

## Identity and method

- Base source: `98cff42`, branch `perf/m39-cohesion`.
- Implementation: the commit that adds this report, changing only `devotions_components_with` in production code.
- Hardware: Mac17,8, arm64, macOS.
- Compiler: rustc 1.96.1 (`31fca3adb`), LLVM 22.1.2.
- Release configuration: opt-level 3, fat LTO, one codegen unit, native CPU.
- Fixture: `devotion-signature-v1`, defined in `crates/gd-evaluator/tests/devotion_signature.rs`.

The fixture contains 8 unique constellations, 55 unique stars, and 55 stars with 12 distinct paths.
Each sample constructs 60,000 signatures. Setup occurs outside timing. Inputs and results use `black_box`.
Nine samples alternate reference-first and production-first order. Each implementation receives a warmup run.
Both implementations execute in the same binary. The benchmark contains no wall-clock assertion.
No competing compilation or search ran during the measurements. Normal desktop activity remained present.

Command:

```sh
cargo test -p gd-evaluator --release --test devotion_signature devotion_signature_benchmark -- --ignored --nocapture --test-threads=1
```

## Measurements

All values are nanoseconds per signature, not per batch.

| Run | Reference median | Production median | Reference / production |
| --- | ---: | ---: | ---: |
| Before production edit | 1236.2 | 1286.3 | 0.961 |
| After edit, first run | 1168.9 | 480.1 | 2.435 |
| After edit, repeat | 1148.3 | 481.0 | 2.387 |

The reference and old production differ slightly because they compile in different contexts.
Use the paired ratios for the conservative local claim, not an end-to-end speedup estimate.

Raw repeat samples:

```text
sample reference_ns production_ns
0      1173.5       481.6
1      1148.6       482.9
2      1146.4       481.0
3      1148.3       481.4
4      1157.0       486.1
5      1147.2       478.0
6      1146.4       479.9
7      1147.5       478.2
8      1176.6       478.4
```

## Correctness gates

The reference test compares exact vectors for empty inputs and 40 nonempty fixture combinations.
The loop covers 5 counts, 4 distinct-path counts, and 2 representations.
Each fixture runs with and without a partial memo, before and after reversed input order.
The memo includes zero values and deliberate path-value collisions. Exact stars take priority over constellations.

- Pre-edit benchmark and parity: 2 passed.
- Post-edit focused hashes: 10 passed, 192 filtered out.
- `cargo test -p gd-evaluator --release`: 202 unit tests passed, 1 integration test passed, 1 manual benchmark ignored, 0 doc tests.
- Manual post-edit benchmark: 1 passed per run, 1 filtered out.
- `cargo fmt -p gd-evaluator --check`: passed.
- `git diff --check`: passed.
- `cargo clippy -p gd-evaluator --all-targets`: passed with warnings outside the changed code.

The suite includes live-data-named tests, but this run does not establish owner capture or live-game parity.
Workspace integration gates and deterministic product search parity remain pending.

## Disposition

Impact classes: `SEARCH_PERF EVIDENCE`.
Invariants: `INV-EVAL-01`, `INV-EPI-02`, `INV-EPI-03`, `INV-ENG-01` through `INV-ENG-04`.
Evaluator semantics remain v11. Existing benchmark and persistence identities remain unchanged.
No fixtures were repinned. No SIMD or unsafe code was added.

Recommendation: `WAITING_FOR_EVIDENCE` for integration.
Owner acceptance requires a paired end-to-end comparison against current main-workflow speed.
The kernel gain alone does not qualify this change for integration.
If the main-workflow gain is absent or uncertain, this optimization must remain unmerged.
Remaining owner evidence: none for this isolated signature transformation. Product profiling requires current reproducible requests, not live mechanic captures.
