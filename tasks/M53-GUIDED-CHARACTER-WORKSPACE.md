# M53 — guided character improvement workspace

Status: ACTIVE (2026-11-10). The owner assigned the guided UI journey to root
and requested scoped Terra High workers for recommendations, trust boundaries,
constrained-search quality and internal lifecycle ownership.

## Preflight

- Current behavior: the native egui app separates Configuration, Build, Search
  and Results. Players configure paths, load data, inspect/import a save, edit
  constraints and start search themselves. Shared application semantics already
  enforce legality, physical ownership and saved point ceilings. Results carry
  actionable deltas and confidence, but lack a compact decision summary.
- Modules: gd-gui main/settings; gd-app product/outcome/inspection; evaluator
  confidence; search delta and bounded search fixtures.
- Invariants: INV-SEM-01/03/04/05, INV-EVAL-01/04/05,
  INV-SRCH-01/04/05/07, INV-INT-01/02/03/04/05,
  INV-EPI-01/02/03/04, INV-ENG-01/02/03/04/05.
- Inputs: current code, STATE, SYSTEM, existing GD wiki 09/10 and the accepted
  M52 gate. Existing counter/ownership semantics are preserved. SYSTEM's old
  imported-improve deferral is superseded by current code and STATE; its wording
  must be reconciled, not implemented as a new restriction.
- Exact gap: the player must assemble the workflow; recommendation facts lack
  hierarchy; matching confidence labels do not prove numeric error cancellation;
  realistic constrained quality remains unproven; picker state spans options.
- Files: root owns gd-gui main/workspace and control/wiki indexes. Recommendation
  worker owns a new gd-app product summary module and its export. Trust worker
  owns confidence.rs and the minimum shared delta integration needed. Quality
  worker owns new business fixtures/tests and one test-module declaration.
  Lifecycle worker owns a new picker state module; root wires it into the GUI.
  Shared hot files remain serialized. Workers may not write wiki/control files.
- Impact: INTERACTION, CONFIDENCE, RANKING, EVIDENCE. Confidence changes may alter trusted
  admission/coverage, so SEARCH_COVERAGE is declared. Any necessary persisted
  confidence identity change is PERSISTENCE and requires root disposition.
- Proof: focused business tests for decision facts, conservative trust and
  bounded quality; GUI compilation plus native visual/workflow inspection;
  then one serial full integration gate. No tests of wording, widget structure,
  serialization shape, telemetry, dispatch or cache internals.
- Non-goals: replacement UI framework, new numerical mechanics, guessed pet or
  quest rules, fitted calibration, game/save writes, evidence trees, global
  optimality claims, unreviewed strategy changes and repinned capture values.
- Stop conditions: contradictory game data, missing numerical evidence needed
  for a proposed formula, source/provenance loss, undisclosed impact expansion,
  or inability to preserve request identities and cancellation. Report the exact
  blocker; do not simulate completion with placeholders.

## Responsibilities

1. Root: guided Character → Allowed changes → Search → Compare flow, discovered
   Steam Cloud characters, readable loaded-source summary, a clear next action,
   constraints beside the build, and integration of recommendation summaries.
2. Terra recommendations: derive benefit, structural work, physical ownership,
   confidence and known/unknown cost from accepted product facts. No invented
   currency price or causal promise. Root owns rendering.
3. Terra trust: stop label-only cancellation, retain explicit unknowns and audit
   unsupported calibration claims. No numeric formulas. Any remaining live
   calibration/mechanics gap stays named and is not called resolved.
4. Terra quality: add a bounded, reproducible constrained-improvement quality
   suite with independently enumerated/derived answers, strict caps, locks and
   physical-source cases where supported. No strategy-specific counters or
   timing assertions. Report full-scale limitations honestly.
5. Terra lifecycle: one complete item-picker lifecycle with typed ownership of
   idle/loading/ready/failed states and stale request identity. Separate module,
   no concurrent edits to GUI main; root integrates call sites.

## Integration

Use isolated worktrees and compact handoffs with commit, files, impact,
invariants, actual checks and limitations. Only root schedules compilation and
long tests. Store durable findings in the existing GD wiki. Retain numerical
v14 unless a reviewed identity change is required by confidence persistence.

## Integration progress

The four Terra scopes are integrated. Focused main-checkout gates pass:
recommendation facts 3/3; combined confidence, allocation and quality gate 31/31.
The quality follow-up reproduced a valid rank-1 improvement lost when the
unrestricted rank-2 allocation exceeded a one-point respec limit. The allocator
now checks the existing central skill-change budget while exploring candidates
and retains final complete-build admission. Its two bounded fixture cases pass;
lock/ownership exclusions are independently scored, without claiming that this
skill-only route traverses the gear universe.

Relative numeric uncertainty is retained on both sides of comparison. Explicit
display-only diagnostics remain excluded. The unproven Grenado charge capture
claim is removed. The existing evaluator identity covers reports as well as
numbers, so root advances it to `gd-evaluator-semantics-2026-11-10-v15` to
invalidate reuse of old trust reports. Numerical formulas and ranking are
unchanged. No historical capture or fixture value is repinned.

The native debug app shows discovered Cloud characters, saved limits, main
attack selection, equipment/constraints together, a prepared compatible picker
and the search step. A cancel request is visible in the wide layout. Worker
drain in that debug experiment was slow; the app was closed normally before
release verification. This is not a release latency claim. Root added explicit
picker Close/Escape handling and a review list of active change limits. Release
workflow inspection and final integration gates remain pending.

## Reviewed archive follow-up

Root approved RANKING/SEARCH_COVERAGE after the v15 real-build witness exposed
baseline-cell rejection of a strict raw survival gain. Product fronts now may
retain a projected candidate within the baseline cell only when it is no worse
on every selected axis and strictly better on one. Candidate-cell compression
prefers raw dominance before its existing primary/hash tie break, so a strictly
better survival result is not lost to a hash tie. Legacy unprojected behavior,
exact duplicates, floors, directions, provenance and all feasibility gates stay
unchanged. Epsilons are not repinned. The CCarlos witness remains infeasible
under the selected Ascendant requirements; this change alone cannot admit it.
The Terra worker hit its quota after diagnosis; root owns this follow-up.

The owner additionally requested visual polish. Root is replacing oversized
inventory artwork with compact equipment controls and refining surfaces,
typography, spacing, step navigation and result hierarchy.
