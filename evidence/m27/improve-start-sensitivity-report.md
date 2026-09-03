# M27 improve real-start sensitivity

Status: **WAITING_FOR_REAL_START_EVIDENCE**

This report closes the bounded start-sensitivity attempt. No LNS run occurred.
The current real-save corpus does not contain three materially different
feasible starts for one shared study problem.

## Scope and decision

The study target is the constrained `improve` route. The intended route is:

```text
feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling
```

The study did not compare ALNS or UCB. It did not change the controller. It did
not answer whether uniform LNS crosses real-build basins.

The result is a blocked study, not a search-quality result. Do not classify it
as `BROAD-ENOUGH`, `LOCAL-ONLY`, or `RESOURCE-LIMITED`.

The minimum owner input is one of these options:

1. Supply a third genuine Grenado/Sorcerer save with the same mastery and policy.
2. Approve use of Family C and approve the required repair for its Pierce deficit.

After that input, run the predeclared matched start matrix. Keep the current
artifacts unchanged.

## Current game identity

The CrossOver scan used the current installed game and data:

| Field | Value |
| --- | --- |
| Game version | `steam-build-24825149` |
| Executable SHA-256 | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| Data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| Evaluator fingerprint | `2866015982123520430` |
| Classes | `[2,5]` |
| Main skill | `records/skills/playerclass02/grenado1.dbr` |
| Source mastery | `[50,50]` |
| Source level | `100` |

The strict improve materializer also records its fixed study policy as emitted
mastery `[50,0]`. It cannot silently normalize a new real source to that setup.

## CrossOver source families

The scan found three source families. Family A and Family B pass the shared
feasibility gates. Family C is structurally distinct but fails the shared hard
floor. The source files and scan artifacts are retained for audit.

| Family | Save path | Save SHA-256 | Scan artifact | Scan SHA-256 | Gate result |
| --- | --- | --- | --- | --- | --- |
| A | `fixtures/import/owner_60420b38.gdc` | `60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952` | `/tmp/gdmm-real-start-scan-20260903/owner.json` | `08a15cb8dcf349980d11315af11b9f55e954c3143ee767599b149d358f696d3b` | all gates pass |
| B | `/Users/mycsina/Documents/My Games/Grim Dawn/Save/main/_bate em mim/player.gdc` | `0d517b4944a70da76c061aa25c2904533bcceaa26f294d1b13bbbec8d934f095` | `/tmp/gdmm-real-start-scan-20260903/local.json` | `983947129562ff6180f46495cc8a7cc06f23df6c68bf0ed1e205815dd1559451` | all gates pass |
| C | `/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/userdata/182501360/219990/remote/save/main/_bate em mim/player.gdc` | `d7b5e599275d59fb936d0a74ef7e23745025af9552ece46163f8693ff380d548` | `/tmp/gdmm-real-start-scan-20260903/steam.json` | `75533cae69b9c73b78c43d07bde8cfd31bae763e17a5d7574665c315ae62097f` | structural, policy, and requirements pass; hard floor fails |

All three sources report `steam-build-24825149` and the data fingerprint above.
The retained scan reports Family C with effective Pierce at `96%` and a
three-point cold deficit. The team handoff names Family C the Pierce-deficient
family. No repair is accepted in this report.

The following source aliases do not add a new family:

- `fixtures/import/sorcerer_v11_fixture.gdc` is normalized-build identical to
  Family A in the scan.
- `old.json` and `bak.json` are normalized-build identical to Family B.
- The prior normalized `tanky-dps` artifact has source mastery `[50,50]` and is
  not an honest start for the fixed `[50,0]` study.

The source audit also rejects duplicate showcase sources and sources with
ineligible mastery. See the preserved source-audit report for each disposition.

## Gate results

Family A passed the structural validator, policy, loadout, item requirements,
and hard-floor gates. Family B passed the same gates.

Family C passed the structural validator, policy, loadout, and item
requirements. Its constraint report failed. The effective values were:

```text
Fire 19, Cold 77, Lightning 124, Poison 96, Pierce 96,
Aether 107, Chaos 153, Vitality 114, Bleeding 105, Elemental 86
```

The scan reports a cold deficit of `3`. Its Pierce value is `96%`. The shared
study requires the accepted hard-floor set. Therefore Family C cannot enter
the matched LNS matrix without an owner-approved repair.

## Structural distance

Distances use the scan's Hamming and set-distance definitions. They count base
items, attachments, skill assignments, devotion nodes, and attribute
components.

| Pair | Base slots | Attachments | Skills | Devotion nodes | Attributes |
| --- | ---: | ---: | ---: | ---: | ---: |
| A / B | 0 | 1 | 1 | 0 | 2 |
| A / C | 4 | 14 | 15 | 0 | 4 |
| B / C | 4 | 15 | 15 | 0 | 4 |

Family A and Family B are the same base and devotion family. They differ only
in a small number of attachments, skills, and attributes. Family C is a
materially different gear and skill family, but it is not feasible under the
shared hard floor.

This leaves fewer than three materially different feasible real starts. The
study cannot measure final-front comparability, basin crossing, improvement
counts, evaluator work, allocator work, or kernel work.

## Study matrix disposition

The planned matrix was three starts by four seeds. It required the same build
policy, target, execution profile, candidate domains, uniform scheduler, and
resource limits for every cell.

| Measurement | Result |
| --- | --- |
| Feasible real starts | 2 accepted families, fewer than 3 required |
| Planned LNS cells | 12 |
| LNS cells run | 0 |
| Starting quality/front | not measured |
| Final quality/front | not measured |
| Structural start/final distance | not measured |
| Final-front overlap/comparability | not measured |
| Improvements per start | not measured |
| Cross-family moves | not measured |
| Evaluator, allocator, and kernel work | not measured |

No claim about LNS global adequacy follows from this stop. No resource limit
was reached. The missing evidence is a source-corpus blocker.

## Preserved evidence

The following artifacts remain authoritative history:

- [`improve-starts-preflight.md`](improve-starts-preflight.md), which records
  the earlier normalized three-start materialization and its supersession.
- [`real-starts-source-audit.md`](real-starts-source-audit.md), which rejects
  the non-honest third fixed-mastery source.
- [`real-starts-5050-audit.md`](real-starts-5050-audit.md), which records the
  stopped `[50,50]` pivot and its failed repair gates.
- [`real-starts/manifest.json`](real-starts/manifest.json), including the
  accepted bounded artifacts and their canonical hashes.
- `/tmp/gdmm-real-start-scan-20260903/`, the read-only CrossOver scan output.

No artifact was deleted, rewritten, or reinterpreted. No LNS, ALNS, UCB, or
controller comparison was started.

## Invariants and impact

This report is evidence-only. It has no production semantic change. It touches
the evidence plane and records bounded search-coverage diagnostics only.

Relevant contracts are `INV-SEM-02`, `INV-SEM-03`, `INV-EVAL-01`,
`INV-SRCH-01`, `INV-SRCH-07`, `INV-SRCH-08`, `INV-SRCH-09`, `INV-SRCH-10`,
`INV-INT-03`, `INV-EPI-02`, `INV-EPI-03`, `INV-ENG-01`, and `INV-ENG-02`.

The next owner decision is to provide a third genuine fixed-policy source or
authorize the Family C repair. Do not start the study before that decision.
