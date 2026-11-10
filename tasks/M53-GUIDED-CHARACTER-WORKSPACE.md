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
- Impact: INTERACTION, CONFIDENCE, EVIDENCE. Confidence changes may alter trusted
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
