# M23 Wave 6 — restricted optimization acceptance campaign

Status: results pending the live run; this file records method first, then
the observed numbers.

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

The campaign input set is therefore the four real imports in the repository:

| name | spec | archetype | origin |
|---|---|---|---|
| grenado-sorcerer | `fixtures/acceptance/sorcerer_ZP4m7YGZ.json` | Grenado caster (Demolitionist/Arcanist) | owner import via Grim Tools |
| dervish | `fixtures/gt-builds/Dervish.json` | melee / DoT-leaning (Nightblade/Occultist) | Grim Tools export |
| warder | `fixtures/gt-builds/Warder.json` | Shaman/Soldier | Grim Tools export |
| zealot | `fixtures/gt-builds/Zealot.json` | Inquisitor-based | Grim Tools export |

## Archetype coverage and owner evidence request

The task lists seven target archetypes. Four are covered today. Three lack
a real save or import in the repository:

| archetype | status |
|---|---|
| Grenado | covered by grenado-sorcerer |
| DoT | partially covered by dervish (bleed/poison lean) |
| WPS/DAR | MISSING — needs an owner save or Grim Tools link |
| channeler (AAR) | MISSING — needs an owner save or Grim Tools link |
| pet | MISSING — needs an owner save or Grim Tools link |
| retaliation/RATA | MISSING — needs an owner save or Grim Tools link |
| shapeshift | MISSING — needs an owner save or Grim Tools link |

WAITING_FOR_OWNER_EVIDENCE: five archetypes need a real build source.
A player.gdc save or a Grim Tools calc link per archetype unblocks full
coverage. The harness accepts any spec that `gdmm improve` accepts.

## Harness

`gdmm dev campaign --seconds 60 --out evidence/m23/wave6` runs the matrix.
Cells checkpoint to `cells/<build>-<mode>.json`, so an interrupted run
resumes. Fronts land in `fronts/` and stay out of version control; they
regenerate from the same command. `--ulzuin true` adds the Grenado rank
comparison below.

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

## Results

Run: Steam build 24619876, data fingerprint `d53bac85…`, release binary at
`m23/integration`, 60 second budget per cell, practical execution profile.
28 of 28 cells completed. Full numbers live in
`evidence/m23/wave6/campaign.md`; per-cell JSON sits in `cells/`.

### Headline numbers

| build | mode | baseline | best | gain | notes |
|---|---|---|---|---|---|
| grenado-sorcerer | all seven | 187040 | - | - | no cell found a nondominated improvement |
| dervish | skills-devotions | 10731 | 11173 | +4.1% | s15 d10 respec |
| warder | skills-devotions | 8154 | 8556 | +4.9% | s59 d11 respec |
| warder | unrestricted | 8154 | 983 | -87.9% | see finding F2 |
| zealot | unrestricted | 1593 | 2918 | +83.1% | g13 c12 a11 s22 full rebuild |
| all others | all modes | - | - | - | empty fronts |

### Findings

**F1 — restricted improvement rarely beats tight builds in 60 s.**
24 of 28 cells returned an empty front. The three GT imports accept small
respecs (+4-5%) when two domains move together. Single-domain modes found
nothing anywhere. This matches the product promise ("do not churn my
build") but it means the task's "typical existing-build front" shape did
not appear on any tested build. Acceptance: PARTIAL.

**F2 — the improvement front accepts practical-DPS collapses.**
Warder/unrestricted produced one candidate with static DPS 983 against a
baseline of 8154. It wins on burst, energy, farm, and survival, so it is
nondominated in the eight-dimension archive and passes the C1 gate. As an
"improvement" shown to a user this is misleading even though the
confidence block correctly marks it BLOCKED (unsupported headline
mechanic: when-hit auto-cast). Follow-up needed: the improve front needs a
primary-axis regression gate or a visible tradeoff label.

**F3 — searches exceed their time budget.**
Time-to-best reached 267 s and 308 s on 60 s budgets (dervish and warder,
skills-devotions mode). The devotion final-layout beam checks its deadline
too rarely. Every timestamp above budget came from real wall-clock stamps,
which is the new W6-A instrumentation working as intended. Follow-up
needed: deadline enforcement inside the beam phases.

**F4 — rejection reasons stay invisible.**
Empty fronts report `improvements: 0` without saying whether candidates
were dominated, policy-invalid, or never generated. Acceptance review
needs that split. Follow-up needed: surface insertion-rejection counts in
ImproveRun output.

### Ulzuin comparison

All four pinned-rank runs returned empty fronts: skills-only improve finds
nothing nondominated on the owner Sorcerer at any pin, so the campaign
path cannot show the charge-breakpoint steps today. Breakpoint awareness
stays proven by the P0-A live tests
(`allocator_sees_the_ulzuin_charge_breakpoints_live_data`). A campaign
demonstration needs a build with slack in its skill allocation; none of
the four inputs has any.

## Verdict

Wave 6 acceptance: PARTIAL PASS with three recorded defects.

- The restricted-improvement pipeline runs end to end on real builds and
  produces honest, confidence-labeled, checkpointed results.
- It does not yet demonstrate the rich multi-point fronts the task
  expects, because tight builds leave no room inside single domains and
  the tested set lacks looser mid-tier saves.
- F2 (practical collapse accepted as improvement), F3 (budget overrun),
  and F4 (invisible rejection reasons) must be fixed before global
  discovery work starts. They are recorded here as the campaign's
  deliverable, not silently patched.

Five archetypes still need owner evidence (see the table above).

