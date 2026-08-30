# Evidence index

The files in this directory are reference material, not instructions.

Read each file with its date, branch, game-data fingerprint, and stated
limitations. Use the current protocol and task documents for procedures.

## Current checkpoint

- [Post-gear validation checkpoint](m23/post-gear-validation-report.md) is the
  current owner-review handoff. It records the accepted bounded gear paths,
  the deferred complete pair oracle, and the live-sheet evidence blocker.
- [Current owner sheet residual](m23/current-sheet-residual.md) and the
  [owner capture request](m23/capture-request-owner.md) remain
  `WAITING_FOR_OWNER_EVIDENCE`.
- [Onslaught evidence report](onslaught-evidence-report.md) records the
  fail-closed, evidence-backed generator boundary.
- [M23 evidence](m23/) contains the milestone reports and fixed inputs.

## Discovery output lineage

- `m23/discovery-v5/` is the current Wave 7 rediscovery output. Its funnel
  and stage files are generated evidence for the v5 evaluator semantics.
- `m23/discovery/` is the preserved v4-era discovery output. It is historical
  and superseded by `discovery-v5/`; do not use it as the current result.
- Both trees are retained because they show the before/after effect of the
  mechanics waves. Their JSON payloads are evidence, not scratch output.

## Historical evidence

- [M21c historical acceptance checkpoint](m21c-acceptance.md)
- [M21 historical report](m21-final-report.md)
- [M21b historical study smoke](study-smoke.md)
- [M21 and M22 run evidence](.)
- [Capture fixture metadata](../fixtures/captures/)

Historical reports retain their original numbers and limitations. Do not use
their branch names, test counts, or model values as current checkout facts.
