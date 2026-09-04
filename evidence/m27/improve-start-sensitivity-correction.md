# M27 improve start-sensitivity correction

Status: **RESOURCE-LIMITED**. The raw matrix is retained, but its provisional
`LOCAL-ONLY` label is superseded for topology inference.

## Why the raw result cannot answer the question

The matrix contains 12 cells. The mechanical audit found two independent
blockers:

1. Eleven cells reached the 2,000 full-evaluator request cap. Family A seed 73
   also reached the 20,000 allocator-probe cap. The runner reported
   `completed` because it checked only the wall limit. Work-cap hits must take
   precedence over that field. The study is therefore resource-censored.
2. The Family A and Family B inputs were old `[50,0]` source-derived or
   materialized fixtures. They were not the requested genuine `[50,50]`
   real-save inputs. The raw matrix therefore also violates the input protocol.

These blockers are independent. The raw numbers remain useful observations for
those exact fixtures only. They do not support `LOCAL-ONLY`, `BROAD-ENOUGH`,
or any basin/global conclusion about constrained `improve`.

## Preserved raw observations

The raw execution is in
[`improve-start-sensitivity-run-20260904/`](improve-start-sensitivity-run-20260904/).
It recorded 12 cells, 11 full-evaluator cap hits, one allocator-probe cap hit,
and the raw per-cell work, quality, action, hash, and structural-distance
records. Its report is preserved unchanged and is superseded by this audit.

Family C remains the approved
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED` fixture. Its source save SHA is
`d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548`, its
source hash is `cf478c8ca3fa7169`, and its repaired hash is `718b6f8f757a7325`.
The only selected repair is Main Hand augment
`b221a_enchant.dbr -> a25a_enchant.dbr`; Pierce changes from 77% to 85% and
all 14 roll seeds remain unchanged.

## Runner corrections

The retained study runner now:

- classifies a cell as capped from categorized work counters, even when the
  wall stop says `completed`;
- uses the conventional average of the two middle values for an even sample;
- loads an explicit input contract that distinguishes genuine feasible,
  source-derived, and feasibility-repaired fixtures, and fails closed when a
  requested class does not match.

Focused runner tests cover cap precedence, even-cardinality median, and
provenance mismatch. No production search or evaluator behavior changed.

## Decision and next evidence

The improve topology decision is **RESOURCE-LIMITED**. Do not infer whether
uniform compatible-action LNS is broad enough or local-only. Do not rerun or
extend this matrix in this checkpoint. If work resumes later, first obtain the
correct genuine inputs and authorize either action-family cost profiling or a
revised realistic raw-work budget. Do not restart controller research.

Discovery remains **PORTFOLIO-SUFFICIENT**. Data-drift work remains separate.
EvaluationSession is not started by this checkpoint.
