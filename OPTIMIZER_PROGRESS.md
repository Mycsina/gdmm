# Optimizer semantic-change log

This file records current M23 changes to the feasible set, evaluation output,
ranking, or search coverage. Detailed evidence stays in `evidence/m23/`.

## 2026-09-06 — M31 installed-data drift reconciliation complete

M31 closed the installed-data drift review as `DATA` and `EVIDENCE` work.
The active identity is Steam build `24825149`, fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, with
the reviewed executable, ARZ, and ARC hashes in
`evidence/m31/data-drift-reconciliation.md`.

The old ten failures were typed as identity drift, historical fixture identity
mismatch, or mutable fixture drift. The latest-only tree now contains the 248
registry and archetype rows. Obsolete capture corpora, old registry pins, and
old operational paths remain removed. Archive hash metadata is report-only.

The Arcane Missile omission was a stale expected path in the M30 cohort. The
production path now uses `records/skills/playerclass05/arcanemissile.dbr`.
Current selection and all 3/3 Panetti start gates pass. This change does not
alter parser, model, evaluator, ranking, legality, policy, confidence, or
search semantics.

M30 evidence is `PARTIALLY APPLICABLE`: its nine-family archive is valid for
the same 248 identity, while Panetti was not pooled. M31 did not rewrite that
archive or claim a retroactive Panetti result.

Focused gates passed: registry 6/6, archetype 1/1, current capture 3/3,
store-cache 1/1, mutable 3/3, and the current Panetti focus. The fast gate
passed 1167/1167 with 67 skipped. The full gate passed 1228/1228 with 6
skipped. Eight documentation suites passed with zero tests. Normal clippy
passed with existing warnings. Strict clippy retains only the old
`type_complexity` warning.

No evaluator number is attributable to build 248. Owner tooltip and roll
captures remain absent. The next product milestone is narrow Bloody Pox
finalization-path correctness. Keep live-sheet capture and improve-topology
work separate.

## 2026-09-05 — M30 persistence identity closeout

The bounded M30 retry remains accepted at 27 starts, 54 local runs, and 17
retained archive entries. The reviewed integration state is
`8cdab60705c3f66d1cfaedfb9b93d9cca0992b7a`; this closeout supersedes only the
earlier code-state pointer, not the retry measurements.

The CLI parity digest moved from `0x757b779ca5bf176b` to
`0xf47b44c08f948f4c` because canonical saved output now preserves the
defaulted `level: 100`. The nominal fixture now declares `level: 100`
explicitly. Archive entry hashes and points are unchanged. This is a
`PERSISTENCE` identity disposition; evaluator numbers, ranking, and archive
admission semantics did not change.

Closeout gates passed: `gd-search` portfolio 14/14, `gd-cli` portfolio 14/14,
the digest test 1/1, formatting check, workspace check, and diff check. The
mutable CrossOver transfer fixture failure and installed build-24825149 data
drift remain separate evidence lanes. No fixture or data repin occurred.

## 2026-09-05 — M30 bounded retry complete

The earlier pending-final-gates disposition is superseded by the bounded retry
at integration commit `f5ec3d932094e4e741f182462b5b19ec0681458c`.

Installed build `24825149` provided 9 skeletons. The tenth skeleton was
missing because of separate live-data drift. The retry produced 27/27 feasible
distinct starts with all central gates passing. It ran 54 local replicas:
27 completed and 27 evaluator-budget exhausted.

The retry produced 48 unique candidates and 52 pooled entries. Ordered replay
inserted 25 entries, rejected 26 as dominated, and rejected 1 as a same-cell
duplicate. The final archive retained 17 entries.

The fresh run took 131.88 seconds. Checkpoint reuse took 79.26 seconds and
kept local mtimes and hashes unchanged. The retry reserved 108,000 evaluator
requests and 1,080,000 allocator diagnostic probes with no redistribution.

Six valid Bloody Pox starts received typed
`LocalFinalizationConstraintInfeasible` outcomes and produced no finalists.
These results prove bounded productionization and semantic parity. They do not
prove global optimality or globally adequate LNS. No data repin occurred.

## 2026-09-05 — M30 initial acceptance pending final gates (superseded)

M30 production code is accepted at `c1f24b5` pending the bounded real-cohort
rerun, checkpoint reuse run, and final project gates. `gdmm discover` now uses
the fixed multi-start skeleton portfolio with compatible uniform LNS below
each accepted start. Discover retains ownership of local results, checkpoint
identity, Pareto output, and archive admission.

The fixed contract reserves 30 starts, 60 local runs, 120,000 evaluator
requests, and 1,200,000 allocator diagnostic probes. It uses portfolio,
start, and local seed domains with local seeds `{17, 41}`. It does not
redistribute unused reservation. The allocator value is diagnostic when the
operation does not enforce it.

Focused tests pass: 14 `gd-search` portfolio tests and 14 `gd-cli` portfolio
tests. The installed-data smoke test failed closed with `BuildHashMismatch`;
it is not accepted as a real-data result. The integration owner must resolve
or classify this failure.

M30 keeps Bloody Pox as narrow typed evidence debt:
`LocalFinalizationConstraintInfeasible`. This status does not claim an absent
structural family, unsupported mechanic, confidence failure, or data drift.
M30 does not claim global optimality or globally adequate LNS. See
`evidence/m30/discover-portfolio-productionization.md`.

## 2026-08-26 — M23 modsum: one additive expected-value percent pool

The static DamageAttributeStore verdict supersedes the earlier staged
skill-bonus interpretation. Chance-gated `{field}Modifier` entries now join
one typed additive percent accumulator as `value * chance/100` (chance 0 is
bare; chance >=100 is full). Deterministic evaluator, rotation, ledger,
procstream, and closed-form proc-credit paths all consume this same EV read.
The evaluator semantic identity is v7. No current path models Bernoulli
variance; full authored values remain a future actual-roll concern.
The data also exposes `offensiveSlow{Type}ModifierChance`; direct offensive
accumulator evidence does not establish its DoT semantics, so those fields
remain explicitly outside this change and require a separate capture.

The debug acceptance command is blocked by the existing unclassified-field
audit. The release binary evaluates the imported acceptance build at
SHEET-MODE dps 125,914 (per-hit 95,167 at 1.323/s; combat DPS 300,266).
The release rerun is combat DPS 300,596. The +330 over the prior 300,266 rerun
is the Tempest +75 player-wide EV reaching the full proc payload; no direct gear
source for this delta appears in the acceptance ledger. The game anchor remains
160,642, a measured -21.6% residual assigned to the separate flat/composition
audit. The integration tree must update `fixtures/repin-diff.md` with both
historical repins.

## 2026-08-26 — M23 ev-sheet: expected-value sheet semantics for chance-gated modifiers

KB 04's static pass proved the engine's display accumulators weight every
chance-gated `{field}Modifier` entry by chance/100 (expected value), while
live combat rolls the chance stream per application (Bernoulli-full). The
family-#5 Modifier stream now carries BOTH readings through one rule split;
the SHEET-MODE verification line moves to the display reading.

- `SkillInputs` gains `bonus_sheet` next to `bonus` (`player_wide_skill_bonus`
  returns a matching `StreamBonus { combat, sheet }`). Collection is shared:
  each gated entry contributes its authored value to `combat` and
  value x chance/100 to `sheet`; chance >=100 counts as ungated in both,
  chance 0/absent never routes (existing rule untouched).
- Consumption split (one principled rule): the per-hit math
  (`compute_hit::combat_mult`, the rotation scheduler's hits, proc-trigger
  payloads) stages the AUTHORED bucket — scheduled windows that pass count
  in full; the tooltip/sheet identity (`tooltip_mult`/`terms_total` via
  `bonus_scalar`, hence the CLI SHEET-MODE dps line and
  `MainSkillDps.sheet_dps`) stages the EV bucket. The damage ledger keeps
  mirroring the per-hit math on the authored bucket, so ledger-vs-evaluator
  reconciliation is unchanged.
- Acceptance anchor re-pinned: SHEET-MODE dps 190,485 -> 156,435 on the
  sorcerer_ZP4m7YGZ carrier (game anchor 160,642: -2.62% residual here,
  +0.26% under the alternative retaliation-share reading the prior tooltip-EV
  experiment measured, +18.6% for the numerically refuted full-value model;
  ambiguity band documented in KB 04). Combat DPS on the same carrier is
  byte-identical (293,549).
- No feasible-set change: search scores, fold-path DPS, archetype rows, and
  the bench optima table are untouched by construction (fast profile 932/932,
  zero fixture-row edits besides the sheet anchor itself — see
  fixtures/repin-diff.md). EVALUATOR_SEMANTIC_VERSION not bumped here
  (orchestrator bumps at merge).

## 2026-08-25 — M23 survivalcorr: CC leaves the survival model; authored DoT pressure joins it

Two owner rulings implemented together (evidence/m23/survivalcorr.md).
Both change survival outputs by design; DPS outputs, the feasible set,
and locked fixture pins are untouched.

- CC removed (owner ruling: "opponent-dependent, not worth modeling"):
  no survival outcome consumes any CC resist anymore. PlayerDefense and
  breaker payloads carry no CC fields (compiler-enforced); sustain runs
  at full rate in every scenario. The six defensive*Type fields stay
  parsed/classified Supported — documented unused at every consumption
  site. Presets keep cc_chance/duration/kind as descriptive metadata.
- The OQ-CC-1 "crowd-control resist join" confidence component is GONE:
  the join is never computed; the KB ruling note sits at the former call
  site (confidence.rs). OQ-CC-2/OQ-CC-3 are moot on this path.
- Incoming DoT ticks (owner-approved): each preset authors an expected
  DoT application profile (steady-state DPS x applications/s x mean
  duration per type; qualitative calibration light-trash ~66 DPS to
  celestial ~3,100 DPS, all flagged Approximate). Pipeline position:
  after dodge/block (applications are not strikes), before armor/resist
  per type; sustain interactions unchanged.
- Burst windows include DoT variance via shot noise of the applications'
  window overlap (`W·Σ mit²/3λ`), sharing one z-quantile with the strike
  process; burst_sim scales both streams by one rho so simulation equals
  the reported figure.
- Output/reporting: ScenarioOutcome gains dot_pressure_per_sec (CLI
  dot/s column, included in inc_dps/TTW/burst99); the CLI defense line
  drops its CC segment entirely and the table drops cc_frac.
- EVALUATOR_SEMANTIC_VERSION NOT bumped here (orchestrator bumps at
  merge). Locked fixtures pin DPS-side metrics only — see
  fixtures/repin-diff.md for the disposition.
## 2026-08-25 — M23 scoreproc: closed-form proc credit inside search scoring

The search score path (`score_target_inner`) now adds a closed-form
trigger-stream DPS term so discovery rankings see proc-heavy engines
(devotion stars, auto-cast item grants): the shared renewal trigger rate on
the static scheduler's λ provenance, applied to the pooled payload scaled by
the compute_hit % read, one crit roll, physical armor once, weapon-damage
share riding the main hit's post-mitigation average, and compute_dot-rule
DoT saturation. Per-build immutable plan memoized per thread (items/vocab
pointers + build hash); empty-plan builds pay one emptiness check.

Fold-path results are untouched and bit-identical: final/front numbers,
locked fixture pins, and archetype rows did not move. Search rankings can
shift by design for builds with modeled damage procs; `improve
--no-proc-credit` restores pre-change scores bit-for-bit (default ON).
Throughput unchanged within noise on the standard Sorcerer skills workload
(median wall 3.44 s -> 3.22 s across three runs each way). Synthetic
credit-vs-fold correlation r = 1.0000 over 20 builds; live-data probe on
the owner Sorcerer shows +3476.81 score-path DPS (+1.9%). No
EVALUATOR_SEMANTIC_VERSION bump. Deliverable:
`evidence/m23/scoreproc-credit.md`.
## 2026-08-25 — m23/mech-secondary: secondary/pet-fired attacks (family #12)

Per-activation `SkillSecondary_*` attack riders (Explosive Strike,
Nightfall, Torrent, Volcanic Stride, Fault Line) now attach to their main
skill like tree modifiers and evaluate inside the parent's per-activation
hit; tree-allocated and item-granted pet-modifier bonuses resolve through
their `petSkillName` link and scale the pet pool (fixing item "+X% pet
damage" which previously evaluated to zero). DPS changes by design for
builds allocating any of those five riders or carrying pet-bonus gear;
no locked fixture allocates any, so every pin stayed identical (fast
909/909; gd-cli live-data 40/40 including the archetype lock). Drop/
orbiting/tether/fork/on-kill/buff secondaries stay unevaluated with
documented reasons — their engine cadence is not a per-activation rider.
Coverage: 5 of 21 secondary templates supported (384/486 records), pinned
by the new audit census test. EVALUATOR_SEMANTIC_VERSION bump pending for
the wave merge. Deliverable: `evidence/m23/mech-secondary.md`.
## 2026-08-25 — m23/poolbonus: family #5, the chance-gated skill-side Modifier stream

KB 04 (SkillAttributeStore wave) verdicts implemented. Percent modifiers
authored WITH a non-zero `{field}ModifierChance` are a separate engine
stage: they route into a new per-type `SkillInputs::bonus` bucket and
stage the skill's Value stream —
`mult[t] = 1 + (pct_char[t] + global_pct + |terms[t]| x (1 + bonus[t]/100)) / 100`,
tooltip identity staging the cross-type sum once. They also LEFT the
character pools (`fold_devotions`, `fold_skills_scoped`, buff payloads,
`fold_granted_stats` skip stream entries) — the engine's char accumulator
carries only always-on stats. Bare modifiers keep flowing exactly as
before; zero-chance pairs never gate; per-level arrays clamp per array.

Sources: player-wide = devotion stars (minus `_skill.dbr` payloads),
permanent sheet toggles/passives + their buffs (active-exclusive rule
mirrored), granted toggles/passives; chain-local = main-skill tree
modifiers; payload-local = proc payloads via `proc_inputs`. Confidence:
per-source Modeled components replace the blanket "damage pool skill-side
bonus term" Approximate; the Tempest sheet-exclusion component stays
Approximate pending capture.

Acceptance fixture (imported rolls): SHEET-MODE dps 153,043 -> **190,459**
(game anchor 160,642). The former -4.7% agreement was two documented
defects cancelling (+251 lightning Tempest over-fold vs missing stage);
per-type sheet pools now reconcile to +/-1 and the residual +18.6% is
the unmasked flat-composition audit plus the -15% |base| gap — recorded,
not fitted, in evidence/m23/poolbonus.md. Pins: import_save SHEET-MODE
190,459; anchor band back at 0.8..=1.2 (WIP's 1.35 widening reverted);
repin-diff entry added; backlog row 5 RESOLVED. Six synthetic tests pin
the routing split/clamps/edges. Fast gate 908/909 (the one failure is a
pre-existing environment drift reproducing at base HEAD); fmt clean;
clippy baseline-equal; EVALUATOR_SEMANTIC_VERSION untouched — the merge
must apply this wave's one bump.

## 2026-08-25 — M23 W6.5 P1/P2: gear bonus snapshots; stat lookups measured cold

P2 landed: `Evaluator::gear_skill_bonus` now resolves every +skill-level
source through a per-incumbent immutable snapshot
(`gd-evaluator::gearbonus`) instead of re-walking item, affix, augment,
component, relic, and set-tier sources on each query — previously about
70% of on-CPU time with 92.7M mastery-table walks per skills-only run.
Snapshots rebuild only when a candidate's gear source paths differ;
within a phase every candidate reuses one resolution. Walk order and
saturation behavior are preserved exactly.

Skills-only improve on the owner Sorcerer at a 60 s budget: wall
7.38 s -> 2.83 s (2.6x) with evaluations identical (17,679), output rows
byte-identical, and cache hits identical. Fast gate 903 passed and 69
skipped; clippy unchanged from baseline; fmt clean.

P1 stopped by measurement, not forced: instrumented counters put
stat/vocab-keyed lookups at 41k calls per run (~2.3 per evaluation,
under 0.1% of on-CPU), far below the 3% threshold. The profile's
"hashing" share was skill-path map lookups inside the bonus walk, which
the snapshot removes. StatVocab's public surface is unchanged.
Deliverable: `evidence/m23/p1p2-hashing-snapshots.md`.

## 2026-08-25 — m23/mech-filler: default-attack filler stream (family #4)

Rotation-mode evaluations now weave default-attack swings through the
idle windows of the main action stream (backlog family #4; depends on
the family-#1/#7 event machinery). Rotation DPS changes by design for
builds that carry granted/allocated weapon-pool attacks AND have idle
windows ≥ one full weapon swing. Static mode is unchanged: it has no
timeline, so its weapon-pool grants keep an unsupported status whose
reason now names the path split precisely.

- Scheduler: on `ScanResult::Idle` and `ScanResult::Deferred` the
  simulator fills `[t, next_event)` with `ActionKind::FillerAttack`
  swings at `Evaluator::default_attack_interval` (main-hand APS × sheet
  attack speed). A swing is scheduled only when it fully fits before
  the next event or movement pause, so no skill press is delayed;
  swings cost zero energy and consume no rng draws (same seed, same
  cast schedule bytes).
- Damage: each swing rolls `Evaluator::default_attack_mix` — allocated
  tree WPS at renormalized chances, granted WPS (crossfire/salvo/
  duelist class), basic attack filling the remainder — through the
  shared post-resist/armor/crit pipeline, with per-row ADCTH. Ledger
  term `"default-attack filler"`; summary in `RotationReport.filler`.
- Triggers: OnAttack/OnCrit binding gains the filler stream as a
  candidate; filler-bound procs report Approximate with the cadence
  assumption, never Modeled.
- grant_reports: the blanket "no default-attack filler stream"
  unsupported reason is replaced per grant: modeled-with-cadence-
  assumption (+ proc_dps share) when the filler covers it, precise
  reasons otherwise (--no-filler run vs static no-timeline path).
- Confidence: per-grant Approximate components plus one explicit
  `"default-attack filler"` component citing the idle-window cadence
  assumption.
- Toggle: `--no-filler` (build/explain/search) or spec
  `rotation.no_filler` restores pre-filler schedules byte-for-byte
  (pinned by test on a seeded reset-roll build).

Gates: fmt clean; clippy five-crate gate at baseline warnings; fast
profile 896/896 green. One C3 parity digest re-pinned
(`improve_without_only_matches_c1_front_save_and_archive_output`,
0x3ae5201d5c66864f -> 0x079a2a969ff07d2e): archive points and entry
hashes unchanged, only grant-reason prose moved. EVALUATOR_SEMANTIC_
VERSION bump left to the orchestrator. Evidence:
evidence/m23/mech-filler.md; pin review in fixtures/repin-diff.md.
## 2026-08-25 — M23 mech-fold: uptime-weighted proc buff/debuff payloads

Family #2 of the mechanics backlog (evidence/m23/mechanics-backlog.md).
Proc-carried stat payloads no longer contribute zero: every modeled
trigger stream folds its payload into the combat base weighted by the
§8.1 uptime of its authored window. Player buffs (+% damage, OA,
speed, regen) join the pools; enemy `-X% defensive{Type}` debuffs route
through dedicated per-type slots consumed by `compute_rr`'s existing
stack-family rule. Dedupe against the rotation's per-trigger payload
application is by construction: attack-bearing payloads exclude exactly
the damage-pool fields from the fold. Static mode weights at documented
default uptimes; rotation mode at ledger uptimes; both report provenance
rows and confidence components (Modeled for ledger-driven folds,
Approximate for assumption-driven ones). fold_devotions keeps skipping
`_skill.dbr` in the unconditional pass — now delegated to the weighted
fold, with unmodeled triggers excluded everywhere and reasons surfaced.
Ledger parity verified (residual 0 on a proc-heavy carrier); locked
fixtures carry no stat-window procs so no pin moved. Full detail:
evidence/m23/mech-fold.md.

## 2026-08-25 — m23/mech-fix: engine-RE corrections to mech-defense

The definitive 2026-08-25 reverse-engineering wave (knowledge/04,
knowledge/12) contradicted parts of the merged family-9/10 model. This
partially REVERTS the earlier mech-defense behavior; survival outputs
change vs current integration for builds carrying the affected fields.
DPS outputs, the feasible set, ranking, and all locked fixture pins are
unchanged (fast profile re-verified green; see fixtures/repin-diff.md).

- Energy absorption (Q4, CONFIRMED): generates energy only —
  `TakeAttack` feeds `AddManaSlow`; `ApplyDamage -> SubtractLife` never
  reads it. REMOVED the multiplicative incoming-hit reduction. The sheet
  fold, Supported classification, and breaker-payload parity survive;
  survival output now carries a REPORT-ONLY per-scenario income term
  (landed × raw mean hit × pct). Builds with absorption take more
  damage and rank lower on survival than before — intended.
- Absorption clamp (Q5, SUPPORTED): no 100% ceiling exists in the
  engine (Mirror of Ereoctes authors 200). The only implicit clamp died
  with the removed mitigation factor; >100 sources now flow verbatim
  everywhere (pinned by test).
- Boss CC kinds (Q3, SUPPORTED): data census shows exactly ONE enemy
  Knockdown instance game-wide; bosses stun via named skills. The
  large-burst preset moved Knockdown -> Stun (census basis documented
  inline); celestial stays Generic, others stay Stun. defensiveStun now
  mitigates the large-burst stream; knockdown resists apply nowhere in
  the preset library.
- CC join (Q1): within-bucket additive stacking is CONFIRMED; the
  generic-vs-per-type cross-bucket join remains UNKNOWN (OQ-CC-1). The
  sum-with-cap model stands but is now VISIBLY flagged: a new
  "crowd-control resist join" confidence component (Supporting /
  Approximate, reason cites OQ-CC-1) attaches whenever a build carries
  any CC resist.
- CC caps (Q2, TENTATIVE): cap classes exist but binding semantics are
  unknown and no default cap value is verified. The old unconditional
  min(pool, cap) silently zeroed every CC resist when no cap was
  authored (cap defaulted to 0). Now min(pool, cap) binds ONLY where
  the build authors `defensiveCrowdControlMaxResist` > 0; otherwise the
  pool runs uncapped (OQ-CC-2/OQ-CC-3 documented).
- Bookkeeping: EVALUATOR_SEMANTIC_VERSION NOT bumped here (orchestrator
  bumps at merge); one wave bump still pending. No pin re-pin needed;
  two addon-search flakes under machine load are pre-existing at base
  (fixtures/repin-diff.md documents the evidence).

Survival magnitudes stay flagged approximate overall (stance unchanged);
builds carrying CC resists or absorption now additionally carry the
explicit join/assumption components above.
## 2026-08-25 — M23 mech-triggers: non-attack auto-cast trigger streams

Family #1 of the mechanics backlog (evidence/m23/mechanics-backlog.md).
Static and rotation evaluation now schedule the modeled auto-cast
trigger streams instead of zeroing them:

- Rotation mode additionally schedules the defensive families
  (when-hit, melee/projectile-hit taken, crit-hit taken, block,
  on-kill) as expected-frequency side streams; CastBuff binds to the
  scheduled buff casts like the attack families.
- Static mode schedules every modeled family (attack triggers on the
  main skill's isolated rate; defensive families on the documented
  encounter assumptions). Threshold triggers (LowHealth, LowMana) and
  OnEquip stay unmodeled with precise per-family reasons.
- GrantReport carries a tri-state status (evaluated / approximate with
  the rate-assumption text / unsupported with the precise reason);
  confidence wiring emits Approximate components for assumption-driven
  streams. No silent upgrades or downgrades.
- The damage ledger schedules identical terms (one attributed line per
  stream), so the M4 exactness gate holds.

Output changes by design. Owner acceptance fixture (sorcerer_ZP4m7YGZ /
v11 import): static DPS 245678 -> 262830 (+7.0%); rotation DPS 404268 ->
413312 (+2.2%). The stormfield row now reads "approximate:
trigger-stream DPS 5332.0 (rate assumption: when hit at 1.614/s ...)"
and Stormcage Chain Lightning "approximate: trigger-stream DPS 3712.2"
(both printed blanket unsupported reasons before). Archetype fixture
rows: re-evaluated, no value moves (the synthetic fixtures allocate no
modeled procs); EVALUATOR_SEMANTIC_VERSION bump left to the orchestrator
per merge discipline.

## 2026-08-25 — M23 mech-defense: per-type CC resists + energy absorption

Families #9 and #10 of the mechanics backlog (evidence/m23/
mechanics-backlog.md) are consumed on the survival path. This changes
survival outputs by design for builds that carry the fields; DPS outputs,
the feasible set, ranking of pinned fixtures, and archive membership are
unchanged (all locked fixture rows and bench optima re-verified green).

- Family 9: `defensiveStun/Freeze/Knockdown/Trap/Petrify/Sleep` fold
  beside generic `defensiveCrowdControl` (charsheet, survival defense,
  circuit-breaker payloads). Each scenario preset names its CC kind;
  effective resist = generic + matching per-type under the shared cap.
  Stacking rule is a documented assumption (no capture evidence).
- Family 10: `characterEnergyAbsorptionPercent` is a multiplicative
  incoming-hit reduction beside `damageAbsorptionPercent`, with full
  breaker-payload parity. Energy restoration is unmodeled (no survival
  energy pool). The sole P0-D explicit-debt entry is consumed:
  KNOWN_UNSUPPORTED is empty.
- Audit deltas on installed data (steam-build-24619876): unsupported debt
  1 field / 102 records → 0; unclassified pairs drop by 9,863
  (2,164 defensiveStun, 1,974 Freeze, 1,720 Knockdown, 1,453 Trap,
  1,420 Petrify, 1,132 Sleep).
- Wave bookkeeping: EVALUATOR_SEMANTIC_VERSION needs one coordinated bump
  for this wave (not applied by the family agent). No pinned fixture moved,
  so no re-pin accompanies it; see fixtures/repin-diff.md.

Survival magnitudes stay flagged approximate overall (stance unchanged).

## 2026-08-25 — M23: rejection reasons persist into evidence checkpoints

Rejection reasons used to print once and vanish: `improve` printed
`run.rejections.describe()` at the end, optimize printed its single
rejection string, and nothing landed in any checkpoint. Evidence files
could not answer "why did this build get nothing" — critical for the
discovery sweep where 493 of 513 stage-1 cells were silently empty.

Rejection summaries are now persisted, small and capped:

- `improve`: `RejectionCounts.summary()` emits one entry per nonzero
  reason (`{reason, count, representative detail}`, most frequent first,
  capped at 32). A persisted-only `projection` counter captures candidates
  dropped by archive-point projection failures; `describe()` output is
  byte-for-byte unchanged.
- Campaign cell checkpoints carry a `"rejections"` key (empty array when
  nothing was rejected; serde default keeps old checkpoints resumable).
- Funnel cells gain an optional `rejections` field. Empty cells always
  record their dominant reason from new production counters on the search
  engine: restart finals attributed per failed gate (constraint-infeasible /
  validator-invalid / policy-invalid), with fallbacks for feasible-but-
  archiveless runs and budgets expiring before any restart finished.
- funnel.md (both `dev funnel` and `gdmm discover`) adds per-stage lines:
  "N cells produced nothing feasible; top reasons:" followed by one line
  per top reason with distinct-cell counts.

Search behavior is unchanged: the gd-search addition is bookkeeping read
after `engine.run`, incremented once per completed restart after the same
eligibility decision as before. No fixture repin; evaluator semantic
identity untouched.

## 2026-08-24 — M23 Wave 7 F3: `gdmm discover`

New player-facing command composing existing pieces: skeleton generation
(F1) + filters + the staged funnel (F2). `funnel::run` split into the
file-loading entry (`dev funnel`, behavior unchanged) and a shared
`funnel_over(config, model, skeletons)` code path that `discover` calls
with its filtered in-memory list — no second funnel implementation.
Filters are only what parsed data supports today: `--style
attacker|caster|channel|pet`, `--no-pets`, `--class-pair <id,id>`.
Damage-type and button-limit flags are deliberately absent until
discovery results carry those metrics. The command prints how many of
the generated skeletons matched, writes the filtered candidate list to
`discovered-skeletons.json`, and records the filters in the funnel.md
preamble.

No evaluator output, feasible-set, or ranking change beyond F4's gate;
discovery is a restricted configuration of the same search machinery.
Live smoke on the installed game build: `--style channel --no-pets`
matched 18 of 513 generated skeletons, all channel-style, tiny budgets,
full three-stage flow into funnel.md.

## 2026-08-24 — M23 Wave 7 F4: confidence gate in funnel ranking

Discovery-funnel ranking (stage-1 survivor promotion, stage-3 finalist
promotion, and the final table) now orders by the rank key
`(demoted_flag, dps)` where `demoted` marks cells whose absolute
confidence label is `unsupported`. Previously the funnel ranked purely by
DPS, so a build resting on an unsupported mechanic could present itself
as the best discovery without any signal that its headline claim rests on
unmodeled behavior — exactly the case F4 exists for, because discovery
has no owner-supplied baseline to expose the gap.

`approximate` labels are visible but not demoted, per the tasks wording.
`--allow-approximate` (on `dev funnel`, and on `gdmm discover`) lifts the
gate: unsupported cells rank by DPS again; labels stay in the summary
either way, and the stage-3 table gained a confidence column so flags
survive past stage 1. Cells with no feasible build carry an empty label
and keep natural last place at 0 DPS.

Evaluator output and feasible set unchanged; only presentation order of
funnel results and survivor/finalist selection can differ when an
unsupported cell would otherwise outrank trusted ones. Unit tests pin
the ordering (`funnel::tests`); no fixture repin needed — locked
archetype rows never pass through the funnel.

## 2026-08-24 — M23 Wave 7: discovery shipped (F1-F4) and acceptance run

F1-F4 are merged: the data-driven skeleton generator (513 skeletons over
45 mastery pairs), the staged funnel with evaluation-count budgets
(50k/250k/1M defaults, warm-started survivors, resumable checkpoints),
`gdmm discover` with playstyle/pair filters, and the confidence gate
(`unsupported` ranks below validated; `--allow-approximate` overrides).
`SearchConfig.budget_evals` stops every run mode at a fixed evaluation
count; ALNS init blocks are the atomic granularity unit.

The acceptance run swept all 513 skeletons at 30k evaluations (15.4M
total), promoted 24 survivors at 60k, and finished 12 finalists at
120k. 20 skeletons produced feasible builds; the finals table is led by
Onslaught engines (128k DPS) with every row honestly labelled
`unsupported`. The strongest raw engine in the sweep — Grenado at
199148 DPS on the owner's own mastery pair — is demoted by the F4 gate,
which quantifies what modelling item-proc mechanics would unlock. As a
cross-check, discovery reached real-build territory (199k vs the owner's
hand-built 187k practical on the same engine family) from zero human
seeding.

Gear-restricted improve modes remain empty after the N-fix speedups;
they need targeted swap design against the owner's stash rather than
generic ALNS neighborhoods. Recorded as follow-up alongside the P1/P2
hashing and snapshot work.

## 2026-08-24 — M23 W6.5: profile fixes N1-N3 merged

The end-to-end profile named three costs; fixes are merged and verified
on this machine:

- N1: imported slot rolls reconstruct once per build instead of rescanning
  the item database per candidate evaluation. Skills-only improve on the
  owner Sorcerer: wall 67.8 s -> 7.2 s, output rows bit-identical.
- N2: optimize addon grid scan chunked so descent rounds fill the worker
  pool. Convergence wall 9.7 s -> about 3 s at equal evaluations;
  budget-bound runs gain about 22% evaluations.
- N3: release field-audit warnings opt-in via `GDMM_AUDIT_FIELDS`.
  Default improve startup prints none.

Search coverage changes: none. Termination timing shifts inside the same
budgets; locked archetype rows stay bit-identical; fast gate 826 passed
and 64 skipped. Follow-up recorded from the same work: gear-restricted
modes stay empty even with cheap evaluations — single-swap neighborhoods
do not beat well-geared baselines in one minute. Gear advice needs
targeted swap design against the owner's stash; tracked separately from
discovery.

## 2026-08-23 — M23 W6.5: unrestricted search profile

W6.5 profiles the six unrestricted cells that stayed empty at 60 seconds.
At 300 seconds, three of them found improvements (+60.2%, +170.8%,
+150.6%); warder, wps-dar, and channeler-aar stayed empty. Throughput ran
at 1,500 to 2,400 evaluations per second. A 25-second `sample` capture
puts about 48% of on-CPU work in hash computation and key equality
(SipHash plus two `hash_one` sites and `memcmp`), another 28% in
`mastery_bonus`, `gear_skill_bonus`, and `set_piece_counts` re-walks, and
about 3% in formatting on hot paths. The M12 cache hit rate during these
runs was 3.7% to 4.0%.

No evaluator output, feasible set, ranking, archive membership, or search
coverage changed. The campaign harness records evaluation count, cache
hit rate, and first-feasible time per cell, and `dev campaign --ulzuin`
now accepts an explicit `false`. Deliverable:
`evidence/m23/unrestricted-profile.md`, with P1 (hot-path hashing), P2
(bonus-table snapshots), and P3 (late first-feasible on warm starts) as
the follow-up order before Wave 7 stage budgets are set.

## 2026-08-23 — M23 Wave 6: acceptance campaign and result timing

W6-A adds result timing. When improve enables it, the search engine stamps
each restart-final candidate's wall-clock offset at top admission. The
improvement front file gains an optional `timing` block
(`first_improvement_secs`, `best_found_secs`) in `gdmm-front-v1` files with
kind `improvement`, and improve prints one plain timing line. Search output
files carry no timing block. Evaluator output, feasible sets, ranking, and
cache identity are unchanged; `EVALUATOR_SEMANTIC_VERSION` stays v2 and
`BENCH_FINGERPRINT` is unchanged.

W6-B adds `gdmm dev campaign`: the restricted-optimization acceptance
harness from tasks/m23.md section 10. It runs real imported builds through
improve in seven restriction modes (subsystem presets, gear budgets of one
and two via spec policy plus `--only gear`, unrestricted), checkpoints every
cell to JSON, and writes a markdown summary. Cells record baseline, best
candidate, front size, both timing stamps, the change vector, and
confidence. The input set is the four real imports in the repository; the
`data/instances` skeletons carry no invested points and are unusable for
improve. Five task archetypes still need owner saves or Grim Tools links:
WPS/DAR, channeler, pet, retaliation/RATA, shapeshift.

The campaign ran 70 cells over ten real builds at 60 seconds each
(`evidence/m23/wave6-acceptance.md`). Verdict: pass with notes. After the
F2/F3/F4 fixes, worst-case time-to-best dropped from 308 s to 68.1 s,
no cell shows a negative gain, and 12 cells found nondominated
improvements. Gains track build slack: tight imports yield nothing,
loose Grim Tools imports yield +1% to +35% from two-domain respecs and
up to +83% from unrestricted rebuilds. Single-domain modes and both gear
modes stayed empty everywhere within one minute; unrestricted came back
empty on six of ten builds because 60 seconds buys too little full-rebuild
search once DPS-collapsing tradeoffs are gated. The Ulzuin pinned
comparison stays empty (the owner build has no allocation slack), so
breakpoint awareness remains proven by the P0-A live tests.

Final verification on `m23/integration`: fast gate 824 passed and 63
skipped; full gate 882 passed and 4 skipped; workspace doc tests 0 passed
and 0 failed; clippy reports the known baseline warnings only.

## 2026-08-23 — M23 CLI terminology redesign

The command-line surface was redesigned as a breaking change with no backward
aliases. Maintenance, benchmark, corpus, and capture commands now live under
`gdmm dev`; the player surface keeps `import-save`, `build`, `improve`,
`optimize`, `search`, `explain`, `why`, `respec` (formerly `path`), `tooltip`,
`rerank`, `resolve`, `map-tags`, `front` (formerly `archive`), `guide`, and
`completions`. `search`/`improve` write fronts with `--front`, select
projections with comma-separated `--axes`, and expose front capacity,
checkpointing, and journaling through `--front-*` flags. The deprecated
`--actives` flag is removed. Roll modes parse exactly `nominal`, `min`,
`max`, `conservative-N`, and `imported`. Change-cost names accept exactly
`gear`, `component`, `augment`, `skill`, `devotion`, `button`, `mastery`,
`attribute`, and `constellation`.

Product JSON changed with format-id bumps. Front files are now
`"format": "gdmm-front-v1"` with a required `kind` of `improvement` or
`search`; the render dispatch rejects unknown kinds by name. Saved improve
metadata uses `improve.subsystems` (formerly `improve.only`) and carries the
execution profile only inside the improve block; specs written by earlier
versions do not reload. `change_cost` spec keys use the canonical names.
`data/instances/*`, study/capture/registry schemas, and metric slugs are
unchanged, so benchmark instances and the Wave 6 campaign inputs stay valid.

No evaluator output, feasible set, ranking, archive membership, or search
coverage changed: this is a spelling and serialization redesign.
`EVALUATOR_SEMANTIC_VERSION` remains v2 and `BENCH_FINGERPRINT` is unchanged.
The improve save/archive parity digest was re-pinned from
`0xb36f8a08c0a465b0` to `0x3ae5201d5c66864f` because the saved files now
carry the new ids and keys; structural and metric assertions in that test are
unchanged. Milestone tags, module paths, letter-code verdicts, and
owner-specific references were removed from all user-visible strings.

Final verification passed on the branch: fast gate 821 passed and 63
skipped; full gate 880 passed (11 slow) and 4 skipped; workspace doc tests
0 passed and 0 failed; `cargo fmt --check` clean. Workspace clippy reports
the known baseline warnings only; the too-many-arguments warning moved from
72 to 71 parameters where the removed flag deleted one parameter. README,
TESTING.md, docs/user-guide.md, docs/current-search-architecture.md, and
docs/capture-protocol.md were updated to the new spellings;
scripts/gt-builds-convert.py keeps working (`build`, `map-tags` unchanged).

## Current identity decisions

- `EVALUATOR_SEMANTIC_VERSION` is **v4** (2026-08-25). History: A1 bumped
  v1 -> v2; the mechanics waves bumped v2 -> v3 (pet model corrections,
  thorned-horror repin) and v3 -> v4 (filler-stream semantics, C3 prose
  digest re-pin). See `fixtures/repin-diff.md`.
- The evaluation cache identity includes the build, target, roll mode,
  imported slot rolls, game-data fingerprint, and evaluator semantic
  fingerprint. See the P0-C entry below.
- `BENCH_FINGERPRINT` remains
  `gdmm-m21-block-recovery-source-leech-v1`. The known-optimum table at
  `fixtures/bench/optima.json` is unchanged by M23.
- The current live-data registry records Steam build `24619876` and its data
  fingerprint. A fixture re-pin is deliberate and reviewable through
  `fixtures/repin-diff.md`.

## 2026-08-19 — M23 Wave 4: execution profiles and target×execution evaluation

Wave 4 keeps one rotation scheduler and adds the typed `ExecutionProfile`
value. The eight named presets cover isolated, perfect, practical, relaxed,
burst, and sustained windows. Utilization gates skill opportunities before
actor contention, so it changes casts, charges, procs, damage-over-time,
filler, and energy. It never multiplies final DPS.

The scheduler preserves the old default path. Focused tests prove exact
schedule parity at utilization 1, 75% and 50% opportunity rates, ready delay,
movement and APM limits, fresh toggles, charges, isolated scheduling, and
matrix floor behavior. Target×execution cases use target-major,
execution-minor order and product weights. The primary pair is explicit.
Floors check every non-primary cell. The eight `ArchivePoint` dimensions
remain unchanged.

`gdmm build`, `gdmm explain`, `gdmm improve`, and `gdmm search` accept
`--execution-profile`. Search also accepts a selected execution list and
aggregation. Rotation output includes text and JSON matrix rows. Improve
loads a saved profile from the top-level `execution_profile` field.
C3 evaluates a practical baseline and candidate after search, while retaining
the actual search profile for structural and confidence reporting.
Static DPS remains static DPS.

Final verification passed. Rotation tests passed 26. The post-merge release
fast gate passed 795 tests with 63 skipped, including the final channel-release
regression. The post-merge full gate passed 854 tests, with 18 slow and 4
skipped, in 263.857 seconds.
Matrix, CLI, and search focused tests passed, including the
execution-aware archive gate, the eight-profile matrix report, relaxed
post-search practical DPS, and default improve parity. The narrowed feeder
test passed standalone in 0.19 seconds. The ordinary-search test passed.
Two independent reviews returned MERGE. The parallel affected run is kept as
a secondary timing diagnostic only; release and focused gates are the final
results.

Detailed evidence: `evidence/m23/wave4-execution-profiles.md`.

## 2026-08-19 — M23 C1: baseline-relative improve workflow

The new `gdmm improve <spec>` command evaluates the imported baseline once,
starts ALNS from that baseline, and applies an optional top-level `UserPolicy`.
`ImprovementFront` keeps the baseline outside the archive and filters exact
duplicates, same-cell candidates, and candidates dominated by the baseline.
The default output shows three improvements.

The save path preserves source, target, policy, and valid roll metadata. It
removes imported seeds only when a slot base, prefix, or suffix changes. Such
slots use nominal values and print a mixed-roll warning.

## 2026-08-19 — M23 C3: actionable baseline deltas

Each accepted improve result now carries one `ActionableDelta`. The report
shows `Current -> Candidate`, all structural subsystem changes, and the eight
existing archive metrics. It keeps minimized metric signs raw and labels the
direction, so a positive button or farm delta is visible as a cost increase.

The report uses the existing B3 change-count vector. It does not invent a
weighted total. Practical DPS is measured in a separate post-search practical
evaluation. Static DPS is not renamed as practical DPS.

The report includes candidate and baseline confidence levels. It lists every
approximate or unsupported mechanism from either evaluated state. Unsupported
terms remain visible as blockers. Detailed DPS reasoning links to
`gdmm explain`; compact survival, energy, and farm values are comparisons, not
causal explanations.

The same delta object is present in improve text output, improvement-front
JSON, and saved selected-build metadata. The build, hash, point, and delta are
rebuilt together after imported-roll normalization.

Detailed evidence: `evidence/m23/c3-actionable-deltas.md`.

## 2026-08-19 — M23 C2: subsystem presets

`gdmm improve <spec> --only <list>` now composes a typed BuildPolicy preset.
The parser accepts skills, devotions, attributes, components, augments, and
gear. It rejects empty, duplicate, and unknown names.

The preset freezes every unselected domain. It always freezes masteries and
rotation. The C2 gear freeze pins base items and affixes without pinning the
selected component or augment layer. Existing `Frozen` semantics still pin
the base, component, augment, and relic bonus, but not prefix or suffix.
Relic completion bonuses freeze when gear is unselected.

The internal dispatcher calls only the selected narrow phase for skills,
devotions, or attributes. Components and augments use the addon scan. Gear
and mixed selections use ALNS. Phase counters come from search execution.
Only attribute enumeration keeps its exactness claim.

Addon-scan results enter the C1 improvement front. The path preserves
unchanged imported roll seeds. Save and archive output preserve source,
target, policy, rolls, and the selected preset. Saved selected specs also have
the diagnostic object `improve.only`.

Detailed evidence: `evidence/m23/c2-subsystem-presets.md`.

## 2026-08-18 — M23 B2: BuildPolicy enforcement

B2 now enforces `CompiledBuildPolicy` across optimizer initialization,
mutation, repair, acceptance, reseeding, archive insertion, and result
reporting. Policy violations use a separate `PolicyReport`. This keeps frozen
choices out of game-constraint deficit reports.

Legacy `--lock-item` input and library lock input use one effective policy
source. Player-item eligibility remains the shared gear rule. Unrestricted
search matches the exact pre-B2 R1 reference: score `430.86255`, feasible
result, and archive build hash `6392583962100540797`.

The evaluator semantic version, benchmark fingerprint, and unrestricted
benchmark table are unchanged. Policy-restricted searches now reject builds
outside the requested feasible set. B3 is complete in the entry below.

Detailed evidence: `evidence/m23/b2-policy-enforcement.md`.

## 2026-08-18 — M23 B3: baseline-relative change budgets

B3 is complete at implementation commit `5fc54f2` and merged at `23bb60b`.
The compiled policy stores an immutable structural baseline. It measures gear,
components, augments, skills, attributes, devotion stars, constellations, and
added buttons against that baseline. It does not use an ALNS incumbent or an
operation count.

The central policy gate protects initialization, repairs, ALNS acceptance,
archives, reseeding, and final results. Evaluator-granted buttons count in the
button budget. Unrestricted searches keep the pre-Wave-2 path.

The B3 branch gate is complete. Fast tests passed 733 with 63 skipped. The
full branch run passed 792, with 14 slow and 4 skipped. Workspace doc tests
passed 0 and failed 0. Clippy reported the same eight known warning
locations. The strict audit remains red by contract. It reports 30,062
unclassified record-field pairs across 335 fields, plus one explicitly
unsupported debt field on 102 records. The audit did not hide or mass relabel
this debt.

No evaluator semantic or benchmark fingerprint changed. Wave 4 execution
profiles and DPS modes are recorded in the current entry above.

Detailed evidence: `evidence/m23/b3-change-budgets.md`.

## 2026-08-15 — M23 P0-D: dev-audit disposition

P0-D changed no evaluator, feasible-set, ranking, archive, or benchmark
semantics. `armorClassification` is deliberately ignored.
`characterEnergyAbsorptionPercent` has an explicit `Unsupported` disposition:
it is reported as known audit debt, but it does not fail the development audit.
The remaining `Unclassified` fields are what keep the strict audit red.

Detailed evidence: `evidence/m23/p0d-dev-audit.md`.

## 2026-08-15 — M23 P0-E: player-item eligibility

The search now excludes 199 actor-equipment records from slot pools while
keeping 16 legitimate NPC-namespace drops. The predicate uses player item
namespaces and loot-bearing references. Imports still resolve excluded paths
so validation can report them.

This changes the live-data search feasible set. It does not change evaluation
output. `BENCH_FINGERPRINT` and `EVALUATOR_SEMANTIC_VERSION` stay unchanged.
No fixture re-pin was required.

Detailed evidence: `evidence/m23/p0e-item-eligibility.md`.

## 2026-08-18 — M23 P0-E2: legality before result insertion

P0-E2 is complete at `34306e7`. Coordinate and ALNS archive insertion now
validates each candidate before insertion. Optimize mode rejects imported
non-player gear and reports the validation codes. Warning-only imported
records remain diagnosable.

The fast gate passed 705 tests and skipped 63. Clippy reported the same eight
known locations as the prior gate. Focused parity tests passed for coordinate
archive gating, ALNS warm-start and candidate gating, optimize rejection, and
warning-only imports. No B2 work is included. The benchmark and evaluator
semantic fingerprints are unchanged.

## 2026-08-15 — M23 B1: BuildPolicy representation

B1 adds the typed `UserPolicy` to `CompiledBuildPolicy` compilation layer.
The default policy is `None`, and B2 enforcement is not included. Search
feasibility, ranking, and evaluation output are unchanged.

`BENCH_FINGERPRINT` and `EVALUATOR_SEMANTIC_VERSION` stay unchanged.
`fixtures/bench/optima.json` is byte-identical.

Detailed evidence: `evidence/m23/b1-build-policy.md`.

## 2026-08-15 — M23 A2: sheet diagnostics and imported rolls

Rotation mode now prints the isolated sheet line. The sheet display also shows
crit damage and life leech. The acceptance fixture carries the owner's real
roll seeds for imported-mode checks.

These changes do not enter ranking, cache identity, or canonical hashes.
`EVALUATOR_SEMANTIC_VERSION` and `BENCH_FINGERPRINT` stay unchanged. The
remaining 153,043 versus 160,642 sheet residual is attributed, not fitted.

Detailed evidence: `evidence/m23/a2-dps-fidelity.md`.

## 2026-08-14 — M23 A3: mechanics confidence metadata

A3 classifies evaluation components and exposes the report through
`gdmm explain`. It changes metadata only. Evaluation output, ranking, cache
identity, and fingerprints are unchanged.

Detailed evidence: `evidence/m23/a3-confidence-wiring.md`.

## 2026-08-14 — M23 A1: item-granted skills

Granted procs, WPS, toggles, passives, and pressables now use the shared
skill/proc machinery. Unsupported grants print their record, mechanic,
relevance, and reason. This changes evaluator output for identical inputs.

`EVALUATOR_SEMANTIC_VERSION` changed from v1 to v2. The retaliation fixture
row was re-pinned with an explicit review diff in `fixtures/repin-diff.md`.
The known-optimum benchmark fingerprint did not change.

Detailed evidence: `evidence/m23/a1-granted-skills.md`.

## 2026-08-14 — M23 P0-C: cache identity

Fold, score, and ledger cache keys now include roll mode, imported slot rolls,
game-data identity, and evaluator semantic identity. This prevents a result
from one roll identity from serving another. Evaluation numbers for a fixed
identity do not change.

No fixture re-pin or benchmark change was required.

## 2026-08-14 — M23 P0-A: charge semantics

Authored charge values now add to the default one charge. Dependency skills
and gear-granted dependencies contribute to the charge pool. Rotation and
allocator output changes at the authored breakpoints.

The imported Sorcerer fixture remains unchanged. No benchmark or fixture
re-pin was required. The current evaluator semantic version is v2.

Detailed evidence: `evidence/m23/ulzuin-charge-audit.md`.

## 2026-08-19 — M23 Wave 5: typed Pareto projections and change cost

Wave 5 adds a typed two-to-four-axis frontier projection over the existing
eight-value `ArchivePoint`. The legacy path stays unchanged when no schema is
selected. Improve uses the practical execution profile as its product
default. Baseline-relative weighted change cost uses an immutable imported
baseline and does not change B3 feasibility.

Detailed evidence: `evidence/m23/wave5-pareto.md`.

The final Wave 5 repair adds a fallible `SearchEngine::try_new` boundary for
frontier requests. Ordinary archive output preserves an empty selected schema
and renders its selected metric values. Diverse repair uses typed ALNS signals
for life, DA, armor, and change cost. The installed-data audit remains an
external blocker with 30,062 unclassified record-field pairs.

The final owner gates passed on merged commit
`aad40102b734318c5165f5369e1a379987b33b36`: fast 821 passed and 63 skipped;
full 880 passed and 4 skipped; affected 304 passed and 519 skipped. `cargo
fmt` and `git diff --check` were clean. Workspace Clippy reported only the
known baseline warnings, and the eight new needless-borrow test warnings were
removed. Independent code and test reviews both returned MERGE.

Release benchmarks recorded weighted selection at 42,000 ns median. Exact
hypervolume measured 0.081 ms in 2D, 0.609 ms in 3D, and 9.337 ms in 4D.
The strict audit debt remains 30,062 unclassified record-field pairs across
335 fields. It did not prevent the final nextest full gate.

## 2026-08-25 — M23 mechanics families 15 + 13: weapon speed tags, DoT refresh semantics

Family 15 (weapon tags VeryFast/VerySlow): `base_aps` keeps every constant.
The VerySlow factor 0.94 rests on one contradictory 2026-08-01 sheet reading
and nothing in the repo supports replacing it, so changing it would fit noise,
not evidence. The vague TODO is replaced by the precise validating observation
per tag (sheet Attack Speed % = 100 x (factor + record offset) with zero
attack-speed bonuses) plus live-data reachability facts: both extreme tags are
populated on hundreds of player weapons (VeryFast x222 / VerySlow x189 in the
root database), so "VeryFast is uncraftable" only blocks the measurement, not
the occurrence. Equipped VeryFast/VerySlow weapons now carry a `Modeled`
confidence component naming the missing observation; metadata only.

Family 13 (static-mode DoT stacking/refresh): study confirmed static mode, the
sheet ledger, the rotation scheduler, and proc stars all evaluate through one
engine (`build.rs::compute_dot`); its saturation factor `min(1, rate x
duration)` is the closed form of the ledger's refresh process. Mirroring the
ledger therefore forces no numeric change: no fixture pins moved and no
EVALUATOR_SEMANTIC_VERSION bump is required for this family. The formula is
now documented inline next to `compute_dot` (refresh derivation, cross-source
independence, single-window-per-source as the only concurrency cap, per-caller
rate provenance) and pinned by direct unit tests. One genuine divergence was
closed: the sheet ledger lacked compute_dot's -100% duration-modifier clamp
and could produce negative sustained damage on a beyond--100% modifier; it now
matches, guarded by a regression test verified to fail on the old code.

The Grenado anchor (game anchor 160,642, sheet-mode residual documented in
evidence/m23/a2-dps-fidelity.md) is unaffected by construction and stays green.
No fixture re-pin or benchmark change was required.

## 2026-08-25 — M23 mechanics family 3: pet attack speed, crit, uptime

`pet_dps` no longer assumes a static rate, no crit, and always-on uptime.

- Pet attack speed consumes `characterAttackSpeedModifier` and
  `characterTotalSpeedModifier` from the pet's own pool (innate growth plus
  equipped `petBonusName` records) under the shared engine cap.
- Pets now roll the shared OA-vs-DA crit table. Base OA grows by the pet bio
  equation `(charLevel*A)+B` (fail-closed); `% OA` and `% crit damage` come
  from the pet pool. A pet with no derivable OA keeps uncritted damage.
- Summon uptime is data-driven: summons without an authored
  `spawnObjectsTimeToLive` are permanent (uptime 1.0). Temporary summons run
  `min(1, lifespan / recast interval)`; the rotation ledger supplies the
  achieved resummon cadence when a rotation ran, otherwise the documented
  static default cadence `max(cooldown, cast time)` applies.
- The rotation report stops claiming "summon uptime is approximated" when
  every pet term is data-derived (permanent or ledger cadence).
- Confidence components now classify pet attack speed (RuleValidated), the
  pet crit roll (Modeled), and summon uptime (RuleValidated /
  Modeled / Approximate by provenance).
- `Skill_Attack*SpawnPet` records (Reap Spirit family) resolve their spawned
  pet chain like the other SpawnPet templates; their audit classification
  moves Partial to Supported. `Skill_TargetedSpawnPet` stays Partial because
  its `PetPlayerScaling` subfamily remains unevaluated.

This changes evaluator output for every build with allocated pets. The wave
needs one coordinated EVALUATOR_SEMANTIC_VERSION bump; until it lands, the
archetype regression fails on exactly one row:
pet [thorned-horror] pet_dps/dps 1317.4 -> 1450.5 (+10.1%, the Briarthorn's
derived crit roll x1.10103 from OA 152 vs DA 0 with +33% innate crit damage).

Detailed evidence: `evidence/m23/pet-model.md`.

## 2026-08-25 — M23 mechanics family 8: timed-buff uptime weighting (m23/buff-uptime)

`Skill_BuffSelfDuration` records no longer fold always-on into the base
sheet. The fold sites skip them; a dedicated collector re-derives each
record at its effective level and merges
`min(1, duration / (cooldown + cast_time))`-weighted stats into the combat
base on every evaluation path (full, search hot path, delta, ledger,
rotation). Authored record values only — CDR/cast speed ignored, so the
default understates real upkeep (conservative in the direction the owner
ruling demands). The rotation scheduler realizes the same duty cycle
deterministically and inherits the same factor; it is otherwise untouched.

Dedupe: the wave-3 proc machinery owns devotion stars + AutoProc grants;
the timed fold owns tree skills + Passive-class grants + linked records.
The populations are disjoint by construction and pinned by unit tests. A
duration buff is counted exactly once, on every path.

Confidence: one provenance row per folded record plus an explicit
Approximate component citing the interval assumption; headline relevance
iff weighted stats touch offensive/OA/attack-speed names.

Outputs change by design for builds carrying timed buffs with uptime < 1.
Fast profile 908/908 green; no fixture pin moved. Before/after on an
Ascension carrier (installed data): static 973 -> 622 DPS at uptime 0.417,
rotation 986 -> 630, full-uptime control byte-identical
(evidence/m23/mech-buffup.md). One coordinated EVALUATOR_SEMANTIC_VERSION
bump remains pending for the wave.

## 2026-08-29 — M23 Onslaught combo-charge blocker

The practical rotation scheduler models the supported generator subset. A
weapon-pool activation adds one stack to shared state when the authored
melee/ranged gate is resolved. The pool uses one cap when all active generator
caps agree, expires using the authored duration, and does not apply a damage
multiplier because the dynamic consumer predicate and target-event timing are
not represented by the scheduler.

Generator-only rotations with a known weapon mode and one/equal cap receive a
rule-validated component. A possible consuming action, an unknown weapon
mode, unequal caps, static scoring, spend reduction, or same-action ordering
keeps the component unsupported. The authored multiplier table remains an
evidence-only data reference and is not used by this subset. No fixture
repins were used. The evaluator semantic identity was bumped because
confidence and practical rotation behavior changed.

Evidence: `evidence/m23/onslaught-blocker.md`.

## 2026-08-31 — M24 telemetry complete; bounded initializer blocked

M24-A is integrated as opt-in search telemetry. With telemetry disabled, the
normal search path retains its existing candidate ordering, evaluator results,
acceptance gates, and archive behavior; the identity regression and funnel
tests cover this contract. Stage A evidence and raw captures are under
`evidence/m24/stage-a.md`.

M24-B remains blocked. Two generic bounded-initializer candidates produced
0/32 productive stage-1 cells and 0 initializer first-feasible events in the
fixed cohort. The three-seed, 30-second full-scale Grenado run produced no
feasible incumbent, despite 87 ALNS iterations (30 accepted, 57 rejected) and
9 restarts. The rejected candidate commit `23eb8e2` is not integrated, and no
initializer setting, default, or ordering change is retained. See
`evidence/m24/stage-b.md` and `evidence/m24/checkpoint-report.md`.

## 2026-08-31 — M24-C2 constructive-greedy initializer rejected

The selected M24-C direction is constructive domain-by-domain greedy (A).
The clean implementation at `bf282ef` preserved the ordinary complete `Build`
boundary and central legality/policy/search machinery, but failed acceptance:
the fixed 32-cell cohort produced 0/32 productive cells, the Grenado probe
first became feasible at 30.15 seconds / evaluation 33,727, and the mandated
three-seed run produced 0 ALNS iterations with only 33.3% aggregate
feasibility. No behavior from that commit is integrated.

The feasibility beam (B) remains explicitly deferred; corpus seeding (C) is an
optional future shortcut only. Disposable width-1/width-16 traces show gear
removing the dominant resistance deficit in the greedy path while width 16
spends its budget before gear, which is insufficient evidence for a beam
fallback. Acceptance also exposed an evaluation-accounting gap: exact
allocator probes call evaluator fast paths without fully incrementing engine
evaluation counters. The next evidence need is an isolated, unified-accounting
reprofile that can establish or reject a <=15-second feasible Grenado seed
followed by ALNS iterations. See `evidence/m24/c2-negative/report.md`.

## 2026-08-31 — M24-E0 unified raw work accounting

The evaluator cache now owns an opt-in, thread-safe `WorkMeter`. Search enables
it at the `SearchEngine` boundary. It records raw constraint checks, structural
and policy validation checks, allocator probes from skill/attribute/gear/addon/
affix/relic scans, fast evaluator requests, full static evaluator requests,
rotation requests, fold/score/ledger/imported-roll cache requests, and
per-tier cache hits including constraint-report and policy memo hits. Categories
remain separate and can overlap; no weighted work unit was added. Reset is
guarded as a pre-run operation, and `SearchOutcome::work` is an additive
workspace-internal diagnostic field.

The legacy `SearchEngine::evals_used()` counter and deterministic budgets remain
unchanged and are explicitly partial for fast allocator work. Fixed-path tests
reconcile local allocator probes with the meter, and static full requests with
the legacy engine count. Meter-disabled and meter-enabled evaluation outputs
remain identical. No solver or constraint-kernel work started.

Evidence: `evidence/m24/work-accounting.md`.

## 2026-08-31 — M24-E constraint-kernel pivot

M24-E0 made raw search work visible through the shared opt-in `WorkMeter`.
M24-E1 classified the current hard constraints. Its 22/25 value is
source-level model-family coverage only. It is not runtime coverage, solver
readiness, or validator completeness.

M24-E2 ran a disposable HiGHS 1.15.1 prototype. The corrected Layer 1 model
used 8,846 variables, 2,270 constraints, and 96,494 nonzeros. Layer 2 used
9,834 variables, 3,282 constraints, and 588,823 nonzeros. Both layers solved
38/38 bounded contexts, including the fixed 32-cell cohort at 32/32. Grenado
reached a validator-feasible Build in 3.82 seconds at Layer 1 and 4.59 seconds
at Layer 2 on the recorded host. These totals include model and context work;
solver wall time and authoritative validation time are recorded separately.

The corrected prototype recorded zero solver/validator mismatches across its
76 assignments. The first model missed direct resistance fields because it
searched only for names ending in `Resistance`; that defect was fixed before
the accepted result. The E2 cohort uses synthetic bounded policies and
contexts. It has no attribute, skill, devotion, affix, or quality model, and
the broad Layer 2 cohort selected no addons.

M24-E3 adopts a hybrid feasibility architecture. The first production kernel
domain is gear, defensive totals, and restricted resource repair. Existing
specialized skill and devotion solvers remain. The central validator and
`CompiledBuildPolicy` remain authoritative. The evaluator remains the source
of numerical quality. Private partial or infeasible states are allowed, but
the evaluator and archive accept complete canonical `Build` values only.

Constructive initializer experiments are closed negative. No beam fallback is
added. Corpus seeding stays optional. ALNS remains `UNPROVEN` and moves behind
solver-backed restricted repair. Search Space Compiler and broad mechanics
work remain deferred. No production `ConstraintKernel` or solver dependency
was added. See `evidence/m24/constraint-kernel-decision.md`.

## 2026-09-01 — M25 production hybrid constraint kernel

The accepted M25 history was fast-forwarded onto `m23/integration` at
`9ecf5b8`, preserving the owner's untracked files. Production now has a
solver-independent `gd-constraints` interface and a maintained HiGHS backend
(`highs` 2.4.0, `highs-sys` 1.15.0). The Layer-1 service in `gd-search`
models base gear, exact set tiers, player-eligible candidate domains,
weapon/offhand compatibility, policy restrictions, and nine additive
resistance floors. It translates every assignment to an ordinary canonical
`Build`, then runs completeness, the authoritative validator, compiled policy,
requirements, constraint report, and set parity gates.

Restricted repair freezes the baseline except for caller-selected free gear
slots, enforces an actual base change and policy distance limits, preserves
non-free state, and returns a validated Build or a typed infeasible, limit,
backend, translation, baseline, request, or authoritative rejection result.
There is no fallback, beam, ALNS, quality objective, or search callsite.

The real acceptance run passed 38/38 Layer-1 contexts, the Grenado case,
nonzero-context and rich Sorcerer preservation controls, and a Grenado Head
repair. No solver/validator mismatch was observed. Full fast nextest passed
1067/1067. Full nextest encountered one timing-sensitive existing diverse
fixture failure (4 cells versus 4); the same test passed in isolation at
12.041s. This is documented in the M25 evidence and does not alter evaluator
or search identity. ALNS remains `UNPROVEN`; the next milestone tests it only
as a controller over solver-backed feasible repairs.

## 2026-09-01 — M26 ALNS repair expressiveness preflight

The first bounded solver-backed repair preflight tested exact two-slot and
four-slot/set transitions, the requirement trap, the specialized +skill path,
and two full Grenado scopes. Synthetic and real cases that the Layer-1 kernel
can represent passed the authoritative gates. The requirement-trap witness
needs a Head item and 100 strength. Existing attribute repair makes that
candidate legal when it is supplied directly, but the kernel rejects it at its
requirements gate before that repair stage runs. The controller study is
therefore `REPAIR-LIMITED`; ALNS remains unjudged and `UNPROVEN`.

The repair API now supports a caller-selected minimum base-change count. The
repair minimum remains incumbent-relative, while a compiled policy's maximum
gear-change budget is anchored to its immutable policy baseline. No evaluator,
ranking, default search, or ALNS behavior changed. See
`evidence/m26/alns-repair-preflight.md` and its machine-readable results.

## 2026-09-01 — M26-B repair composition boundary

The strict Layer-1 repair path remains unchanged. A separate composition path
can pass a solver-produced base-gear assignment to the existing addon,
attribute, and skill repair stages when the request and compiled policy permit
those stages. Only strength, dexterity, and intelligence deficits can defer.
Level requirements remain kernel failures. The final boundary runs complete
canonical validation, policy, requirements, constraint-report, and set-parity
gates. Focused composition tests originally passed 5/5. No evaluator, ranking, default
search, ALNS, or HiGHS model semantics changed. See
`evidence/m26/repair-composition-boundary.md`.

The follow-up boundary review added direct kernel tests for missing stage
authorization, required the composed API itself to fail closed for attribute
and effective-skill deferrals, and added a policy-invalid specialized-output
test. The focused composition set is now 8/8. Specialized output is checked
for completeness, validator, policy, requirements, and loadout legality
before the final evaluator call.

## 2026-09-02 — M26 ALNS adequacy gate

The corrected bounded study exercised solver-backed composed repairs across
requirement, +skill, coupled-pair, and package/set topology fixtures. It
produced 378 distinct repaired candidates, accepted 210 moves, and recorded
114 improving moves across 48 bounded fixture runs. All 576 repair attempts
were repaired in the fixed-scope controls, and all 42 applicable topology
witnesses crossed. Earlier pair and package transition evidence and the real
Grenado two-slot/four-slot repair evidence were reused.

The natural real-Grenado portfolio ran 12 cells and selected the kernel path
seven times, but produced zero repaired kernel candidates: five selections
were non-gear destroy-scope failures and two reached limits. The compatible
fixed-scope controls repaired all 32 attempts and accepted two improving
four-slot candidates. The bounded verdict is `CONTROLLER-FAIL` for
independent destroy/repair selection only. Global ALNS quality and
cross-start seed sensitivity remain unproven. No evaluator, ranking, kernel,
default-search, or persisted identity semantics changed. The superseded
compatibility-control artifacts remain preserved beside the corrected report;
see `evidence/m26/alns-controller-final.md`.

## 2026-09-03 — M26-C compatible-action controller closure

The typed compatible joint-action implementation is integrated as the
controller basis for constrained `improve`. It selects uniformly from the
currently applicable destroy/repair rows around a feasible incumbent. The
owner profile completed 275/276 action cells; 91/275 produced distinct builds
and 35/275 improved an incumbent. Real action cost spans about 0.3 to 60
seconds.

The accepted controller comparison does not support adaptive selection.
Adaptive ALNS had a median gain of -24.89% versus uniform and won 2/4 seeds.
UCB had a median gain of -11.87% and won 1/4 seeds. Neither met the
predeclared improvement threshold. Adaptive-controller research is closed and
the comparison must not be rerun. The static artifacts are preserved under
`evidence/m26c/`.

This is not a claim that LNS is globally adequate. Real start sensitivity is
the only remaining `improve` question. `discover` stays separate and should
use a multi-start skeleton portfolio with local improvement below it. GA,
macro search, larger MILP domains, Search Space Compiler, and EvaluationSession
remain outside this checkpoint.

## 2026-09-04 — M27 bounded search-topology studies

The bounded real-start sensitivity study did not run LNS. The current real-save
corpus provides two materially different feasible Grenado starts for the fixed
problem, but not the required third genuine source. Family C is structurally
distinct but has Pierce 77 against the hard floor of 80. The status is
`WAITING_FOR_REAL_START_EVIDENCE`; no `BROAD-ENOUGH`, `LOCAL-ONLY`, or
`RESOURCE-LIMITED` decision is claimed. The normalized start artifacts remain
preserved evidence and are not active fixtures. EvaluationSession remains
blocked until the source gap is resolved.

The bounded discover portfolio study completed 60/60 matched cells from 30/30
feasible distinct starts across five structural families. Fifty-four cells
improved. The pooled archive replay processed 57 entries, accepted 12, and
retained 11 final members after normal Pareto domination. The corrected
decision is `PORTFOLIO-SUFFICIENT` at the tested objective and archive level.
Channel and Devouring Swarm entries were dominated in the pooled archive.
Bloody Pox has a specific finalization or harness defect with a local-search
failure signal; it is not evidence of a missing structural family.

The checkpoint does not establish global LNS adequacy or reopen controller
research. `discover` uses multi-start skeletons with local improvement below
them. No production discover defaults, evaluator semantics, ranking, or
persistence identity changed. No GA, macro search, larger MILP domain, Search
Space Compiler, or EvaluationSession was implemented.

M26-D separately records installed build `24825149` and fingerprint `689b...`
against older live-data pins. It preserves old fixture provenance and waits
for a reviewed refresh. No fixture was repinned.

## 2026-09-04 — M27 improve study correction and close

The authorized Family C repair is retained as
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`. It changes only the Main Hand
augment (`b221a_enchant.dbr -> a25a_enchant.dbr`), raises Pierce from 77 to 85,
preserves the source save identity and all 14 roll entries, and passes the
authoritative gates. Its source hash is `cf478c8ca3fa7169` and repaired hash is
`718b6f8f757a7325`.

The retained improve execution contains all 12 cells, but it is
`RESOURCE-LIMITED`, not `LOCAL-ONLY`. Eleven cells reached the 2,000
full-evaluator cap; Family A seed 73 also reached the 20,000 allocator-probe
cap. The old runner reported `completed` because it checked only the wall
limit. A separate protocol failure also invalidates topology inference: A and
B used old `[50,0]` source-derived or materialized fixtures instead of the
requested genuine `[50,50]` real-save inputs. Raw metrics remain preserved for
those exact fixtures only. The corrected study runner counts work caps,
calculates even-sample medians conventionally, and fails closed on input-class
provenance mismatches.

No evaluator, legality, policy, ranking, production-search, or persisted
identity semantics changed. Discovery remains `PORTFOLIO-SUFFICIENT`; adaptive
controller research, macro search, GA, Search Space Compiler, and data-drift
refresh remain closed or separate.

## 2026-09-04 — M28 EvaluationSession semantic foundation

The accepted M28 implementation establishes a two-object interaction boundary:
`EvaluationRuntime` is created once for one loaded model/data and owns the
existing evaluator identity and caches; `EvaluationSession` owns baseline and
current builds, policy/context, typed mutations and invalidation, revisions,
comparisons, and operation presentation state. Numerical evaluation and
`BuildDelta` remain delegated to the existing evaluator paths. Improve and
discover remain delegated operations whose front/archive admission state is
operation-owned.

Acceptance is semantic identity: nominal-roll session evaluation, mutation and
recompute, improve, and target/execution changes match their existing
standalone command semantics. Imported static evaluation and comparisons remain
supported; imported-roll improve is a typed deferred/unsupported operation
until candidate-local roll identity can cross the search boundary. Session
cache reuse is constrained by build, context, data, roll, and evaluator-version
identity, with typed invalidation visible to callers.

Opt-in action observations expose raw kernel, specialized repair, evaluator,
cache, duplicate, and archive categories for one bounded measurement. This is
diagnostic evidence only: no performance acceptance, speed claim, evaluator,
legality, policy, ranking, search-coverage, or persisted-identity change is
claimed. `IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`; discover
remains `PORTFOLIO-SUFFICIENT`. Live-sheet capture and game-data fixture drift
remain evidence blockers.

## 2026-09-05 — M29 CLI consolidation around EvaluationSession

M29 is complete. Build-workflow commands now share the session/runtime
contracts for loading, evaluation, typed mutation, comparison, improve, and
discover orchestration. The CLI keeps operation-owned frontiers, archives,
ablation reports, and specialized imported-addon search where their semantics
require it. Imported static evaluation and comparison remain supported, and
imported-roll improve keeps its typed deferred/unsupported result.

Semantic parity evidence is recorded in
`evidence/m29/cli-session-consolidation.md`. No evaluator formula, legality,
policy, ranking, search, cache, fixture, or persisted identity semantics
changed. `IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`; discover
remains `PORTFOLIO-SUFFICIENT`. Live-sheet capture and build-24825149 data
drift remain separate evidence lanes.
