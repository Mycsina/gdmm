# M39 — reduce repeated work before vectorizing evaluation

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: ACTIVE, isolated branch `perf/m39-cohesion`.
Owner direction: turn the code review into a plan and start implementation.
M38 remains a separate GUI responsibility. This task does not modify GUI files.

## Goal and scope

Reduce repeated resolution, allocation, and copying without changing mechanic meaning or candidate admission.
Use measured, atomic changes. Do not equate a kernel speedup with a product speedup.

Owner acceptance rule: every optimization requires comparison against current main-workflow speed, not only a microbenchmark.
Owner redirection supersedes the requirement to unblock default portfolio confidence for this task.
Acceptance now requires actual current-main versus candidate SEARCH measurements, not standalone build evaluation.
The existing full-input `improve --single-objective` route is the first benchmark candidate.
Its results cannot establish default GUI/portfolio gains. Confidence investigation is parked outside M39.
No semantic gate bypass, input simplification, or scope restriction is authorized to obtain a passing benchmark.
Rebuild the main baseline and candidate from recorded commits. Use the same character, source inventory, locks, context, seed, and work budget.
Measure end-to-end latency and completed work under matched cache conditions and without competing workloads.
Also compare returned metrics, confidence, provenance, and the front. Report fixed-time quality separately from fixed-work speed.
Microbenchmarks support diagnosis but cannot establish acceptance. If the main-workflow gain is absent or uncertain, do not merge the optimization.

Impact classes: `SEARCH_PERF`, `EVIDENCE`.
New model types or serialized formats require a separate preflight and impact review.

## Implementation sequence

| Phase | Work | Proof before acceptance |
| --- | --- | --- |
| 1 | Reduce signature allocation, starting with devotion occurrence tags | Exact component/hash parity and paired microbenchmark |
| 2 | Profile a rebuilt current product executable on nominal and exact-owned improve requests | Code/data identities, raw work, allocations, CPU samples, latency and front quality |
| 3 | Remove measured repeated preparation | Candidate-local roll reuse, shared immutable indexes, shared folded inputs, or cache-result borrowing, one change at a time |
| 4 | Separate search responsibilities | Explicit candidate admission, evaluation, objective projection, and execution contracts with deterministic search parity |
| 5 | Vectorize a measured numerical kernel | Scalar reference, assembly inspection, numerical/identity disposition, kernel and product benchmarks |

Phase 3 prioritization depends on phase 2. Source inspection identifies candidates, not their runtime share.
Each phase ends with evidence and a handoff. No automatic merge follows a local improvement.

## Source findings that guide profiling

- `gd-model/src/build_spec.rs::imported_slot_rolls` resolves records and reconstructs rolls repeatedly across evaluator entry points.
- `gd-survival/src/lib.rs::evaluate_survival` repeats character, gear, set, skill, and devotion folds.
- `gd-evaluator/src/build.rs::evaluate_targets` deep-clones cached report-rich results.
- `gd-search/src/diverse.rs::fork_evaluator` rebuilds immutable model indexes for each chain.
- `gd-search/src/search.rs` combines evaluation dispatch, admission, ranking, budgets, and multiple search strategies.

All paths above are relative to `crates/`.
The exploratory benchmarks from the review used an existing executable with unverified source provenance.
They are not accepted baselines. The full-scale diagnostic exercised initialization, not the five-chain improve product.
Allocator rejection counters include skipped moves. They do not count only rejected complete builds.

## SIMD decision

The project already uses release optimization, fat LTO, and native CPU targeting.
`N_TYPES` is 10. Sparse stat folding uses indexed writes and is not automatically a useful SIMD target.
Candidates include dense vector operations and batches of independent target calculations.
Inspect compiler vectorization before adding intrinsics. Preserve scalar arithmetic order where required.
Do not enable fast-math, reorder search proposals, or weaken confidence to obtain a speedup.

## Phase 1 preflight

- Current behavior: devotion signatures select stars when present, otherwise constellations. They sort path values and XOR each duplicate with its occurrence index.
- Relevant modules: `gd-evaluator::hashes`, `gd-model::build_spec::DevotionSet`.
- Invariants: `INV-EVAL-01`, `INV-EPI-02`, `INV-EPI-03`, `INV-ENG-01`, `INV-ENG-02`, `INV-ENG-03`, `INV-ENG-04`.
- Evidence inputs: current source at `98cff42`. A new reproducible benchmark replaces the unverified review timings.
- Exact gap: the sorted values still pass through a hash map, a separate path vector, and a separate output vector.
- Planned files: `hashes.rs`, a focused integration test/benchmark, this brief, `STATE.md`, and an evidence report.
- Impact: `SEARCH_PERF EVIDENCE` only.
- Required proof: legacy-reference parity for empty, unique, duplicate, reordered, star/constellation, partial-lookup, and collision cases. Run focused hash tests and a repeated release benchmark.
- Non-goals: new signature format, hash algorithm, roll semantics, buffer API, unsafe code, SIMD, search behavior, or GUI changes.
- Stop conditions: any component/hash mismatch, unresolved semantic doubt, competing heavy work, or no reproducible improvement.

## Semantic disposition

Identical inputs must retain identical evaluation numbers, signatures, hashes, and persisted identities.
Legality, policy, ranking, and reachable search coverage remain unchanged.
Evaluator semantic identity and existing benchmark identity remain unchanged.
The new benchmark has its own fixture identity. No existing fixture is repinned.
Wall-clock-bounded search can perform more work after an optimization. That is not a coverage-rule change.

## Current checkpoint

Phase 1a is implemented: devotion occurrence tags now use one sorted vector and no occurrence hash map.
Exact parity passed. Two paired runs measured 2.39–2.44 times faster signature construction.
Evidence and limitations: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated).
Product speed remains unmeasured. Phase 2 rebuilt main and candidate and attempted the owner workflow.
Both versions rejected the current Grenado nominal baseline for unsupported headline confidence before search.
Historical evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated). Its confidence investigation is now parked outside M39.
The redirected search pilot used a clean rebuilt candidate at `50965da` against main `98cff42`.
Four full-input 20-second `improve --single-objective` requests failed with the same default change-cost error.
No front or raw work count was available. The planned ABBA repetitions stopped at the failed-pilot gate.
Current evidence and reproducible runner: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated) and `scripts/m39-search-comparison.py`.
No completed-search speedup, fixed-work gain, or default GUI/portfolio gain is claimed.
The production patch remains unmerged pending completed search evidence. No support fix is authorized by this task.

## Restricted strict-budget search follow-up

Owner review explicitly authorized an existing restricted search fixture as search-engine evidence.
This supersedes line 17's scope prohibition only for this diagnostic, not product acceptance.
The EVIDENCE-only runner uses the existing telemetry identity test's R7 conversion fixture.
It preserves seed 37, ALNS, one worker, the eight-evaluation request, and the 30-second safety timeout.
Both versions returned 3,038 evaluations and then failed the harness's strict-budget assertion (exit 101).
The unchanged telemetry identity test passed in both trees: one passed, zero failed, 349 filtered out each.
No repeated timing or profile followed. No signature-patch regression or search gain is established.
Evidence, preflight, exact commands, and limits: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated).
The strict-work mismatch is a shared execution blocker. Its cause remains uninvestigated.

## Completed restricted search comparison

The budget-8 blocker was a harness counter mismatch, not engine overshoot: engine 10, outcome 3,038, zero ALNS iterations.
This supersedes the strict-budget pilot as current measurement; its logs remain preserved.
The corrected identical evidence runner uses requested budget 128 and reached actual search.
Twelve alternating pairs show medians 71.195 ms (main) versus 70.902 ms (candidate).
The 0.4% median difference is within observed noise. Work counters, results, hashes, archive points, and provenance match in all 24 runs.
Current evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated). Recommendation: `DO_NOT_MERGE` on this evidence.
The production diff between the worktrees is `b1fffbf` only (evaluator signature change plus its test and this evidence example).
The telemetry identity test passes in both trees. The patch stays unmerged; next optimization requires a representative completed-workload profile.

## Prepared gear-bonus snapshot v2 (review fixes)

The independent review confirmed no numerical defect but found structural waste: cache-miss
closures re-prepared via unprepared inners, public entries prepared before cache hits or
early exits, and the ledger re-folded through the public fold. All are fixed: the score and
evaluate families take `&Build` and resolve only inside miss closures, guarded exits no longer
prepare, the ledger reuses the evaluation's snapshot (`fold_build_base_prepared`), and the
rotation boundary (per-operation snapshots, not one shared snapshot) is documented in code.
Test-only `BonusCache` counters (absent in release) prove: cold query 1 get + 1 resolve,
warm query 1 get + 0 resolve, prepared queries 0 gets, plus a deterministic same-shard
collision test (64 candidate prefixes, brute-forced twin shard) proving the exact key walk
decides under collision and suffix mutation invalidates. Fixture budget-128: identical
deterministic outputs across all 24 runs of four builds; median search 0.0689 s (main),
0.0997 s (original prepared), 0.0659 s (corrected) — the +45 % regression is resolved.
Real search (6 pairs vs main, 6 vs signature-only, 12 corrected): byte-identical fronts,
medians 11.095 s (main) / 11.215 s (signature-only) / 7.940 s (corrected), −28.4 %/−29.2 %.
Work-accounting correction: the CLI's "42 baseline evaluation requests" is not total search
work; only the fixture provides fixed-work parity. A first corrected-real-search batch used a
stale binary (example-only rebuild) and is marked invalid. Evidence:
[the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated) (supersedes v1's measurement status).
Recommendation: `MERGE` candidate for owner review.

Owner-approved phase-3 change resolves the gear-bonus snapshot once per evaluation and reuses it
across every skill query, eliminating the per-query `BonusCache::get` hash/shard-lock/key walk.
`PreparedGearBonuses<'e,'data>` borrows the exact evaluator+build, so no global or thread-local
cache exists and no `Build` field was added. Public signatures unchanged; propagation crate-private.
Superseded by the v2 review fixes above; retained for its original measurements.
Ledger's temporary skill-only rebuilds prepare their own context (correctness preserved).
Not covered: session/CLI one-off diagnostic queries (named in the report).
Real-search ABBA (12 blocks, 24 fresh runs): wall medians 11.275 s (signature-only before),
11.390 s (main before), 8.140 s (after); −27.8 %/−28.5 %; all 24 fronts byte-identical
(hash `cf478c8ca3fa7169`, improvements 0, 42 baseline requests, ALNS dispatch).
Restricted fixture (budget 128): identical deterministic outputs in all 12 runs, but warm-run
wall medians regress ~+45 % (0.069 s → 0.100 s); a clean `ef94150` isolation worktree reproduces
the before-timing, so the cause is the prepared snapshot on this synthetic instance, not drift.
Focused gates: gd-evaluator 202 lib + 2 integration, gd-rotation/gd-survival 39/28, gd-session 18,
gd-app 10, gd-cli 223 + integration, format clean, clippy no new errors.
Pre-existing failure (both trees, untouched by this diff): 2 `addon_search` wall-clock tests fail
under full-suite parallel load and pass standalone; at `--test-threads=4` all 346 tests pass
(0 failed), confirming CPU contention as the mechanism — not a semantic change.
Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated).
Recommendation: `WAITING_FOR_EVIDENCE` (fixture direction needs parent review before merge).

## Owner-approved GUI policy follow-up

After M39 merged through `39192f6`, the owner approved two shared-application policy fixes.
This follow-up adds `POLICY` and `INTERACTION` scope only for selector composition in `gd-app`.
It does not expand the independent M38 GUI task or alter the performance evidence above.
Initial implementation commit: `7bd479d`.

Preflight identified two defects in `compose_selector_policy`:

- An omitted base used whole-slot `Frozen`, which blocked selected components, augments, and relic bonuses.
- The granular branch started from `UserPolicy::default()`, which omitted baseline freezes for the other domains.

The correction starts from `subsystem_preset` and refines equipment layers independently.
An omitted base uses `BaseFrozen`. Explicit stricter locks survive composition.
The shared compiler retains its existing `Frozen` semantics.
Affected invariants: `INV-SEM-03`, `INV-SRCH-01`, `INV-INT-02`, `INV-EVAL-01`, and `INV-ENG-01/03/05`.
Evidence inputs were current app/compiler code and CLI selector composition, not live-game observations.
Planned files were `product.rs`, this brief, and `STATE.md`. No other files changed.
Stop conditions were broader semantic scope, architectural conflict, or competing heavy work.

Two new compiled-policy tests failed before the correction:
selected `components:Head` rejected a component mutation, and `base:Head` allowed an omitted skill mutation.
After the correction, five new tests cover independent layers, omitted domains, mixed scopes, stricter locks, and intended broad/granular equivalence.
The add-ons preset uses `components,augments`. Equivalence covers components, augments, Ascended, and their tested combinations.
Synthetic record mutations exercise policy only. They do not claim game legality or live GUI acceptance.

Serial release gates on the corrected tree passed:

- `cargo test --release -p gd-app -- --test-threads=1`: 15 passed, zero failed. Doc tests: zero.
- `cargo test --release -p gd-model build_policy -- --test-threads=1`: 75 passed, zero failed.
- `cargo test --release -p gd-cli policy -- --test-threads=1`: 9 passed, zero failed.
- CLI binary filters `improve_only` and `selectors`: 10 and 4 passed, respectively. These filters overlap the policy group.
- `cargo fmt --all --check`, `git diff --check`, and release Clippy for app/model/CLI with all targets passed.

Clippy reported existing warnings, with none in the new code.
One combined command timed out during CLI compilation. The subsequent complete CLI run passed.

The user-permitted candidate subset changes as intended. Selected add-ons become admissible, and omitted-domain mutations become inadmissible.
This changes policy-constrained reachability, not search operators, search coverage rules, game legality, evaluation numbers, or ranking.
Evaluator identity remains `v11`. Persisted schemas, data identity, and existing benchmark identities remain unchanged. No fixture was repinned.
No speed claim follows from this policy correction.
GUI-side selector/lock wiring and live acceptance remain with M38 and are separate from this application correction.
The initial implementation was subsequently reviewed and corrected; the final integration status is recorded below.

## Policy review correction

Independent review rejected `7bd479d` for two remaining lock-preservation defects.
This supersedes the initial integration recommendation, not its recorded test outcomes.
Correction commit `c044e4d` is integrated into `main` through merge `95eae19`.
Scope remains `POLICY + INTERACTION`. The speed acceptance gates apply to performance work, not this policy correction.

The app now resolves gear-policy keys with the compiler's case-insensitive slot matching.
Unknown names fail closed. Identical alias DTOs coalesce, and differing alias DTOs fail closed.
The compiler currently accumulates affix freezes but can overwrite base constraints between aliases.
The app therefore rejects differing aliases instead of guessing which constraint wins. Compiler semantics remain unchanged.
This also rejects compatible but nonidentical aliases. Callers must provide one combined policy per canonical slot.

Both broad and granular selectors now preserve explicit slot restrictions.
Before replacing a preset base state, composition retains its implied affix and relic freezes as explicit part restrictions.
The app orders compiler trees by the configured baseline classes, preserving unequal mastery ranks under reversed class order.
No compiler, evaluator, search, schema, or GUI files changed.
The invariant and semantic dispositions in the preceding section still apply.

Three new tests failed before correction: mixed-case whole-slot locks, broad whole-slot locks, and reversed-class mastery ranks.
Six new tests now cover those cases plus part freezes, required items, unknown names, duplicate aliases, restricted equivalence, and DTO round trips.
Serial release gates passed: app 21 tests, including 14 selector tests, model policy 75 tests, and CLI groups of 9, 10, and 4 tests.
The CLI groups overlap. App doc tests: zero. Release app check, format, diff, and focused all-target Clippy passed.
Clippy reported existing warnings, with none in the new code.

CLI composition remains unchanged and is not fully equivalent to app composition.
Its broad path rejects explicit gear policy when gear is unselected, whereas the app intersects explicit restrictions with the selector preset.
Its granular path at `main.rs:5193-5209` can overwrite an explicit whole-slot freeze with `BaseFrozen` when add-ons are selected.
This is a remaining CLI issue, not a compiler rule or a behavior to copy into the GUI adapter.
The owner requested inspection and disclosure as an alternative to changing CLI behavior in this patch.
No complete CLI/app equivalence claim is made.

Integration is complete through `95eae19`. The disclosed CLI composition issue remains separate from this correction.
Live GUI acceptance remains outside this task. No owner evidence was inferred.

## Owned-source single-resolution correction

Owner review approved moving all physical inventory source reads into the
application worker (`INTERACTION + CONFIDENCE`, provenance only). Before this
correction, GUI request construction read the envelope and path-based sources,
and the worker reread them; a caller could not verify which of the two reads
produced the reported fingerprints. The correction resolves sources exactly
once per operation, derives `ProductAssumptions.source_fingerprints`, candidate
provenance, `file.source`, and `product.source` from that one snapshot, and
retains the original character-import metadata verbatim under `source.character`.
Serialized build/result/front schemas are unchanged. `OwnedSources` gains an
application-only, `#[serde(skip)]` `envelope_path` field; inline `envelope`
remains available and is rejected explicitly when combined with `envelope_path`.
The GUI no longer reads or parses any source during request construction.

Focused serial gates on this branch passed: `gd-app` 27 tests and `gd-gui` 13
tests (release, `--test-threads=1`), plus doc tests (0), `cargo fmt --all
--check`, `git diff --check`, and release Clippy with no new app or GUI
warnings. New coverage proves one byte read per unique source (with a second
read forced to return changed content), zero source I/O during GUI request
construction on all-nonexistent paths, stale caller fingerprint rejection,
explicit envelope/envelope_path conflict before any I/O, fail-closed errors for
missing/invalid path-based sources, a real fixture save hashed once, worker
error surfacing with released busy state, and inventory-report counts derived
from the merged snapshot. Implementation commit: `1242240`.

## Integration gates

Run focused parity and cache tests during implementation.
At integration, run format, lint, deterministic search parity, and the accepted workspace gates without competing workloads.
Record actual counts, hardware, commands, limitations, and the source commit in the evidence report.
