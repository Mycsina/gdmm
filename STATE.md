# gdmm current state

This file is the current project cockpit. It contains current decisions and
open evidence. Historical detail stays in `OPTIMIZER_PROGRESS.md` and the
evidence files.

## Current product architecture

### Feasibility

The production feasibility boundary is the hybrid constraint kernel. It
produces ordinary canonical `Build` values. Central legality, policy,
requirements, constraint, and set-parity gates remain authoritative.

### Improve

The current improve operation uses compatible uniform LNS:

```text
feasible incumbent -> compatible LNS actions -> uniform scheduling
```

Global basin adequacy is open and resource-limited. Track this evidence debt
as `IMPROVE-TOPOLOGY-001` with status `OPEN / RESOURCE-LIMITED`.

### Discover

Discover is `PORTFOLIO-SUFFICIENT` at the tested objective and archive level.
The current product route is a multi-start skeleton portfolio with local
uniform LNS below it. M30 bounded productionization and semantic parity are
complete. The route does not claim global optimality or globally adequate LNS.

### EvaluationSession

M28 EvaluationSession foundation is complete and accepted. It keeps one loaded
runtime, a baseline and current `Build`, policy and context, typed mutations,
typed invalidation, comparisons, and delegated improve/discover operations.
M28 preserves standalone evaluation semantics. It is not a performance
project.

Imported static evaluation and named comparisons remain supported. Imported-roll
improve is a typed deferred operation until candidate-local roll identity can
cross the search boundary. It must not fall back to nominal rolls.

### Current milestone: M29 CLI consolidation (complete)

M29 is complete. Workflow commands now use thin presets and views over the
shared session and semantic operations. Loading, policy, target, execution,
roll, comparison, and assumption reporting use one shared contract without
changing evaluator or search semantics. The parity evidence is in
`evidence/m29/cli-session-consolidation.md`.

The shared
architecture is:

```text
load once
    -> baseline + current Build
    -> persistent policy/context
    -> typed mutation
    -> selective recalculation
    -> named comparison
    -> improve / discover operations
```

M28 accepts semantic identity first. It is complete and was not a performance
project. M29 must not become a performance project.

The next product milestone is discover productionization: use the accepted
multi-start skeleton portfolio with local uniform LNS below each start.
Productionization is separate from the completed M29 consolidation.

The `optimize` command is intentionally specialized and remains outside the
session improve operation because imported-addon search has different input
semantics. `explain` keeps ablation and report ownership as a pure diagnostic;
it shares session assumptions only for consistent presentation.

### Current milestone: M30 discover productionization (complete)

The production `discover` command now routes through the fixed portfolio
operation. The operation materializes skeleton starts, runs compatible uniform
LNS for each accepted start, and pools results through the discover-owned
archive. It records structural provenance and uses fail-closed checkpoint and
archive identity checks.

The full contract reserves 30 starts, 60 local runs, 120,000 evaluator
requests, and 1,200,000 allocator diagnostic probes. The bounded retry used 9
available skeletons, 27 starts, 54 local runs, 108,000 evaluator requests,
and 1,080,000 diagnostic probes. It did not redistribute unused reservation.

The retry recorded 27/27 feasible distinct starts, 54 local outcomes, 48
unique candidates, 52 pooled entries, and 17 archive entries. Ordered replay
inserted 25 entries, rejected 26 as dominated, and rejected 1 as a same-cell
duplicate. See `evidence/m30/discover-portfolio-productionization.md`.

The retry recorded six valid Bloody Pox starts with typed
`LocalFinalizationConstraintInfeasible` outcomes and no finalists. The tenth
skeleton omission is now explained by M31 as a stale Arcane Missile expected
path. M30 remains a bounded historical result. It does not claim a full
workspace gate result.

### Current milestone: M31 installed-data drift reconciliation (complete)

M31 is complete. The installed identity is Steam build `24825149` with data
fingerprint `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
The active registry and archetype fixtures use this identity. Old capture
corpora, registry pins, and incompatible operational paths are removed.

The ten pre-refresh failures were typed as `DataIdentityDrift`,
`HistoricalFixtureIdentityMismatch`, or `MutableFixtureDrift`. No parser,
model, evaluator, ranking, legality, policy, confidence, or search semantic
regression was found. No evaluator number was attributable to build 248.

The Arcane Missile omission was a stale expected path in the M30 cohort. The
path now matches `records/skills/playerclass05/arcanemissile.dbr`. Current
selection includes the row, and its 3/3 start gates pass.

M30 evidence is `PARTIALLY APPLICABLE`: its nine-family archive is valid for
the same 248 identity, while Panetti was not pooled. M31 does not rewrite the
old archive. Archive hashes remain report-only metadata.

## Evidence blockers

- `IMPROVE-TOPOLOGY-001`: obtain correct genuine improve A/B inputs and a
  sufficient realistic work budget.
- Current live sheet capture: obtain the exact three-state capture for sheet
  reconciliation.
- Owner tooltip and roll captures remain absent. Do not infer owner evidence
  from installed data or synthetic capture output.

`IMPROVE-TOPOLOGY-001` is evidence debt, not an M30 blocker. Discover remains
`PORTFOLIO-SUFFICIENT`; M30 bounded productionization is complete. Live-sheet
capture remains a separate evidence lane.

These evidence gaps do not block unrelated session work.

The next product milestone is narrow Bloody Pox finalization-path correctness.
Keep live-sheet capture and improve-topology work separate from that milestone.

## M27 evidence disposition

The discover portfolio evidence is current at the tested objective and archive
level. The improve matrix is resource-censored and used protocol-invalid old
A/B inputs. Its provisional `LOCAL-ONLY` label is superseded. The raw matrix,
source audits, and correction report remain unchanged under `evidence/m27/`.

The M27 checkpoint recorded 30/30 feasible distinct starts, 60/60 discover
cells, 54 improved cells, and 11 final pooled archive members. These values are
bounded study observations. They do not prove globally adequate LNS.

## Control-plane references

- `ROADMAP.md`: active and near-future work.
- `SYSTEM.md`: stable architecture and ownership rules.
- `docs/INVARIANTS.md`: cross-cutting contracts.
- `docs/EPISTEMIC_PROTOCOL.md`: evidence and supersession rules.
- `tasks/m28-evaluation-session.md`: M28 scope and proof obligations.
- `tasks/m29-cli-consolidation.md`: M29 scope and proof obligations.
