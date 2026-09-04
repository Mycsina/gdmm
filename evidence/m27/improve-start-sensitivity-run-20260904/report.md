# M27 improve start sensitivity execution

Status: complete. The runner's mechanical classification is `LOCAL-ONLY`.

## Fixed execution

The matrix ran all 12 unique cells: Families A, B, and C with seeds 17, 29,
41, and 73. The command and raw stdout/stderr are in this directory. The
process used one Rayon worker, nominal rolls, practical execution, the full
player-usable item domains, uniform compatible-action LNS, one restart, a
60,000 ms wall limit, 2,000 full evaluator requests, and 20,000 allocator
probes per cell.

The installed data provenance is `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` and the evaluator data fingerprint is
`2866015982123520430`. The study code commit was
`7d48ea6f9168c518c79baea931718b175276fde2`.

Family A and Family B are the accepted real-source materialized starts, with
mastery `[50,0]`. Family C is the accepted
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED` start, with source mastery
`[50,50]`. Mastery is source-preserved and is not a policy restriction. The
Family C source save SHA-256 is
`d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548`; the
repair changed only the Main Hand augment from
`records/items/enchants/b221a_enchant.dbr` to
`records/items/enchants/a25a_enchant.dbr`, closing Pierce from 77% to 85%.
The 14 source roll entries are preserved. The complete repair alternatives
remain in `evidence/m27/family-c-repair/family-c-repair-result.json`.

## Per-family results

| Family | Start quality | Final qualities by seed 17/29/41/73 | Improvements | Distinct candidates | Accepted | Mean elapsed ms | Final front points |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| A | 7,891.64 | 8,760.34 / 10,455.76 / 12,150.46 / 10,089.54 | 7 | 19 | 11 | 3,077 | 11 |
| B | 51,365.62 | 61,608.65 / 61,608.65 / 55,301.20 / 95,195.34 | 4 | 10 | 6 | 4,238 | 9 |
| C | 51,505.33 | 51,505.33 / 51,505.33 / 51,505.33 / 60,677.18 | 1 | 3 | 2 | 4,994 | 5 |

All families had at least one improving seed. The worst-to-best median final
quality ratio was `0.1638`. Pairwise final-front coverage was zero in both
directions for A/B, A/C, and B/C under the runner's archive-cell and
dominance comparison. All 12 final builds remained nearest to their own
starting family. No run crossed into another family's structural region.

The final build distances from their own starts were:

* A: base gear 0, attachments 0, skill L1 0 or 50, devotion difference 3–7,
  attributes 0 or 2, set difference 0 or 3, weapon/form difference 0–2.
* B: base gear 0 or 3, attachments 0 or 6, skill L1 0 or 50, devotion
  difference 0–6, attributes 0, set difference 0 or 4, weapon/form
  difference 0 or 1.
* C: base gear 0, attachments 0, skill L1 3, devotion difference 0,
  attributes 0 or 2, set difference 0, weapon/form difference 0.

## Work and stop observations

Across all cells, categorized work was:

| Counter | Total |
| --- | ---: |
| constraint checks | 80,547 |
| validation checks | 64,103 |
| allocator probes | 68,379 |
| fast evaluator requests | 64,708 |
| full evaluator requests | 22,100 |
| rotation evaluations | 22,100 |
| fold requests | 24,032 |
| score requests | 64,708 |
| kernel solve requests | 0 |

All cells completed without a process error, backend failure, or partial
output. The configured full-evaluator allowance was reached in every cell
(2,003–2,005 recorded requests, including baseline work). The allocator
allowance was reached in Family A seed 73 (20,000 recorded probes). The
runner's `stop` field reports `completed` because it only records a wall cap;
the raw work counters above are the authoritative cap observations. No
budget was extended.

## Decision

The runner mechanically reports `LOCAL-ONLY`: every family moved in at least
one seed, but final quality and front comparisons remain materially separated,
and no final build crossed its starting structural family. This is evidence
that uniform compatible-action LNS remains a local optimizer for this tested
real-start problem. It does not judge discovery, adaptive controllers, or
global LNS adequacy.

Raw per-cell records, action telemetry, hashes, source identities, and data
identity are in `improve-start-sensitivity.json`.
