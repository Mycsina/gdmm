# Post-gear validation checkpoint

Date: 2026-08-29

## Decision

The player-facing paths are ready for owner review. Onslaught can no longer
reach a trusted frontier through an evaluator gap. The bounded gear solver
still gives an honest negative result for the current owned items.

Two items remain open. The current live sheet needs three small owner
captures. The complete two-item oracle is deferred because it is validation
work, not a product blocker. Its smallest owner shard took 4.41 hours and
published no partial result.

## 1. Commit

The final implementation SHA before this report is
`1def9f0a3f6dffd85fb7a95e5ca233d2877d0970`. The report-only handoff commit
contains this file and the final state documentation.

## 2. Gates and test counts

The final tree passed these gates without competing search workloads:

| gate | result |
|---|---|
| `cargo fmt --check` | passed |
| normal workspace Clippy | passed; known older warnings remain |
| fast profile | 1,003 passed, 72 skipped |
| full profile | 1,070 passed, 5 skipped; 445.248 seconds |
| workspace documentation tests | 0 tests; all seven crates passed |
| focused evaluator combo tests | 6 passed |
| focused rotation combo test | 1 passed |
| focused gear and oracle tests | 26 passed |

Strict Clippy is not a gate for this checkpoint. No new warning was added.

## 3. Current owner input

The fixed save is `fixtures/import/owner_60420b38.gdc`.

```text
character: bate em mim
level: 100
classes: [2, 5]
main attack: Grenado
save size: 51,990 bytes
save sha256: 60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952
imported spec sha256: 1c9bd055dea1fbd960de0db1e0abe04339723189cb0f4bba4868d247d3c5afa3
owned-item input sha256: d5e07aee0c59e366f4a78e845e0a41b5b4ef6126589bbe4b9e83b3607de85c7f
```

The save in the CrossOver bottle is byte-identical to the fixed fixture.

## 4. Current live capture

No fresh live capture was supplied. Historical sheet value `160642` is not
used as a target for this changed build.

## 5. Sheet reconciliation

The current model reports:

```text
combat DPS: 300596
sheet-mode DPS: 125914
sheet per-hit: 95167
sheet rate: 1.3231/s
practical rotation DPS: 188003
```

The model-side calculation is reconstructed. The first live/model divergence
cannot be located without current game values. This task is
`WAITING_FOR_OWNER_EVIDENCE`, not a failed parity claim.

## 6. Named residuals and confidence

| name | bound | confidence |
|---|---:|---|
| H1: chance modifier routing | authored 250 points; expected model term 75 | channel split supported; display consumer unknown |
| H2: Tempest sheet exclusion | 0 to about 250 lightning-percent points | tentative; historical only |
| H3: flat source or sheet skill mix | at most about 19,569 per hit before live comparison | unknown |
| H4: transmuted tooltip tree-flat exclusion | within the same 19,569 per-hit model boundary | modeled; live validation pending |
| H5: charge-cycle display rounding | bounded by current recharge and cast-time display values | formula supported; current display unknown |
| H6: saved state and live state differ | no numeric bound without a current capture | snapshot difference confirmed |

The minimum request has three states: equipped in town without temporary
effects, naked, and equipped with only the Tempest star removed when legal.
The exact screens and falsification rules are in
`evidence/m23/capture-request-owner.md`.

## 7. Onslaught behavior implemented

The evaluator now supports this generic subset:

- A proven weapon-pool activation generates one shared stack.
- Equal active caps form one stack cap. Allocated modifier cap bonuses count.
- The authored duration expires the pool. Generation refreshes expiry.
- The installed melee or ranged gate uses the evaluated attack speed.
- Unknown weapon mode, unequal caps, or a non-generator scheduled action fail
  closed.

No damage multiplier or stack consumption was guessed. Consumer eligibility,
target-event timing, same-action ordering, spend reduction, unequal caps,
pets, retaliation, and auto-cast behavior remain unsupported.

## 8. Onslaught cohort before and after

The earlier affected finals were led by Onslaught `[5,10]` at 117,179 DPS
and `[2,10]` at 82,717 DPS. Both were approximate.

The focused rerun produced:

| pair | main skill | DPS | practical DPS | confidence | trusted ordering eligible |
|---|---|---:|---:|---|---|
| `[5,7]` | Panetti | 130,714 | not emitted by this funnel | unsupported | no |
| `[4,5]` | Blade Trap | 90,769 | not emitted by this funnel | approximate | yes |
| `[5,10]` | Onslaught | 77,224 | not emitted by this funnel | unsupported | no |
| `[1,2]` | Cadence | 64,417 | not emitted by this funnel | approximate | yes |
| `[1,10]` | Onslaught | 57,679 | not emitted by this funnel | unsupported | no |
| `[2,10]` | Onslaught | 45,452 | not emitted by this funnel | unsupported | no |
| `[6,10]` | Onslaught | 38,918 | not emitted by this funnel | unsupported | no |

The focused command filtered and renumbered skeletons. This changed search
seeds. Therefore, the DPS values are not a pure semantic before-and-after
comparison. The confidence result is valid: the normal gate ranks every
unsupported Onslaught result below trusted competitors. Onslaught no longer
ranks highly because missing behavior was treated as supported.

## 9. Complete owner two-item oracle

The complete oracle did not finish and makes no claim about the best pair.
The smallest shard was Ring 1 by Ring 2:

```text
raw assignments: 23,409
wall time: 15,889 seconds (4.41 hours)
CPU time: 52.1 hours
peak resident memory: 3.34 GB
published shards: 0
```

Output is atomic, so the stopped run has no accepted partial statistics for
feasible pairs, evaluator calls, best candidate, or best gain.

## 10. Bounded solver versus oracle

No exact comparison is possible because the oracle did not complete. The
bounded result remains explicitly capped. It is not proof that no improving
pair exists.

## 11. Pair prioritization

No production ordering, pruning, threshold, or cap changed. There is no
completed oracle evidence that supports such a change.

## 12. Current gear advice

The owned-item input contains 4,281 rows. The resolver found 4,114 rows and
included 4,058 under the selected ownership policy. Physical identity,
duplicates, rolls, and source remain distinct.

The one-item pass found no strict upgrade in any of 14 slots. The combined
bounded run used 229,308 evaluations with repair beam 1. It found no two-item
upgrade and skipped 2,801 pair combinations at the configured cap. Baseline
practical DPS was 188,002.52 and baseline survival was 300.

## 13. Focused regressions

- Current owner: 300,596 combat DPS, 125,914 sheet-mode DPS, and 188,003
  practical DPS.
- Historical imported-roll owner fixture: passed without a fixture change.
- Pet smoke: 1,450.5 DPS.
- Damage-over-time smoke: 992.0 DPS.
- Rotation smoke: 841.2 DPS.
- Onslaught cohort: unsupported consumer cases remain outside the trusted
  frontier.
- One-item and bounded two-item advice: no strict owned upgrade found.

## 14. Unaffected control

The spam archetype remained at 373.9 DPS. No unexpected shared semantic
movement was found.

## 15. Fixtures, fingerprints, and versions

No fixture was repinned. The data fingerprint remains
`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.
The root database SHA-256 remains
`2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd`.
The evaluator semantic identity changed to
`gd-evaluator-semantics-2026-08-29-v9` because Onslaught rotation and
confidence behavior changed.

## 16. Outstanding owner evidence

Task A still needs the three-state capture in
`evidence/m23/capture-request-owner.md`. A fresh save must accompany the
screens if the live character changes before capture.

## 17. Deferred work

- Resume the complete owner pair oracle only after it has visible progress
  and smaller resumable units, and only when the result will change a product
  decision.
- Reconcile the current sheet after the minimum live capture arrives.
- Extend Onslaught consumer behavior only from engine or controlled live
  evidence.
- Keep strict-lint cleanup and the broad research topics in the backlog.
- Do not start survival calibration, another broad mechanics survey, a full
  discovery campaign, save writing, or UI work during this checkpoint.

The next likely product milestone after owner approval is the interactive
evaluation and mutation backbone.
