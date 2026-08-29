# gdmm current roadmap

This file records the product state and the next approved work. The research
backlog in `RESEARCH_BACKLOG.md` contains work that is not part of the current
checkpoint.

## Accepted product capabilities

The accepted build through `db15c0c` can:

- import a real Grim Dawn save with exact item identity and imported rolls;
- evaluate skills, devotions, attributes, components, augments, gear, pets,
  damage-over-time effects, procs, and rotations through shared evaluator
  paths;
- find baseline-relative improvements with explicit change budgets;
- use practical damage and target-by-execution evaluation;
- produce typed two- to four-dimension fronts and baseline-relative change
  costs;
- discover new build skeletons through a bounded search funnel;
- attach confidence and clear reasons to supported, approximate, and
  unsupported mechanics;
- give exact one-item and bounded two-item advice from personal stash, shared
  transfer stash, and GDIA data;
- preserve physical item identity, duplicate copies, exact rolls, ownership
  source, legality, and local coupled repair for gear advice.

These capabilities use one shared evaluation model. A restricted workflow
does not create a second evaluator or search system.

## Current checkpoint

The current owner build is the fixed save
`fixtures/import/owner_60420b38.gdc`. Its current model output is:

```text
combat DPS: 300596
sheet DPS: 125914
```

The current live sheet has not yet been captured. The historical owner sheet
value `160642` remains a regression reference, not the target for the changed
owner state.

The checkpoint result is:

1. The static sheet ledger is complete. Current live evidence is still
   required before the first live/model divergence can be identified.
2. The supported Onslaught generator subset is generic and evidence-backed.
   Unknown consumer behavior now fails closed and cannot create a trusted
   finalist.
3. The bounded one-item and two-item production advice paths remain valid.
   A complete two-item oracle is deferred. Its smallest owner shard took
   4.41 hours and produced no partial result, so it is not a checkpoint gate.
4. The focused regression review covers the current owner, historical owner
   fixture, affected discovery results, gear advice, pet, damage-over-time,
   rotation, and one unaffected control.
5. Stop for owner approval.

The current capture and Onslaught reports record their data and build
fingerprints. No owner evidence may be invented. The complete pair oracle can
resume only when its progress and restart behavior make the cost observable.
Timing failures caused by competing workspace workloads must be reproduced in
isolation before they are treated as product failures.

## After owner approval

The next likely product milestone is the interactive evaluation and mutation
backbone. Do not start it during this checkpoint.

Do not automatically start broad survival calibration, another mechanics
survey, a full discovery campaign, save writing, or UI work. Those items and
other deferred research remain in `RESEARCH_BACKLOG.md`.
