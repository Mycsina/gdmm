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

The approved work order is:

1. Reconcile the current owner's sheet from the fixed save and the smallest
   required live capture. Keep any unresolved residual named and bounded.
2. Complete the Onslaught blocker that discovery has already encountered.
   Model the smallest generic Onslaught behavior needed by the affected
   builds. Do not broaden this into a survey of unrelated mechanics.
3. Run the complete two-item owner oracle while keeping the production pair
   cap unchanged. Compare the oracle with the bounded solver and change
   candidate ordering only when the evidence supports a general fix.
4. Run the focused regression review, including the current owner, historical
   owner fixture, affected discovery results, gear advice, pet, damage-over-
   time, rotation, and one unaffected control.
5. Stop for owner approval.

The current capture, Onslaught, and pair-oracle reports must record their data
and build fingerprints. No owner evidence may be invented. Timing failures
caused by competing workspace workloads must be reproduced in isolation before
they are treated as product failures.

## After owner approval

The next likely product milestone is the interactive evaluation and mutation
backbone. Do not start it during this checkpoint.

Do not automatically start broad survival calibration, another mechanics
survey, a full discovery campaign, save writing, or UI work. Those items and
other deferred research remain in `RESEARCH_BACKLOG.md`.
