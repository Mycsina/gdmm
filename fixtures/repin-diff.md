# gdmm fixtures repin diff (commit this file with the re-pin)

installed build: steam-build-24619876
data fingerprint: d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
pinned builds before: steam-build-24512838, steam-build-24619876

## 2026-08-26 — M23 ev-sheet (expected-value sheet semantics): one pin moved

The sheet/verification identity now weights every chance-gated `{field}`
Modifier entry by chance/100 (KB 04 static pass: the engine's display
accumulators apply expected value; live combat rolls the stream). One
in-repo expectation moved by design:

- `crates/gd-cli/tests/import_save.rs`
  `acceptance_fixture_with_imported_rolls_reproduces_the_captured_sheet_live_data`:
  SHEET-MODE dps 190,485 -> 156,435 on fixtures/acceptance/sorcerer_ZP4m7YGZ
  (the only fixture carrying a chance-gated modifier carrier, Reckless
  Tempest tier2_13e +250% lightning @30%). The test comment carries the
  justification and the -2.62%/+0.26%/+18.6% ambiguity band vs game anchor
  160,642.

Checked, nothing else to re-pin:

- Bench optima table (`fixtures/bench/optima.json`) and every archetype
  fixture: no instance allocates tier2_13e or any other gated carrier;
  instances are score summaries with no devotion content. Fast profile
  re-ran green end-to-end (932/932, 72 skipped) with zero bench/archetype
  row edits.
- Combat outputs cannot drift by construction: the scheduler-driven paths
  (search/fold DPS, rotation hits, proc-trigger payloads) keep staging the
  authored full values; the carrier's combat DPS line is byte-identical
  before/after (293,549).
- The two `addon_search_*` load-order caveats documented in the 2026-08-25
  survivalcorr entry still apply to local runs; they are environmental,
  not pins.
## 2026-08-25 — M23 survivalcorr (CC removal + DoT pressure): no pin moved

Both owner rulings change survival outputs by design. Verified expectation:
the locked fixture set pins only DPS-side metrics — archetype rows, bench
optima, and the acceptance sheet allocate no survival-sensitive assertion,
and the full fast profile re-ran green after both family commits
(903/903 passed, 69 skipped) with zero fixture-row edits in this branch.
Nothing to re-pin. EVALUATOR_SEMANTIC_VERSION bump remains pending for
the wave (orchestrator applies at merge); survival numbers differ for
every build (DoT pressure applies per preset regardless of gear), so a
post-bump re-run of the fixture set is still required before merge.

Before/after on the owner acceptance carrier
(fixtures/acceptance/sorcerer_ZP4m7YGZ, `build --scenarios all`):
ttw_no fell celestial 25→13 s, sustained-boss 67→27 s, spell-burst
85→46 s, large-burst 21→19 s, fast-small-hits 300→221 s (horizon-capped
before); burst99 rose accordingly (celestial 11,312→16,227). CC-resist
removal itself moves nothing on this build's TTW (it survived every
scenario before and after); its stun 80/freeze 70 fold stays on the
sheet as Supported-descriptive.

Known non-pins: the two `addon_search_*` search.rs tests fail when the
suite runs at default thread count on this loaded machine and pass at
<= 4 threads (documented at base integration@4a8d55e); additionally,
`gd-cli::gear_swap_sweeps_*` fails under a DEBUG-profile invocation
(strict dev audit fails debug model loads by contract) and passes under
--release — run the documented gate command.
## 2026-08-25 — M23 mech-fields (family #11): no pin moved

The unclassified-field triage consumed three stat families that change
evaluator outputs only for builds carrying them: MI/affix bonus flat
damage (`offensiveBonusPhysical{Min,Max}` → physical pool), and the gear
retaliation slow-attack-speed rider (survival attacker-CC channel). The
locked fixture set pins archetype rows, bench optima, and the acceptance
sheet; none of those builds carries any of the newly consumed stats, so
the fast profile re-ran green with every fixture row identical — nothing
to re-pin. Live-data spot checks confirm the affected records are MI
weapons / faction / upgraded gear, loot affixes, and shoulder/amulet
retaliation bases outside the fixture gear lists. One
EVALUATOR_SEMANTIC_VERSION bump remains pending for the wave (not
applied by the family agent) because evaluator/survival results can
differ for builds that carry the newly consumed fields.
## 2026-08-25 — M23 mech-buffup (family #8): no pin moved

Uptime-weighted timed self-buff folds (`Skill_BuffSelfDuration`) change
evaluation output only for builds that allocate such a skill (tree,
linked record, or grant) with uptime below 1. The locked fixture set
(archetype rows, bench optima, acceptance sheet, C3 digests) allocates
none: fast profile 908/908 green with every pinned row identical —
nothing to re-pin. Before/after evidence on real data lives in
historical M23 mechanics audit §3 (Ascension carrier: static 973 -> 622 DPS
at uptime 0.417; full-uptime control byte-identical; rotation 986 ->
630). EVALUATOR_SEMANTIC_VERSION bump remains pending for the wave.

Known non-pins: `dev_mode_rejects_unknown_fields_on_installed_data_live_data`
fails identically at base integration@d92e6a6 (family #11 coverage audit
debt on the installed data), pre-existing, not a buffup regression. The
two `addon_search_*` wall-clock flakes documented above did not reproduce
in this run.
## 2026-08-25 — M23 scoreproc (search-path proc credit): no pin moved

The closed-form trigger-stream credit lands only inside the search score
path (`score_target_inner`); the fold path that produces every locked
fixture number is untouched, so archetype rows, bench optima, and the
acceptance sheet re-verified identical (archetype table re-evaluated live;
fast profile green except the pre-existing gear-swap data-audit failure
and the load-flaky addon_search pair). Improve-derived search rankings may
shift BY DESIGN for builds with modeled damage procs — discovery-only:
the improve command's printed rows come from the fold path and did not
move. Toggle `improve --no-proc-credit` restores pre-change scores
bit-for-bit. Evidence: historical M23 score-path audit.
## 2026-08-25 — M23 mech-secondary (family #12): no pin moved

Secondary attack riders + pet-modifier folds change evaluator output only
for builds allocating a `SkillSecondary_*` rider node (Explosive Strike,
Nightfall, Torrent, Volcanic Stride, Fault Line) or tree/item pet-modifier
bonuses. No locked fixture allocates any of these: fast profile 909/909
green with every pin identical; the gd-cli live-data set is 40/40 including
the archetype lock, the acceptance-fixture explain/confidence rows and both
funnel smokes. The acceptance sorcerer's vindictiveflame2 (ForkLightning)
stays deliberately unevaluated (rides the default-attack trigger stream,
family #1 dependency). Census pins are per-ARZ record/string counts only —
untouched. EVALUATOR_SEMANTIC_VERSION bump remains pending for the wave
(orchestrator applies at merge).
## 2026-08-25 — M23 family #5 poolbonus: acceptance sheet pin moved by design

The chance-gated Modifier stream (KB 04 SkillAttributeStore wave) changes
evaluation output for any build carrying a chance-gated carrier — on the
acceptance fixture exactly Reckless Tempest tier2_13e (+250% lightning
@30%). Pins:

- gd-cli import_save live-data test `acceptance_fixture_with_imported_
  rolls_reproduces_the_captured_sheet_live_data`: SHEET-MODE dps
  153,043 -> **190,459** (per-hit 115,671 -> 143,950; game anchor
  160,642). The old -4.7% agreement was two documented defects
  cancelling (the +251 lightning Tempest over-fold vs the missing
  stage); with both fixed the per-type sheet pools reconcile to +/-1 and
  the remaining gap is the unmasked flat-composition audit
  (historical M23 pool-bonus audit). Never fitted.
- gd-cli main.rs shared-term anchor test: band REVERTED to 0.8..=1.2
  (the WIP had widened it to 1.35 to fit its double-counted 201,714);
  measured ratio 143,950 / 121,646.5 = 1.183 stays inside.
- confidence/ablation classification tests: the blanket "damage pool
  skill-side bonus term" Approximate component is replaced by per-source
  Modeled "chance-gated skill-side bonus stage" components (tier2_13e on
  the fixtures); the Tempest sheet-exclusion component stays Approximate.
- Archetype rows / bench optima: fast profile green except the
  pre-existing gear_swap environment failure that reproduces at base
  HEAD (unclassified-field audit vs installed build); no archetype value
  moved in the fast set.
- EVALUATOR_SEMANTIC_VERSION not bumped here (orchestrator instruction);
  the merge must apply the wave's one semantics bump because results
  change for builds carrying chance-gated carriers.

## 2026-08-25 — M23 mech-filler (family #4): one C3 parity digest moved, no archetype pin

The default-attack filler stream (rotation mode) changes evaluation
output by design for builds with idle windows + weapon-pool grants.
Locked fixture pins did not move: all archetype rows, bench optima and
the acceptance sheet re-verified green in the fast profile (896/896) —
the synthetic archetype fixtures either carry no WPS grants or no idle
windows ≥ one weapon swing. One pin moved:

- gd-cli `improve_without_only_matches_c1_front_save_and_archive_output`:
  TERMINOLOGY_REFERENCE_DIGEST 0x3ae5201d5c66864f -> 0x079a2a969ff07d2e.
  Cause: reporting prose only. The static-mode weapon-pool grant reason
  changed ("fires on default weapon attacks; static evaluation has no
  timeline, so there is no default-attack filler stream on this path;
  rotation mode schedules it") and rotation explain output can carry
  the filler ledger line + per-grant cadence notes. The test's archive
  points (`1540.996…`, `14896.297…`) and entry hashes
  (`03a949e703131e9c`, `40f9f748f18ada77`) are asserted UNCHANGED in
  the same test — ranking is untouched; only grant-reason text entered
  the canonical JSON.

Live-data before/after on the owner crossfire/salvo/duelist carrier
(fixtures/acceptance/sorcerer_ZP4m7YGZ, Grenado main): rotation-perfect
window unchanged at 413312 DPS (no idle windows ≥ one swing — the
charge-pool stream packs itself, so nothing moves and the grants keep
precise unsupported reasons). Under the relaxed profile the same build
moves 108452 -> 121613 rotation DPS (+12.1%): 18 filler swings at
0.600/s across 7.86 s of idle windows contribute an 11099.8-DPS
"default-attack filler" ledger term, Crossfire/Salvo/Duelist join as
Approximate mix shares (2397.5/2397.5/3030.9 DPS + player ADCTH), and
the OnAttack/OnCrit devotion streams re-bind to the filler cadence.
`--no-filler` reproduces the pre-filler numbers byte-for-byte on the
same seed (unit-pinned). The wave still needs one
EVALUATOR_SEMANTIC_VERSION bump (not applied by the family agent).

Known non-pins: the two `addon_search_*` search.rs tests fail when the
suite runs at default thread count on this loaded machine and pass at
<= 4 threads; verified identical failure at base integration@4a8d55e
(wall-clock deadline in `pick_addon_best`), pre-existing flake, not a
mech-fix regression.
## 2026-08-25 — M23 mech-fold (family #2): no pin moved

Uptime-weighted proc buff/debuff folds change evaluator outputs only for
builds whose modeled procs carry stat windows. The locked fixture set
(archetype rows, bench optima, acceptance sheet) allocates no such proc:
fast profile 899/899 green with every fixture row identical — nothing to
re-pin. A devotion-proc-heavy demo spec (Tempest + Ulzaad + Behemoth
carrier) moved by design: static DPS 4920 -> 4990, rotation DPS
7138 -> 7251; ledger residual stays 0.000000
(historical M23 mechanics audit §3). EVALUATOR_SEMANTIC_VERSION bump remains
pending for the wave (orchestrator applies at merge).

## 2026-08-25 — m23/mech-fix RE corrections: no pin moved

The mech-defense corrections (energy absorption demoted to report-only
income; large-burst preset Knockdown -> Stun; CC caps bound only where
authored) change survival outputs only. The locked fixture set pins
DPS-side metrics (archetype rows, bench optima, acceptance sheet); the
full fast profile re-ran green — no fixture row moved, nothing to
re-pin. One EVALUATOR_SEMANTIC_VERSION bump remains pending for the
wave (orchestrator applies it at merge); survival outputs differ for
builds carrying the affected fields, so a post-bump re-run of the
fixture set is still required before merge.

Known non-pins: the two `addon_search_*` search.rs tests fail when the
suite runs at default thread count on this loaded machine and pass at
<= 4 threads; verified identical failure at base integration@4a8d55e
(wall-clock deadline in `pick_addon_best`), pre-existing flake, not a
mech-fix regression.
## 2026-08-25 — M23 mech-triggers (family #1): no archetype pin moved

Static and rotation evaluation now schedule the modeled auto-cast
trigger streams (family #1). The synthetic archetype fixtures allocate
no damage-bearing devotion procs and no auto-cast item grants, so every
archetype row re-evaluated identical (`gdmm dev archetypes` green after
all family commits). The owner acceptance fixture (sorcerer_ZP4m7YGZ,
rolls from fixtures/import/sorcerer_v11_fixture.gdc) moves by design:
static DPS 245678 -> 262830, rotation DPS 404268 -> 413312; the
stormfield and Stormcage Chain Lightning grant rows switch from blanket
unsupported reasons to approximate trigger-stream DPS numbers with the
documented encounter assumption inline. Not pinned anywhere; the wave
still needs one EVALUATOR_SEMANTIC_VERSION bump (not applied by the
family agent) because evaluator results change for builds carrying
modeled procs.

## 2026-08-25 — M23 mech-defense (families #9/#10): no pin moved

Survival-side consumption of the per-type CC resists and
characterEnergyAbsorptionPercent changes survival outputs only for builds
carrying those stats. The locked fixture set pins DPS-side metrics only
(archetype rows, bench optima, acceptance sheet); all fast-profile fixture
tests re-verified green after both family commits — nothing to re-pin.
The wave still needs one EVALUATOR_SEMANTIC_VERSION bump (not applied by
the family agent) because evaluator/search results can differ for builds
that carry the newly consumed fields.

- steam-build-24619876 retaliation [cadence] dps: 1850.1
+ steam-build-24619876 retaliation [cadence] dps: 2465.1
- steam-build-24619876 retaliation [cadence] per_hit: 424.7
+ steam-build-24619876 retaliation [cadence] per_hit: 734.7
- steam-build-24619876 retaliation [cadence] retal_dps: 1148.1
+ steam-build-24619876 retaliation [cadence] retal_dps: 1250.4

archetype rows: re-evaluated against the installed build, no value changes

## 2026-08-25 — wave bump v2→v3: pet model corrections (m23/mech-pets)

Two rows in fixtures/archetypes/pet.json moved, both [thorned-horror]
pet_dps/dps: 1317.400 -> 1450.520 (+10.1%). Cause: pet crit now rolls
the shared OA-vs-DA table (OA 152 from the linear bio equation; innate
+33% crit damage at level 16 gives x1.10103; 1317.42 x 1.10103 =
1450.52). All other archetype rows verified unchanged. Evidence:
mech-pets final report, pet-300 campaign deltas, historical optimizer log
2026-08-25 entry.

## 2026-08-25 — wave bump v4→v5: mechanics wave close (families 1,2,4,8,11,12 + #5)

Families landed this window: trigger streams (#1), uptime-weighted
payload folds (#2), WPS filler (#4), timed-buff static folds (#8),
field triage (#11), secondary/pet-fired templates (#12), and the
pool-bonus stage (#5, from RE verdicts). Family #11's own entry records
"no pin moved"; filler re-pinned its C3 prose digest at merge time.
Builds carrying chance-gated modifiers, duration buffs, modeled procs,
or newly consumed fields move at this bump; the sorcerer acceptance
anchor moves with the #5 correction (sheet pools reconcile to ±1 per
type; the old -4.7% was two defects cancelling). Post-bump fixture
re-run follows in the same commit series.

## 2026-08-26 — wave bump v5→v6: sheet EV semantics (family #5 display parity)

Chance-gated modifiers stage at value x chance/100 in the sheet
identity only; combat keeps authored full values. One pin moved: the
in-repo acceptance expectation 190485 -> 156435 (-2.62% vs the game
tooltip 160642; +0.26% under the alternative rata reading — see KB 04
static-pass verdict and evidence on m23/poolbonus-ev).

## 2026-08-26 — M23 additive modsum follow-up

The final release rerun moves the latest expectation 156435 -> 125914 for
SHEET-MODE and the combat result 300266 -> 300596. The +330 combat delta is
the Tempest +75 player-wide expected-value modifier reaching the full proc
payload; the acceptance ledger contains no direct gear source for this delta.
Earlier pins remain historical.
