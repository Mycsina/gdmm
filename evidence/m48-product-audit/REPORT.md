# M48 — current GUI and CLI product audit

Status: COMPLETE, 2026-10-01. Root interpretation; workers collected observations only.

The application is not yet dependable as a general character improver. The
highest-priority findings are lost imported character level, incomplete attack
and pet streams, and an owned-inventory intake blocker. The GUI has real layout
defects, but fixing its visuals alone would leave misleading evaluations.
None of the three bounded nominal searches retained a useful alternative.
There are working interaction and evaluator paths; this audit does not establish
their numerical accuracy against live combat.

## Scope and evidence standard

Audited source `cf66fb9`, evaluator semantic identity
`gd-evaluator-semantics-2026-09-20-v12`, installed Grim Dawn data. No production
code or original game saves were changed. Three GPT-6 Luna High workers covered
live GUI use, serial CLI execution, and public-build/GD Stash/pet source intake.
Root inspected screenshots, canonical main-skill selection, and pet aggregation.

"Authentic save" below means an input copied from the persistent Steam Cloud
save tree with recorded hashes. It does not mean the decoded build was verified
against the visible game, nor that every save's origin was established as unmodded.
An exit-zero build is an evaluation observation, not proof of correct game
numbers, search admission, or faithful public-build conversion. Community builds
are diversity inputs, not independent combat oracles. Modified diagnostic drafts
are labeled separately from authentic saves. Search budgets do not prove an optimum.

## Evidence index

- [CLI commands, versions, and observations](cli/run-index.md)
- [Original corpus evaluations](cli/case-metrics.tsv)
- [Explicit target and practical-profile evaluations](cli/target-context-metrics.tsv)
- [Save import inventory](cli/import-summary.tsv)
- [Authentic-save evaluation outcomes](cli/save-evaluation-metrics.tsv)
- [Bounded search outcomes](cli/improve-search-summary.tsv)
- [Save copy hashes](cli/save-copies.tsv)
- [Live GUI observations](gui/access-and-source-observations.md)
- [GUI screenshots](gui/screenshots/)
- [Public corpus and GD Stash source observations](corpus/pet-and-public-builds.md)
- [Pet parsing and evaluation trace](pets/pet-model-inventory.md)
- [Controlled pet-passive observations](cli/pet-masterdeath-metrics.tsv)

## Findings already established

### GUI usability

The Build tab's lock/editor panel and footer overlap lower equipment slots at
the normal 1280×852 window. This is a functional layout defect: controls obscure
the paper-doll interaction they are meant to configure. See
[root's independent capture](gui/screenshots/root-build-overlap.png).
Item labels can leak game color markup (`^kPrismatic Diamond`), and the selected
base-item icon is reused for other item layers. Ring2's replacement picker shows
Ring1 slot labels. These reduce visual coherence and clarity.

The import picker filters types to `Skill_Attack*` or
`Skill_WeaponPool_BasicAttack`, followed by the active-button predicate. It is
not equivalent to the CLI's record/name resolution. The Eric save's visible
picker offers Blitz and War Cry but omits its invested Savagery; the CLI imports
Savagery (`Skill_WeaponPool_ChargedScaling`). This is a selection-coverage
discrepancy, not established save corruption. Selecting Blitz or War Cry can
enable Import; the issue is the absent intended attack, not a permanently disabled button.

There are clear workflow improvements: separate Configuration/Build/Search/Results
tabs, icons and names in selection menus, functional Lock all/Unlock all, and an
unsupported-search message that names Thermite Mine and explains why recommendations
were withheld. Missing-file errors still expose nested paths and OS error jargon.
The corrupt-save message exposes parser internals ("block length 91 runs past
the end of the save") instead of a recovery-oriented player explanation.

One modified Sorcerer diagnostic removed Thermite Mine from the draft only. Search
reached Results and retained only the baseline (133,384 practical DPS; survival
300.0s). This exercises empty Results, not alternative selection or inspection.
The original input was withheld and remains a distinct case.
The plot's vertical title overlaps tick labels. Its `300.0s` survival is a
300-second score cap, so the display implies more precision than was measured;
it should explain the horizon and display a capped value appropriately.

### Backend admission versus emitted numbers

**Imported character level is not preserved in the canonical build.**
`character_spec` retains decoded save level under `source.level`, but
`parse_build_spec` constructs `Build { level: 100, ... }`. Eric's save metadata
is level 33, CCarlos 42, and Messi 24; their evaluated builds are level 100.
The GUI's Eric label reflects that default, not the actual save level. Thus the
"authentic" rows preserve save-derived allocations/equipment/rolls, but are not
faithful whole-character evaluations. These inputs must not be described as
validated low-level character support. This can affect stat scaling, point
budgets, legal candidates, and recommendation interpretation; exact downstream
numeric error was not independently measured here.

Ten existing corpus inputs were evaluated in four modes: original static,
generic rotation, explicit-target static, and explicit-target practical. All
produced outputs, but all ten practical outputs have unsupported headline
confidence. Three selected heads in the existing corpus resolve to passive or
modifier records. CLI acceptance of those records does not validate a meaningful
player attack, so those filenames cannot establish the advertised mechanic coverage.

Seven of nine copied authentic saves decoded; original files were untouched.
With an allocated attack selected and imported rolls retained, four of those
seven pass current build validation. Three are rejected for skill-cap,
affix-compatibility, or two-handed/offhand legality. These are discrepancies
requiring source/game-rule investigation, not proof that the original saves
were edited or that a particular rule is wrong.

| Authentic input | Masteries | Selected head | Practical outcome |
|---|---|---|---|
| CCarlos | Soldier / Demolitionist | Blitz | Exit 0, approximate confidence, 116 DPS |
| Eric | Soldier / Shaman | Savagery | Exit 0, approximate confidence, 7 DPS; printed main rate 0 |
| Messi | Soldier / Oathkeeper | Righteous Fervor | Exit 0, approximate confidence, 70 DPS; printed main rate 0 |
| Bate | Demolitionist / Arcanist | Canister Bomb | Exit 0, unsupported headline confidence, 88,339 DPS |
| DamWin | Occultist / Shaman | Devouring Swarm | Skill cap rejection: `totem2_petmodifier` 12 above cap 0 |
| asd | Soldier / Nightblade | Cadence | Two suffix applicability rejections |
| Sabrina | Occultist / Berserker | Werewolf Claws | Two-handed weapon plus offhand rejection |

The zero main rates on charged attack replacers are a confidence/representation
concern even where admission succeeds. An approximate label and a search result
cannot substitute for verifying that the intended damage stream exists.

Root independently replayed `target/release/gd-cli build
fixtures/gt-builds/WpsDar.json`: exit 0, emitted 21,818 DPS for a selected
`Skill_Passive` head, with unsupported aggregate confidence. The correct head
path is `records/skills/playerclass04/wpattack0.dbr`.
See [raw replay](cli/raw/root-wpsdar-static-replay.txt).

## Diversity coverage boundaries

The loaded model has ten mastery trees: 45 possible unordered two-mastery pairs.
The ten existing nominal corpus inputs touch nine distinct pairs, with the
names Warder and Dervish both actually carrying Occultist/Berserker. Seven
authentic imports add five distinct pairs to the attempted evaluation inventory:
14 pairs were attempted, of which 12 have emitted evaluations. This is coverage
of execution paths, not 12 validated class combinations. Passive/modifier heads,
partial conversions, and unsupported headline components narrow usable evidence.
The other 31 pairs have no evaluator attempt in this audit. Fresh public pet
sources add source-intake observations, not additional successful evaluations.

Mechanic families with observed outputs include projectile/cooldown attacks,
a beam, default attacks, pet scaling, and charged attack replacers. DoT,
retaliation, WPS, and transformation coverage cannot be inferred from fixture
filenames. Full pet armies, player-scaled summons, devotion-pet interactions,
and calibrated in-game damage remain unproven.

### Pet representation

Pets contribute separate DPS rows, and equipped pet bonuses include Ascended,
components, augments, affixes, and relic completion. Pet damage correctly does
not count as player life leech. These are useful implemented paths.

The current `PetSpawn`/`PetDps` path has no explicit summon multiplicity and
adds one DPS row per allocated summon skill. Installed records have rank-dependent
pet limits and multiple Skeleton spawn chains. The evaluator also substitutes
effective summon skill rank into a parsed `(charLevel*A)+B` OA equation.
Installed bio records use `(charLevel*6.5)+50` for Hellhound/Blight Fiend/Wraith
and `(charLevel*6)+40` for Skeleton. At evaluation config level 100 the authored
base expressions yield 700/640; observed OA is 143/124/240/218 respectively.
The observed values reconcile with the implementation's summon-rank input plus
flat-added modifier pool, not a character-level substitution. These are concrete
representation issues; actual aggregate in-game error is not measured by this
audit. Unsupported Raven damage is explicitly flagged.

**A controlled current-data pair confirms missing pet-passive contribution in
the observed path.** Removing only rank-12 Master of Death reduces allocated
skill points from 195 to 183. Its linked pet-bonus record grants +85 total
damage modifier and +12 OA modifier. Nevertheless, all four modeled pet rows
(OA, speed, damage, DPS, uptime, and 16 bonus-source count) are unchanged at
DA 0 static, DA 3000 static, and DA 3000 practical.

At DA 3000 the rows remain Hellhound 348, Skeletons 494, Blight Fiend 184,
and Reap Spirit 6,379 DPS. Total static DPS changes 7,436→7,428 and practical
DPS 16,343→14,321; those total deltas are not a measurement of the absent pet
bonus. The player/rotation contribution changes independently. Both builds
remain unsupported headline confidence. This demonstrates a current missing
route, not an independently calibrated whole-game damage error.

### Owned-inventory search intake

The imported-roll search rejects hypothetical sourcing with
`roll_mode=Imported requires exact owned candidate provenance`, which is a valid
mode-contract safeguard. The owned route then fails a different boundary:
`inventory-build` reports 210 rows, four fingerprints, and zero unresolved rows
for a character plus existing shared transfers, but `improve --item-pool`
resolves only 67 base records and drops 143, then rejects the entire pool.
A save-only pool similarly reports 44 rows but downstream resolves 39 and drops
five. No rows were discarded to manufacture admission. This blocks the current
owned workflow on these observed inputs; it needs reconciliation between the
two inventory stages before stash-only recommendations can be claimed.

The pool contains component/crafting/consumable and story rows as well as gear.
Search resolves `base_record` against gear `ItemDb.by_path`; absent gear entries
become unresolved. The logs expose aggregate drops, not row-level reasons, so
the category counts do not identify exactly which 143 rows were rejected.
One decoded Equipped/Head entry is `records/storyelements/signs/signh.dbr`.
This is an additional save-fidelity anomaly requiring inspection; the audit
does not establish whether it originates in decoding, an input's history,
or another representation issue.

Separate hypothetical diagnostic copies remove the imported `rolls` object
and use nominal evaluation. Their search evidence does not validate the blocked
exact-owned route or reproduce the exact-roll baseline numbers.

### Bounded search outcomes

All three nominal/hypothetical searches used practical execution, the sustained
boss profile, five preferences, no survival floors, no pinned domains or slots,
and unrestricted change budgets. Each requested 60 seconds and 512 complete-build
candidate evaluations. All returned `no_improvement`, zero alternatives, and no
candidate-budget overrun.

| Case | Wall seconds | Candidate evaluations | Full evaluator requests | Retained alternatives |
|---|---:|---:|---:|---:|
| CCarlos / Blitz | 39.58 | 420 | 36,735 | 0 |
| Eric / Savagery | 46.19 | 321 | 70,536 | 0 |
| Messi / Righteous Fervor | 40.03 | 322 | 52,881 | 0 |

The budget counts complete candidate builds; it is not a cap on all internal
evaluator requests. Intermediate accepted moves are not final retained options.
No useful alternative was demonstrated in this cohort, and these bounds do
not establish that no better feasible build exists. The two charged-replacer
cases also inherit the practical damage-stream concern above.

### Public-build intake

Fresh Cabalist, Conjurer, and Ritualist payloads expose missing devotion and
Ascended conversion support. The checked-in pet case is partial and nominal.
The source quickbar's default pet-attack command differs from the fixture's
Skeleton summon headline. No stripped payload is counted as faithful coverage.
GD Stash's documented editing/import features provide useful save tooling;
the reviewed sources do not provide a combat-validation oracle.

## Checkpoint validation

Current behavior was exercised directly: 40 corpus evaluations, 14 primary
save-case evaluations, six controlled pet-passive evaluations, three bounded
nominal searches, import/owned-pool/failure diagnostics, and 19 live GUI captures.
These are execution observations, not correctness scores. Root independently
replayed the passive-head build and reviewed the visual defects.

The final integrity pass found 77 parseable JSON artifacts, 12 rectangular TSVs,
and no broken local report links. Production semantics, evaluator identity,
search implementation, and tests were unchanged. No unit suite was rerun as a
substitute for this evidence. Fresh release binaries were built from `cf66fb9`.

The nine staged saves and three transfer copies were checked against original
hashes and removed, along with the verified orphan audit GUI-help process.
Original save hashes remain unchanged. No audit worktree or branch was created;
the pre-existing M39 work and owner files were preserved.

## Explicitly untested or inconclusive

- Current GUI alternative selection, burst/recovery/change/confidence detail
  transitions: the bounded run retained no alternatives. Earlier milestone
  screenshots are not current acceptance evidence.
- Live pointer-hover previews/tooltips, Search cancellation, exact 960×640
  sizing, GUI owned-inventory import, and settings persistence across restart.
  The CUA API used did not provide a direct hover operation or achieve the
  requested narrow geometry; these are untested, not passes.
- Full faithful fresh public pet builds: current conversion blocks them.
- Actual game pet counts, attack choice/cadence, pet deaths/upkeep, and
  calibrated OA/DPS. Source-field consistency is not a live combat capture.
- The 31 unattempted mastery pairs, and general optimality/useful-search
  coverage beyond these finite inputs and budgets.

The GUI wrapper, isolated configuration/cache, and truncated test save were
removed after captures were reviewed; the original fixture hash is retained.
No pre-run owner-preference hash was captured, so byte equality of that file
cannot be asserted. The isolated audit workflow did not use Save settings.

## Product priorities (root interpretation)

1. **Import fidelity, trust boundaries, and attack streams.** Preserve decoded
   character level in the canonical build rather than silently assuming 100.
   Reject non-actionable selected heads
   consistently, make supported attack replacers selectable in the GUI, and
   verify their practical main stream before trusting recommendations. Confidence
   must describe omitted streams, not merely whether a process produced numbers.
2. **Owned mode.** Reconcile inventory creation and search resolution without
   silently removing records. Report the actual offending items and reason in
   player terms. Existing imported saves must not require invented nominal rolls
   to exercise the owned workflow.
3. **Pet semantics.** Represent count/spawn variants and apply character-level
   OA expressions correctly; audit class/devotion pet bonuses and mark missing
   contributions explicitly. Validate with controlled data-backed pairs and
   game observations rather than fitting output to a community calculator.
4. **GUI interaction and visuals.** Remove overlap in Build and chart labels,
   preserve slot context in replacement menus, translate raw stat keys/color
   markup, explain capped survival, and give actionable file-error recovery.
   Example: "This save file is incomplete or damaged. Choose another player.gdc
   file or restore a backup." Technical details can retain the parser message.
5. **Faithful diversity intake.** Preserve devotion/Ascended data and distinguish
   attack commands from damage heads. Name fixtures by actual masteries and
   mechanisms. Add full Conjurer/Ritualist cases before claiming pet breadth.

No production fixes are included in this audit. Improvements should be proven
against the specific observed contracts above; adding presentation assertions
or historical regression fixtures would not resolve these behavior gaps.
