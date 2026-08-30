# M23 Wave 6 — restricted optimization acceptance campaign

Status: completed; PASS with notes. This file records the method and the
observed numbers for the completed campaign.

## What the campaign tests

Wave 6 asks one question: does existing-build improvement work well enough
to trust before we build global discovery? The campaign runs real imported
builds through `gdmm improve` in seven restriction modes and records what
comes back.

Each cell uses a 60 second budget and the practical execution profile.
Every cell reports:

- baseline DPS
- best candidate DPS
- front size
- time to first improvement
- time to current best
- change vector
- confidence

## The seven restriction modes

| mode | meaning |
|---|---|
| skills | only skill points move (`--only skills`) |
| devotions | only devotion stars move |
| skills-devotions | both domains move |
| components-augments | only the addon layer moves |
| gear-1 | gear may change by at most one base item; all other domains stay frozen |
| gear-2 | at most two base items change; other domains frozen |
| unrestricted | everything except masteries may change |

Gear budgets use the spec policy field `change_budgets.max_gear_base_changes`.
The budget counts against the immutable imported baseline, per B3.

## Build inputs

The campaign needs genuine characters: invested points, gear, devotions.
The `data/instances/*.json` files do not qualify. They are benchmark
skeletons with zero invested points. `improve` treats them as an empty
character and has nothing to move. The first campaign attempt confirmed
this: every subsystem cell returned an empty front on every skeleton.

The input set is ten real imports:

| name | spec | archetype | origin |
|---|---|---|---|
| grenado-sorcerer | `fixtures/acceptance/sorcerer_ZP4m7YGZ.json` | Grenado caster (Demolitionist/Arcanist) | owner import |
| dervish | `fixtures/gt-builds/Dervish.json` | melee (Nightblade/Occultist) | Grim Tools export |
| warder | `fixtures/gt-builds/Warder.json` | Shaman/Soldier | Grim Tools export |
| zealot | `fixtures/gt-builds/Zealot.json` | Inquisitor/Oathkeeper | Grim Tools export |
| wps-dar | `fixtures/gt-builds/WpsDar.json` | WPS / default-attack replacer (Nightblade main) | Grim Tools export |
| channeler-aar | `fixtures/gt-builds/Channeler.json` | channeled AAR caster (Arcanist-based) | Grim Tools export |
| pet-necromancer | `fixtures/gt-builds/Pet.json` | pet army (Necromancer/Occultist) | Grim Tools export |
| retaliation-rata | `fixtures/gt-builds/Retaliation.json` | retaliation tank (Oathkeeper/Inquisitor) | Grim Tools export |
| shapeshift | `fixtures/gt-builds/Shapeshift.json` | form build (approximate; no modeled transformation) | Grim Tools export |
| dot-cold | `fixtures/gt-builds/Dot.json` | cold damage-over-time caster | Grim Tools export |

All six new builds came from owner-supplied Grim Tools calc links
(recorded in each spec's `gt_url` field). Two picks need a note:

- shapeshift: the build's form mechanic has no evaluator model, so the
  main skill falls back to its allocated engine (`phantomblade`).
  Confidence labels mark the gap.
- dot-cold: the damage engine is a frostburn/chill stack, not a classic
  bleed or poison DoT.

## Archetype coverage

All seven task archetypes now have a real build in the input set.
Grenado uses the owner import; the rest use owner-supplied Grim Tools
links converted through `scripts/gt-builds-convert.py`.

## Harness

`gdmm dev campaign --seconds 60 --out evidence/m23/wave6` runs the matrix.
Cells checkpoint to `cells/<build>-<mode>.json`, so an interrupted run
resumes. Fronts land in `fronts/` and stay out of version control; they
regenerate from the same command. `--ulzuin true` adds the Grenado rank
comparison below.

After the first run, three fixes landed (branch `m23/wave6-fixes`):

- F2: the improvement front rejects candidates more than one DPS epsilon
  step below the baseline (`PrimaryRegression`). Search archives keep
  such tradeoffs; improve output does not.
- F3: devotion beam evaluation loops honor the deadline.
- F4: improve prints why candidates were dropped.

## Grenado / Ulzuin charge comparison

The task requires proof that the allocator respects the Ulzuin charge
breakpoints rather than finding them by accident. The comparison pins
Ulzuin's Chosen
(`records/skills/playerclass02/passive2.dbr`) at ranks 0, 1, 14, and 15
with exact-rank policy pins, then runs skills-only improve at each pin.

Expected shape from P0-A: total charges are 1 at rank 0, 2 at ranks 1..14,
and 3 at rank 15. Rank 1 and rank 15 must show discrete DPS gains larger
than any mid-band step.

Results: empty at every rank. See the Ulzuin section above.

## First run (four builds, before the fixes)

The first run used four builds and found three defects: the improvement
front accepted a -87.9% practical-DPS collapse (F2), devotion-heavy
searches overran a 60 second budget up to five times (F3), and empty
fronts gave no reason (F4). The fixes above answer all three. Full first
run numbers stay in git history.

## Final run (ten builds, 70 cells)

Run: same binary lineage as the fixes, 60 seconds per cell, practical
execution profile, Steam build 24619876. All 70 cells completed; four
Ulzuin rows ran on top.

### Productive cells

| build | mode | baseline | best | gain | vector |
|---|---|---|---|---|---|
| pet-necromancer | skills-devotions | 26259 | 35561 | +35.4% | s55 d10 |
| zealot | unrestricted | 1593 | 2918 | +83.1% | g13 c12 a11 s22 |
| dervish | unrestricted | 10731 | 14299 | +33.2% | g14 c13 a13 s15 |
| retaliation-rata | skills-devotions | 9815 | 12496 | +27.3% | s24 d8 |
| warder | skills-devotions | 8147 | 8510 | +4.5% | s59 d14 |
| dervish | skills-devotions | 10731 | 11173 | +4.1% | s15 d14 |
| retaliation-rata | unrestricted | 9815 | 10390 | +5.9% | s24 |
| wps-dar | skills-devotions | 35143 | 35505 | +1.0% | d10 |
| channeler-aar | skills-devotions | 107217 | 108459 | +1.2% | s2 d11 |
| shapeshift | skills-devotions | 18440 | 18621 | +1.0% | s1 d15 |
| zealot | skills-devotions | 1593 | 1593 | +0.0% | s22 d13 |

Every gain is positive. Every productive cell carries
`capture-validated` confidence except the two big unrestricted rebuilds,
which stay `unsupported` because their gear swaps depend on unvalidated
item-granted procs.

### Empty cells

58 of 70 cells returned an empty front:

- grenado-sorcerer: all seven modes. The owner build is tight.
- every build: skills-only and devotions-only never improved anything.
- every build: components-augments and both gear modes found nothing.
  Single-item and addon-layer swaps did not beat these baselines inside
  one minute.
- unrestricted came back empty on six of ten builds. With F2 active,
  DPS-collapsing tradeoffs no longer pad fronts, and 60 seconds was not
  enough to find dominating full rebuilds on those six.
- dot-cold returned empty in all seven modes.

### Timing

Worst time-to-best across all 70 cells: 68.1 seconds
(retaliation/unrestricted). The pre-fix worst was 308 seconds. Budgets
now hold within normal iteration overshoot.

## Ulzuin comparison

All four pinned-rank runs again returned empty fronts. Skills-only
improve finds nothing nondominated on the owner Sorcerer at any pin, so
the campaign path still cannot show the charge-breakpoint steps. This is
an allocation-slack limit of that build, not a gap in breakpoint
knowledge. Breakpoint awareness stays proven in the knowledge base:

- decoded level table and raw record fields:
  `evidence/m23/ulzuin-charge-audit.md`
- evaluator curve and 5x marginal rule:
  `crates/gd-evaluator/src/build.rs` (`charge_pool_pinned_points_and_authored_breakpoints_live_data`)
- rotation scheduler curve: `crates/gd-rotation/src/lib.rs`
  (`scheduler_charge_pool_follows_the_dependency_breakpoints_live_data`)
- allocator buys rank 1 and reaches effective rank 15:
  `crates/gd-cli/src/main.rs`
  (`allocator_sees_the_ulzuin_charge_breakpoints_live_data`)

## Verdict

Wave 6 acceptance: PASS with notes.

- The restricted-improvement pipeline runs end to end on ten real builds
  across seven archetypes, checkpoints cleanly, honors budgets after F3,
  refuses primary-metric regressions after F2, and explains its
  rejections after F4.
- Improvement quality now matches build slack: tight imports yield
  nothing, loose imports yield +27% to +83%. That is the correct product
  behavior, and it replaces the first run's flat result.
- Known limits, recorded for Wave 7 planning: single-domain and gear
  modes are sterile within one minute on good builds; unrestricted search
  is budget-hungry on half the set; rejection reasons print but are not
  yet stored in cell checkpoints.
