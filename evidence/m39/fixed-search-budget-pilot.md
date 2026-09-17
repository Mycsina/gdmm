# Fixed-budget search pilot: both versions fail the strict work assertion

Status: `WAITING_FOR_EVIDENCE`. No search speedup is established.

Both searches returned 3,038 evaluations for a requested budget of eight.
The evidence harness then failed its strict-budget assertion in both versions.
The unchanged telemetry identity test passed in both versions.
This shared result does not identify a regression from the signature patch.

## Scope and preflight

The owner explicitly authorized an existing restricted fixture as search-engine evidence.
This authorization supersedes the earlier scope prohibition only for this diagnostic.
It does not authorize altered fixtures, locks, semantic gates, or production behavior.

The CLI `search` and `dev bench` commands expose time budgets, not evaluator budgets.
Neither worktree initially contained a compiled `gd-search` test binary.
The selected existing test was `bench::tests::telemetry_preserves_alns_behavior_identity`.
Its workload uses `restricted-r7-conversion`, seed 37, ALNS, one worker, and `budget_evals=Some(8)`.
Its safety timeout is 30 seconds. Rotation is disabled.

The EVIDENCE-only example uses exactly that fixture and configuration through `SearchEngine::run`.
It adds assertions and diagnostic output, not production behavior.
The missing proof was strict work-budget completion and cross-version canonical output parity.
Planned files were the example, this report, raw output, the task brief, and STATE.
Relevant invariants are `INV-EVAL-01`, `INV-EPI-02/03`, and `INV-ENG-01/02/03/04/06`.
A failed pilot stops repeated timings. Confidence and mastery support remain non-goals.

## Identity and commands

| Item | Identity |
| --- | --- |
| Baseline source | `98cff4239d6baf7ad8d1e915819015e87ec7a788` |
| Candidate source | `e0a0e4b4798ef516633d866a9e6c055b2cf399ce` |
| Candidate production patch | `b1fffbf`, devotion signature allocation only |
| Fixture source SHA-256 (`crates/gd-search/src/bench.rs`) | `37cbbfd0fac02b1ff1f665e3e298d782b0caff829c764860fab9fba51ea07de8` |
| Identical example source SHA-256 | `e2d3602d4b3fbb232e60f5478f962e544f69971ac17264823ee7d3cde334a477` |
| Baseline example binary SHA-256 | `04a6af5e2a9efe6efa8eed5fdf00cb3aa804adf1e306683f8748aa1e5b87415b` |
| Candidate example binary SHA-256 | `0670681644aa694dcc904cb832f1a88197cd0b51ac38f8ad4764169073521af5` |
| Hardware | Apple M5 Pro, 24 GiB RAM |
| OS | macOS 27.0, `26A428` |
| Compiler | `rustc 1.96.1 (31fca3adb 2026-06-26)` |

Both worktrees received the identical `crates/gd-search/examples/m39_fixed_search.rs` file.
The example builds ran sequentially and took 45.20 and 45.07 seconds.
The existing CLI binaries remained unchanged.
Release settings were optimization level 3, fat LTO, one codegen unit, and `target-cpu=native`.
The synthetic fixture needs no installed data or store cache. Each process starts with fresh evaluator caches.

Build command in each worktree:

```sh
cargo build --release -p gd-search --example m39_fixed_search
```

Pilot commands, in baseline/candidate order:

```sh
RAYON_NUM_THREADS=1 /usr/bin/time -p \
  /Volumes/Projects/gd/gdmm-worktrees/m39-baseline/target/release/examples/m39_fixed_search
RAYON_NUM_THREADS=1 /usr/bin/time -p \
  /Volumes/Projects/gd/gdmm-worktrees/m39-cohesion/target/release/examples/m39_fixed_search
```

No compiler or search process appeared in the pre-pilot process snapshot.
Load averages were 2.72, 2.09, and 1.74 immediately after the sequential builds.
Ghostty and WindowServer each used approximately 13% CPU. No competing heavy workload ran.

## Actual results

| Version | Process wall seconds | User CPU seconds | System CPU seconds | Reported evaluations | Exit |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | 0.37 | 0.03 | 0.00 | 3038 | 101 |
| Candidate | 0.30 | 0.03 | 0.00 | 3038 | 101 |

Both stderr logs contain:

```text
assertion `left == right` failed: fixed evaluator budget
  left: 3038
 right: 8
```

Raw logs are in `evidence/m39/fixed-search-raw/pilot-{baseline,cohesion}.{stdout,stderr}`.
Both stdout files are empty because the assertion precedes diagnostic output.
`SearchEngine::run` returned before the assertion failed.
The harness did not reach its assertions for ALNS iterations or nonempty results.
Thus this pilot proves neither strict fixed work nor cross-version build, confidence, provenance, or archive parity.
The process times are failure diagnostics, not throughput estimates. No variation or speedup is calculated.

The unchanged focused test then ran once in each worktree:

```sh
cargo test --release -p gd-search --lib \
  bench::tests::telemetry_preserves_alns_behavior_identity \
  -- --exact --nocapture --test-threads=1
```

Both commands returned exit 0: one passed, zero failed, 349 filtered out, 0.06 seconds.
Each command compiled its missing test binary first, taking approximately 62 seconds.
This test compares telemetry-on/off counts and canonical results within each version.
It does not assert that returned evaluations equal eight or compare results across versions.
Its success cannot replace the missing strict-budget proof.

## Disposition

No production, fixture, lock, schema, evaluator identity, ranking, or search-coverage change occurred in this diagnostic.
No prior evidence was replaced. No repeated timing matrix or profile ran after the shared pilot failure.
The worktree retains the failed assertion so the blocker remains reproducible.
The baseline contains only the identical untracked example addition. Existing `HANDOFF.md` remains untouched.

The next measured hotspot is unknown because no profile was taken.
The immediate blocker is a mismatch between the requested budget and the reported work count in this existing fixture.
Its cause remains uninvestigated. It is not attributed to the signature patch.
Owner review is required before a different strict-work contract or workload replaces this failed pilot.
There is no owner-workflow or GUI performance claim. Recommendation: `WAITING_FOR_EVIDENCE`.
