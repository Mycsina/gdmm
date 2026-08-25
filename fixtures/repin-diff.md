# gdmm fixtures repin diff (commit this file with the re-pin)

installed build: steam-build-24619876
data fingerprint: d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
pinned builds before: steam-build-24512838, steam-build-24619876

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
  (evidence/m23/poolbonus.md). Never fitted.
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
(evidence/m23/mech-fold.md §3). EVALUATOR_SEMANTIC_VERSION bump remains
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
mech-pets final report, pet-300 campaign deltas, OPTIMIZER_PROGRESS
2026-08-25 entry.
