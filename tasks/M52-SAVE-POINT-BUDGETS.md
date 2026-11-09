# M52 — save-derived point budgets

Status: ACTIVE (2026-11-09). Owner authorized implementation and requested
scoped Terra High workers after the M51 cleanup.

## Preflight

- Current behavior: save import discards free skill/attribute banks, writes
  unlocked devotion points as spent, and the canonical Build has no resource
  ceiling. Validation and several search paths use level/global maxima.
- Relevant modules: model Build/validation, full build identity, application
  import/parser, archive conversion, search/repair/portfolio, sessions and GUI
  budget counters.
- Invariants: INV-SEM-01/02/03/05, INV-EVAL-01, INV-SRCH-01/07/09,
  INV-INT-01/03/04, INV-ENG-03/05.
- Inputs: current source, existing wiki 10's save-input findings, decoded save
  counters, and the maintained gd-edit field/export definitions. These support
  counter meanings; they do not establish independent live quest completion.
- Exact gap: a candidate can receive unearned points or lose its character
  resource context through import, fresh search starts, comparison, or output.
- Impact: MODEL, LEGALITY, SEARCH_COVERAGE, PERSISTENCE, INTERACTION, EVIDENCE.
  Identical resolved allocations/context must retain evaluation numbers and
  ranking; evaluator numeric identity remains v14 unless inspection disproves
  that disposition. Resource-bearing build/search identity changes intentionally.
- Planned files: the three worker write sets below plus caller literal fixes,
  GUI counters, this task, current indexes and the existing GD wiki.
- Proof: independently calculated spending limits; conservation under
  redistribution; overspend rejection; tighter caller limits; seeded feasible
  search and ordinary archived outputs retaining source context. Business rules
  only; no serialization-shape, cache, telemetry or dispatch tests.
- Non-goals: quest decoding, new game mechanics, confidence changes, new search
  strategy, wholesale UI redesign, save/game writes, evidence directories, data
  repins and compatibility code without present technical value.
- Stop conditions: contradictory source counters, ambiguous allocation that
  cannot be represented faithfully, unsupported source meaning, or an evaluator
  formula/ranking change. Reject inconsistent input rather than clamp or guess.

## Shared interface and ownership

`gd_model::build_spec::PointBudgets` has `skills`, `attributes`, and `devotions`
as u32 values, `maximum(level)` and `validate_for_level(level)`. Build carries
`point_budgets: Option<PointBudgets>` and `resolved_point_budgets()`. Absence
means the named hypothetical maximum assumption. Explicit low/zero caps are
valid; above-game caps are errors. Search limits intersect these caps.

New save imports use checked canonical hard spend plus unspent banks for
skills/attributes, total unlocked devotions as the ceiling, and unlocked minus
unspent as spending metadata. Mapped devotion allocations must reconcile;
ambiguous or inconsistent inputs fail closed. Legacy marked save imports
without budgets require reimport. Source-neutral hypothetical specs retain
their documented maximum assumption.

1. Model worker: model/build_spec.rs, validation.rs, evaluator/hashes.rs.
2. Import worker: app/import.rs, parser.rs, search/archive.rs.
3. Search worker: search/session propagation and solver/portfolio paths;
   excludes archive.rs.

Root integrates, fixes other callers, updates GUI counters and current/wiki
documentation. One responsibility per worktree; no overlapping writes. Builds
and gates are scheduled serially by root.

## Acceptance and handoff

All imported and proposed builds obey the same immutable source ceiling.
Redistributing points preserves the ceiling; changing quest assumptions is
explicit. Baseline comparison, cancellation, owned-roll provenance and ordinary
candidate admission retain their existing meanings. UI counters show resolved
budgets and distinguish an assumed maximum from a save-derived limit.

Run focused business gates and the accepted full gate at integration. Record
actual counts and numerical/legal/identity disposition in the existing wiki;
do not create a replacement report archive.
