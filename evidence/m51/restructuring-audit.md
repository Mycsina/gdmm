# M51 — constrained Grim Dawn improvement

The owner requested three Luna 6 High audits and a restructuring around build
improvement under constraints. All three audits completed. The integration owner
reviewed their claims against source before selecting the implementation scope.

This checkpoint restructures the shared improvement workflow and its consumers.
It does not resolve every mechanic, approximation, or GUI lifecycle finding.
The only supported game is Grim Dawn.

## Behavioral tests

The audit distinguishes business rules from useful internal integrity checks.
Its source baseline is `8c2400f`.

| Finding | Disposition |
| --- | --- |
| `canceled_status_is_distinct_from_completed` only compares two enum variants. | Replaced by an actual completed-empty search that exports its unchanged baseline. Cancellation also checks withheld output and a successful subsequent operation. |
| Two CLI improvement tests require ALNS dispatch and phase counters. | Replaced strategy assertions with centralized legality and an allocated, supported main action. Existing allowed-domain assertions remain. |
| Empty-front CLI acceptance only inspects a metadata helper. | Added an actual tradeoff operation that writes and reloads the selected-build and front artifacts. |
| The GDIA exporter check uses the obsolete v1 aggregate schema. | Replaced it with physical-copy, layer/seed conservation, unresolved-row accounting, source immutability, and snapshot-identity checks. |
| Picker availability pins an internal traversal count. | Open. Candidate eligibility and the ability to clear an equipped layer are the behavioral rules. |
| Several GUI workflow tests inject channel values and inspect fields. | Retained as state-transition checks. They do not prove that controls are connected or that the layout works. |
| In-memory settings reconstruction is treated as persistence coverage. | Retained as field-selection coverage. Real persistence requires an isolated file and restart. |
| Save parsing uses bytes from a matching test writer. | Retained as internal integrity coverage. Independent game-produced fixtures remain necessary for format compatibility claims. |
| Candidate-budget and expired-phase tests inspect private helpers. | Retained as narrow checks. They do not replace operation-level work accounting or public deadline behavior. |

Independent formula, exhaustive small-instance, legality, identity, and public
failure-path tests remain useful. The audit does not justify deleting tests
solely because they inspect a data structure.

## State and operation ownership

The application result previously stored a completed/canceled status beside an
optional file and independent recommendations. Its public shape permitted
contradictory combinations even though its current constructors were consistent.

`ProductOutcome::Completed` now owns `CompletedImprovement`: alternatives, named
recommendations, front, and a nonoptional file. `ProductOutcome::Canceled` retains
the common baseline, assumptions, chain diagnostics, and work report. It cannot
carry an exportable partial front.

The CLI handles cancellation before either output write. The GUI reads completed
projections and keeps each active worker with its original snapshot, request
metadata, and prior selection in `PendingImprovement`. Context invalidation
cancels that worker and withholds obsolete completed output.

Cancellation can still display its original diagnostic baseline after context
invalidation. This preserves the previous behavior. The canceled result has no
exportable front or completed identity and does not pass the save guards.

Application operations acquire a scoped exclusive lease. Error returns and panic
unwinding release ownership. A scoped progress monitor stops and joins its worker
when search returns or unwinds, avoiding an orphan progress loop.

The audit also found broader GUI state spread across import origin, picker,
owned-catalog verification, retained-result freshness, and navigation. Those
remain separate follow-ups. Session invalidation flags describe independent
domains and do not need replacement by one large lifecycle enum. Existing typed
repair and feasibility outcomes remain unchanged.

## Assumptions and corrections

The [corrected assumptions audit](assumptions-audit.md) separates documented
approximations from missing evidence. This refactor preserves their behavior.

| Finding | Current disposition |
| --- | --- |
| Skill and attribute budgets assume all permanent quest rewards. | Per-character earned resources remain unresolved. No guessed progression rule was added. |
| Devotions use a maximum budget of 55. | The maximum does not establish an imported character's earned budget. |
| Relative confidence cancels matching classification keys. | Key equality does not establish invariant numerical contribution. Confidence correction requires its own semantic proof. |
| Allocated permanent buffs imply activation. | There is no complete explicit activation input. Effect-specific evidence remains necessary. |
| Proc and timed-buff fallback cadence is approximate. | Existing formulas, reasons, and confidence levels remain unchanged. |
| The product API defaults to broad allowed changes. | Defaults remain unchanged. GUI selectors and compiled policy still define the executed constraints. |
| Request ownership mode is inferred from optional owned sources and roll mode. | Their compatibility gate and exact physical provenance remain authoritative. |
| Pack geometry is absent from target serialization. | A separate persistence correction is needed for non-default geometry. |

Root review corrected two initial audit claims. Archives already preserve most
DPS-target inputs, including top-level freeze eligibility. Archive rows also
preserve explicit owned/hypothetical mode. The surviving target finding concerns
pack size and radius, not total absence of the target.

## Responsibility boundaries

`gd-app::product` now has focused modules:

- `request.rs` and `sources.rs` hold operation inputs and exact physical resolution.
- `policy.rs` composes allowed changes and builds the existing search configuration.
- `inspection.rs` projects accepted candidates and selects named recommendations.
- `operation.rs` owns exclusive execution, cancellation, and progress lifetime.
- `outcome.rs` defines completed and canceled output. `tests.rs` remains unit tests.

The orchestration file shrank from 2,925 to 751 lines. The code movement
does not establish correctness by itself. The substantive changes enforce output
ownership and request identity at the shared CLI/GUI boundary.

## Semantic disposition and evidence limits

Impact classes are INTERACTION and EVIDENCE. Source resolution, roll identity,
selector composition, target/execution inputs, baseline confidence rejection,
five-chain search, candidate reevaluation, ranking, and completed-file metadata
retain their previous meanings. Evaluator identity remains v14. Persisted file
formats and benchmark identity are unchanged.

An independent Luna 6 High review found no remaining semantic or persistence
defect in the integrated source. The standalone application API commit was an
intermediate commit: it required the CLI and GUI consumer commits before use.

No game was launched. No original save or installed game data was changed.
Synthetic workflow tests establish operation behavior under their fixtures.
They do not establish combat calibration, visual acceptance, or full-scale search quality.

## Verification

Focused verification before the final integration gate:

- `cargo test -p gd-app --lib -- --test-threads=1`: 33 passed.
- `cargo check -p gd-cli -p gd-gui --all-targets`: passed with existing warnings.
- The two updated CLI allowed-change tests: 2 passed, 132 outside the selection.
- Actual CLI empty-front save/archive workflow: 1 passed, 134 outside the selection.
- `cargo test -p gd-gui -- --test-threads=1`: 51 passed, including two real-worker
  request identity and invalidation cases.
- GDIA physical export checks: 3 passed. GrimTools adapter checks: 13 passed.
- Formatting and diff checks passed. Workspace Clippy passed with warnings.

The first application run found a duplicate mastery/action identity in the new
empty-front fixture. The test now uses the existing distinct-mastery fixture.
No production rule or expected numerical output changed to satisfy that failure.

The installed game now reports Steam build `25813250`. Its `database.arz` hash is
`9e3532250cdb611a4cc989997c8f97fcec2d6c422063a845e6c43cd538c30603`.
The retained registry and capture-command inputs name build `24825149` and its
older fingerprint. Those pins remain unchanged. The integration gate must
distinguish stale input identity from a restructuring regression.

The full release gate finished with 1,272 passed, 3 failed, and 2 skipped.
The [verification record](verification.md) separates two stale identity inputs
from one unproved random-pool feasibility premise. The gate is not green.
An independent header/table census and the production parser agree on the
installed archive metadata. Historical registry and capture pins remain unchanged.
