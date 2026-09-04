# M28 EvaluationSession foundation

Status: semantic foundation accepted; performance evidence remains
observational only.

## Architecture and ownership

`EvaluationRuntime` is the load-once boundary for one data/model fingerprint.
It owns the borrowed existing evaluator, evaluator semantic/roll identity, and
the evaluator's identity-keyed caches. `EvaluationSession` is the per-workflow
boundary over that runtime. It owns the immutable baseline, current `Build`,
compiled policy, target/execution context, typed revisions and invalidation,
named comparisons, and presentation state.

The session does not implement evaluator formulas. It delegates numerical
evaluation and incremental/full recomputation to the existing evaluator and
`BuildDelta` paths. Improve and discover are delegated operations. Their front
and archive state and admission semantics remain operation-owned; a session may
retain returned results for presentation but is not a second archive.

## Semantic identity tests

The focused `gd-session` suite covers the declared M28 identities:

- `complete_static_identity_and_build_delta_mutation_parity` and
  `every_typed_mutation_matches_a_fresh_standalone_evaluator`: session
  evaluation and typed mutation equal standalone/full and `BuildDelta` results.
- `rotation_target_and_execution_configuration_have_standalone_parity`:
  target and execution configuration changes preserve command semantics.
- `improve_delegation_matches_search_engine_on_deterministic_fixture`:
  session improve delegates to the existing search path with matching output.
- `discover_operation_runs_through_identity_preserving_boundary`: discover
  crosses the centralized validation boundary and preserves operation output.
- `imported_roll_identity_survives_changed_gear_and_named_comparison`:
  imported identity and named comparison remain explicit.
- `repeated_session_evaluation_reuses_existing_work_and_typed_changes_recompute`:
  no-op reuse and typed recalculation are visible through WorkMeter.

The accepted combined implementation also validates the complete target and
execution context at construction and mutation boundaries.

## Supported operations and imported improve

Typed mutations cover attributes, mastery/classes, skills, constellations and
stars, item and attachment gear, relic bonus, main skill, and complete
imported-roll replacement. Context operations cover target, execution profile
or ensemble configuration, and roll mode. Named comparisons retain both
`BuildResult` values and the existing `ActionableDelta` report.

Nominal-roll session improve has the existing improve semantics. Imported
static evaluation and comparison are supported. Imported-roll improve is a
typed deferred operation (`UnsupportedOperation`) in M28: candidate-local roll
identity cannot yet be preserved through the current search/evaluator boundary.
This is a declared limitation, not a silent nominal-roll fallback.

## Bounded cache observations

One deterministic accepted `gd-session` improve fixture was used for the
bounded observation. The run was sequential and telemetry was opt-in. No
performance campaign or speed claim is made.

| point | full evaluator | fold requests | fold hits | rotation evaluations |
|---|---:|---:|---:|---:|
| before first evaluation | 0 | 0 | 0 | 0 |
| after first evaluation | 1 | 1 | 0 | 0 |
| after one no-op evaluation | 1 | 1 | 0 | 0 |
| after one build mutation | 2 | 2 | 0 | 0 |
| after one target-only change | 3 | 3 | 0 | 0 |

The no-op was served by the session result cache with no new WorkMeter work.
The build mutation and target-only change each caused one fresh full/fold
request. This demonstrates typed invalidation, not a performance result. A
subsequent execution-profile probe added one rotation evaluation and exposed
one fold-cache hit; that incidental observation is not used as an acceptance
claim.

## One completed action: raw attribution

The completed action was the accepted deterministic fixture's selected skill
repair (`action_id=1027`, `NewBest`). The existing opt-in observation schema
reported the following raw values. Categories are intentionally not summed
into a weighted unit.

| category | raw observation |
|---|---:|
| kernel solve | calls 0; solve requests 0 |
| attribute repair | calls 0; allocator probes 0 |
| skill repair | calls 1; allocator probes 87; fast evaluator requests 87 |
| addon repair | calls 0; allocator probes 0 |
| full evaluator | 2 requests |
| fast evaluator | 87 requests |
| duplicate proposals | 0 |
| cache-served work | score cache hits 30/87; fold hits 0/2; ledger hits 0/0; imported-roll hits 0/0; constraint cache hits 1 |
| archive | 1 attempt; 1 accepted; 0 rejected |
| action wall time | 5.417 ms |

The action's evaluator timing was 1 static fold and 1 static score. Stage
counters can overlap whole-action evaluator/cache counters by design. The
existing harness did not safely force one completed action for every repair
family within this bounded run, so absent kernel/attribute/addon rows are
reported as zero for this action, not inferred as globally absent. Composed
specialized repair spans remain explicitly unattributed where the API cannot
split them. No timing or speed conclusion follows from this single fixture.

## Decision and remaining work

Semantic identity is the M28 acceptance. No evaluator formulas, legality,
policy, ranking, search coverage, or persisted identity/schema changed. The
session cache ownership/invalidation boundary is now explicit and the raw
telemetry is sufficient to guide later safe amortization experiments.

`IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`, not an architecture
gate. It still needs correct genuine A/B starts and a sufficient realistic
work budget. Discover remains `PORTFOLIO-SUFFICIENT`; live sheet capture and
game-data fixture drift remain evidence blockers.

M29 should consolidate CLI commands as session presets/views while preserving
the same semantic operations and visible assumptions. Revisit improve topology
only after genuine real starts exist and the session/cost profile makes the
experiment affordable. Consider macro or hierarchical improve only if that
later evidence requires it.

## Verification record

All gates were run serially without competing workloads. `cargo fmt --check`
passed. Normal `cargo clippy --workspace --all-targets --all-features` passed
with existing warnings; the stricter `-D warnings` variant is not green because
of pre-existing `type_complexity` diagnostics in `gd-model`.

The focused suite passed 14/14 `gd-session` tests plus the evaluator timing,
search action-observation, stage-breakdown, and kernel-action telemetry tests
(1/1 each). Workspace doc-tests passed (0 tests in each of 8 crates).

Fast nextest ran 714 tests before fail-fast cancellation: 713 passed and the
existing live `transfer::tests::parses_local_crossover_transfer_files_when_present`
fixture failed. Full nextest completed 1,192 tests: 1,182 passed, 10 failed,
and 6 skipped. The ten failures are known mutable-data or fixture-drift cases:
the installed `steam-build-24825149`/fingerprint is not pinned against the
repository's older fixture registry, and one local transfer expectation has
changed. These failures are recorded rather than repinned or hidden.
