# M27 `[50,50]` real-start pivot audit

Status: **stopped; no feasible three-start `[50,50]` cohort was accepted**.
This pivot used the current owner, `tanky-dps`, and `knee` Grenado sources. No
mastery bars were changed, no broad skill respec was performed, and no LNS or
controller study was run.

## Source identity and raw hashes

All three sources use classes `[2,5]` and the Grenado main skill. Their source
JSON files omit a level field; the materializer's explicit output level is
100. Raw source records are:

| Source | Raw JSON SHA-256 | Raw canonical hash | Mastery | Result |
| --- | --- | ---: | --- | --- |
| `owner` | `3327a19d1bc5f8164bfe098ca217118085efd21a15eb96573ea138fe35fe91e5` | `8949771906268911992` | `[50,50]` | feasible without repair |
| `tanky-dps` | `9e08e53591801ff7fd57548ab31beb148572dae13be70bd546790aeacde25273` | `1020650195280336274` | `[50,50]` | bounded repair requires skill stage |
| `knee` | `eadb64953652ad1f2adcde6a84dd3fc1436d964edbd8642718b76b232b35f921` | `9839239426388003331` | `[50,50]` | kernel rejects baseline policy |

The owner source passed the shared structural, policy, loadout, requirements,
and hard-floor gates. `tanky-dps` was tested with the accepted bounded gear,
addon, and attribute stages only. The composed repair failed closed with
`StageNotPermitted(Skills)`: the proposed gear changes altered effective skill
bonuses, so accepting the result would require the unauthorized skill stage.
`knee` failed closed before repair with `INVALID_BASELINE`: its Grenado main
skill has rank 0 while the shared policy requires rank at least 1. Fixing that
would be a skill mutation, which is outside this pivot.

No repaired canonical hash is claimed for either rejected source. The prior
normalized `tanky-dps` artifact (`6556957477083283754`) remains preserved in
the earlier `[50,0]` evidence, but it is not valid evidence for this pivot.

## Structural-distance diagnostic

Raw source distances are Hamming/set distances over base gear, attachments,
skill assignments, devotion nodes, and attribute components:

| Pair | Base slots | Attachments | Skills | Devotion nodes | Attributes |
| --- | ---: | ---: | ---: | ---: | ---: |
| owner / tanky-dps | 14 | 34 | 20 | 66 | 3 |
| owner / knee | 14 | 31 | 24 | 66 | 3 |
| tanky-dps / knee | 5 | 23 | 6 | 0 | 0 |

The raw sources are structurally distinct enough, but feasibility and policy
gates prevent an honest bounded cohort. The pivot therefore stops rather than
changing mastery bars or reallocating skills.

The previous `[50,0]` materialization and its supersession audit remain
append-accretive evidence. A future improve study needs either a source that
already passes the fixed mastery and main-skill policy, or explicit owner
authorization for the required skill repair.
