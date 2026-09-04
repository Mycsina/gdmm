# M28 action telemetry

Status: instrumentation complete; no optimization claim.

## Preflight

Current behavior is the existing compatible joint-action ALNS path. It builds
an applicability report, selects one action, mutates and repairs a cloned
incumbent, evaluates the candidate, applies the existing acceptance rule, and
optionally inserts the candidate into the existing archive. `WorkMeter` already
counts raw evaluator, allocator, validation, kernel, fold, score, ledger, and
imported-roll requests and their cache hits. `TimingSnapshot` already measures
computed evaluator phases.

Relevant types and modules are `ActionAttemptObservation` and
`NeighborhoodTelemetry` in `crates/gd-search/src/alns.rs`, the compatible
action loop and archive hooks in `crates/gd-search/src/search.rs`, and
`WorkSnapshot`/`TimingSnapshot` in `crates/gd-evaluator/src/cache.rs`.

Affected invariants are `INV-INT-01`, `INV-INT-02`, `INV-EVAL-01`,
`INV-EVAL-03`, `INV-ENG-02`, `INV-ENG-03`, and `INV-ENG-06`. Evidence inputs
were the M24 raw-work report and the M26 action-cost report. The exact gap was
that action windows included selection bookkeeping, named repair stages were
not present in per-attempt records, and archive timing was recorded only for
kernel-selected actions.

This change stays within the task's declared `SEARCH_PERF`, `INTERACTION`,
`EVALUATION`, `PERSISTENCE`, and `EVIDENCE` classes: evaluator impact is only
diagnostic timing, and persistence impact is an additive serde field with a
default for older observations. Planned files are the evaluator cache, ALNS
observation types, compatible action loop, focused tests, and this report. No
evaluator formula, budget, selection, acceptance, candidate gate, ranking,
search coverage, persistence identity, or production default changes.

## Category mapping

| Requested category | Observation field and boundary |
|---|---|
| kernel solve | `stages.kernel_solve` explicit solve-request counters and backend wall time |
| attribute repair | `stages.attribute_repair` explicit evaluator/allocator counters at the named attribute boundary |
| skill repair | `stages.skill_repair` explicit evaluator/allocator counters at the named skill boundary |
| addon repair | `stages.addon_repair` explicit evaluator/allocator counters at the actual addon picker boundary (`gear_beam`'s parallel `pick_addon_best` pass or `pick_addon_best` inside `constraint_first`); the base-gear scan and surrounding mixed repair are not classified as addon work |
| full evaluator | `work.full_evaluator_requests` |
| fast evaluator | `work.fast_evaluator_requests` |
| duplicate proposals | `stages.duplicate_proposals`, derived from canonical proposal hashes |
| cache-served work | `work.fold_cache_hits`, `score_cache_hits`, `ledger_cache_hits`, and `imported_roll_cache_hits`; each is checked against its request counter |
| archive | `stages.archive.attempts`, `accepted`, `rejected`, and `wall_time`; ordinary compatible actions receive this record too |
| total action wall time | `wall_time` and `stages.total_wall_time`, starting after applicability/selection/cap bookkeeping |

`stages.evaluator_timing` is the `TimingSnapshot` delta for the evaluator
boundary's computed static, rotation, and fast phases. Stage counters are
explicit projections of each named boundary and can overlap nested
evaluator/cache categories; they are not additive and are not a weighted unit.
Composed repair work is reported once as
`stages.specialized_repair_unattributed` when the existing API exposes only
aggregate specialized timing.

## Safe session-amortization questions

The instrumentation can now distinguish repeated full or fast evaluator
requests from fold/score/ledger/imported-roll cache hits, and it separates
repair ownership from controller selection. `EvaluationSession::improve_with_options`
currently exposes these reviewed categories through opt-in
`ImproveOptions { action_observations: true }`. When enabled, it forwards the
existing `ActionAttemptObservation` records from `SearchEngine` unchanged;
when disabled, improve behavior is unchanged. The observations answer which
work a future session may safely consider retaining: build-independent
policy/context state and identity-keyed evaluator folds, scores, ledgers, and
imported-roll reconstruction results. Kernel solver models must not be
persisted by this measurement. Attribute, skill, and addon repair results are
build/policy dependent and should be retained only after typed invalidation
proves the affected domains. Archive entries remain operation-owned and must
preserve their existing admission semantics.

This report does not claim that any cache reduces work. It records the inputs
needed to measure that after session semantics stabilize.

The telemetry change makes no search budget change. Existing timeout and
evaluation/work-budget semantics remain owned by the search operation.

Attribution limits remain explicit: composed kernel repairs currently expose
one aggregate specialized repair span, rather than pretending to infer
unavailable per-stage CPU splits. Constraint-first repairs similarly expose
only the measured `pick_addon_best` boundary, not their complete mixed repair.
Gear-beam repairs expose only the parallel addon-picker pass; base-item beam
work remains outside `addon_repair`.
A frontier
projection skip is not an archive insertion attempt because no insertion was
called. These limits do not affect search behavior or evaluator numbers.

## Focused verification

- `cargo test -p gd-evaluator timing_snapshot_delta_reconciles_action_boundaries`
- `cargo test -p gd-search action_attempt_observation_preserves_typed_result_and_work_delta`
- `cargo test -p gd-search kernel_alns_repair_uses_an_exact_two_slot_scope_and_authoritative_gates`
- `cargo check -p gd-search --all-targets`

The action test covers serde round-trip and explicit censored status. The
compatible-action test covers one ordinary (non-kernel) selected action,
post-selection wall attribution, archive data presence, and cache-hit subset
relations. No broad action portfolio was run.
