# M23 mechanics backlog — unmodelled combat terms

Compiled 2026-08-25 from confidence classification sites, evaluator gaps,
rotation scheduler limits, proc parsing, and audit debt. One row per
family. This table is the work list for per-family implementation
subagents ordered by expected DPS impact on discovery-style builds.

Context: every Wave 7 discovery finalist carries label `unsupported`,
and the strongest raw engine (Grenado, 199148 DPS) is demoted by the F4
gate because item-proc mechanics are unmodelled.

| # | family | eval path | state today | DBR data | size | validation |
|---|--------|-----------|-------------|----------|------|------------|
| 1 | Non-attack auto-cast triggers: when-hit, crit-hit, block, on-kill, low-health, cast-buff | `procs.rs::is_bindable` (only OnAttack/OnCrit), rotation binds nothing, DPS zeroed | RESOLVED 2026-08-25 wave 2: trigger streams modeled on both paths | yes: `triggerType` + `chanceToRun` | M-L | owner fixture stormfield + Stormcage rows; capture request open |
| 2 | Proc-carried buff/debuff payloads (uptime-weighted conditional stats) | RESOLVED 2026-08-25: payloads fold into the combat base at §8.1 uptimes (static defaults / rotation ledger); enemy debuffs route through per-type slots consumed by compute_rr's stack rule; dedupe vs the damage pipeline by construction; ledger residual 0 on a proc-heavy carrier (evidence/m23/mech-fold.md) | modeled (uptime-weighted) | yes: `buffSkillName` link parsed | done | ledger exactness gate; no fixture pin moved |
| 3 | Pet model: summon uptime, pet attack speed, pet crit, player-scaling pets | `build.rs::pet_dps`: static rate only, no crit, continuous uptime assumed | RESOLVED 2026-08-25 wave 1c: pet attack speed, crit roll, TTL uptime modeled | partial | M-L | pet-300 campaign exists; no uptime capture |
| 4 | Default-attack filler stream for non-WPS mains | RESOLVED 2026-08-25: scheduler weaves deterministic filler swings into idle windows (toggleable --no-filler); filler hits feed attack triggers and their own proc chances; relaxed-profile carrier +12.1% DPS, charge-pool stream byte-identical | modeled (approximate cadence, labeled) | yes | done | owner fixture + unit tests |
| 5 | Damage-pool skill-side bonus term (`bonus/100`, Tempest star) | RESOLVED 2026-08-25: chance-gated `offensive{X}Modifier` (non-zero `{field}ModifierChance`) routes into a per-type bonus bucket staging the skill's Value stream x(1+sum/100); sources excluded from char pools (RE verdicts, KB 04 SkillAttributeStore wave); player-wide carriers = stars/toggle buffs/granted toggles, chain-local = tree modifiers, payload-local = proc payloads | modeled (structure static-confirmed; magnitude capture open — |base| audit -15%) | yes: `{field}ModifierChance` | done | sorcerer anchor re-pinned (153,043 -> 190,459, evidence/m23/poolbonus.md) |
| 6 | Stochastic cooldown-reset passives (Ulzuin's Chosen) | expectation formula q*a+(1-q)*max(C,a) | modeled (documented assumption) | yes | S-M | ulzuin anchor test passes |
| 7 | Per-cast energy charges / burst stutter / dry-out | rotation charges energy at stream-average cost | approximate under burst | yes | M | quality.rs gates; no capture |
| 8 | Timed-buff uptime weighting in static mode | duration buffs folded always-on | APPROVED by owner 2026-08-25: uptime-weighted static fold (always-on unfairly favors timed buffs) | yes | M | sheet-anchor exercises fold |
| 9 | Per-type CC resists (`defensiveStun` etc.) | sheet folds generic CC only; survival side | RESOLVED then REVOKED on the survival path (2026-08-25 survivalcorr owner ruling: "opponent-dependent, not worth modeling"): the six fields stay parsed/classified Supported and fold on the sheet, but no survival calculation consumes them; presets' CC streams are descriptive only (evidence/m23/survivalcorr.md) | yes: field names known | done | zero-CC equivalence pinned by unit test |
| 10 | `characterEnergyAbsorptionPercent` | not consumed anywhere | RESOLVED 2026-08-25 wave 1a + RE: income-only term, report-only | yes | S-M | owner decision required |
| 11 | Unclassified field campaign (30062 pairs / 335 fields incl. `characterRunSpeed`, `healSkillDelay`) | `coverage.rs::classify_field` fails dev audit by contract | unknown semantics | names known | M per cluster | live audit tests (opt-in) |
| 12 | Secondary/pet-fired attacks (`Skill_Secondary`, `Skill_PetAttack`) | riders + PetModifier RESOLVED 2026-08-25 (evidence/m23/mech-secondary.md): per-activation attack riders fold into their parent's hit; pet modifier nodes scale the pet pool; drop/orbit/tether/fork/on-kill/buff secondaries stay unsupported with reasons | 5/21 templates supported (384/486 records) | yes | M-L | census test pins classification; live-data attachment tests |
| 13 | Static-mode DoT stacking/refresh dynamics | RESOLVED 2026-08-25: static path already shares compute_dot with the ledger; formula documented, five unit tests pin saturation/refresh/cap; ledger clamp aligned (regression test failed pre-fix) | modeled (expected value) | yes | done | ledger exactness gates |
| 14 | Attacker fumble + Bernoulli block variance in survival | compound-Poisson percentile squares expectation | CLOSED won-t-fix per owner 2026-08-25: effect too tiny to model | partial | S | magnitudes already flagged approximate |
| 15 | Weapon speed tags VeryFast/VerySlow | RESOLVED 2026-08-25: Fast/Average/Slow factors capture-validated as-is; VerySlow evidence self-contradictory — factor flagged whenever equipped via confidence component; falsifiable contract documented (one observation settles it); reachability VeryFast x222 / VerySlow x189 in root DB | constants stand, VerySlow honestly marked | yes | done | one in-game observation per contract |
| 16 | Cast-animation residual (0.35725 vs 0.357) | capture-implied constant spread <0.1% | documented residual | yes | S: accept as-is | Grenado anchor |
| 17 | Weapon-swap second set | policy-rejected with warning | unsupported by policy (M8 stance) | n/a | L: parked, do not fan out | n/a |

## Parallel-safe groups (disjoint functions)

- Group A: #1 trigger streams (rotation event loop + procs binder)
- Group B: #3 pet model (`pet_dps` + report section)
- Group C: #5 pool-percent term — RESOLVED 2026-08-25 (m23/poolbonus)
- Group D: #9 CC resists + #10 energy absorption (sheet fold + survival defense)
- Group E: #15 weapon tags (pure constant fix), #13 DoT dynamics (`compute_dot_terms`)
- #6 resets and #7 energy stutter sit in the same scheduler but distinct passes; sequence 7 then 6

## Sequenced pairs (shared structures)

- #2 depends on #1: fold payloads onto the trigger stream #1 creates
- #4 depends on #1/#7: filler actions enter the same event machinery
- #2 and #5 share `compute_hit` input plumbing; serial only
- Every evaluator-visible family needs one coordinated semantic-version bump plus fixture re-pin review; land one per merge window

## No supporting evidence — do not invent work

- Rebound behavior: zero references anywhere. Needs an owner observation first.
- Projectile-count effects on single-target DPS: clear-score hook exists; no claim they change headline DPS. Relevant only if multi-target becomes a ranked objective.
- Toggle upkeep drain: upkeep parses as zero in current data; channel drain is modeled. No gap.
- Speed caps and cap-raising modifiers: fully modeled.
- Conversion chains and RR stacking order: rule-validated on the owner build. The only genuine RR gap is family #2.
