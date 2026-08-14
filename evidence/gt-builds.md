# GrimTools build conversion (M21f differential instances)

Converted three GrimTools calc builds to gdmm build specs. Each spec is a
controlled input for the M21f differential test: the same loadout is rebuilt
in-game (GD 1.3.0.6, steam-build-24619876) and the evaluator's numbers are
compared against live tooltips.

## Pipeline

- `scripts/gt-builds-convert.py`: GT ID -> local record mapping and spec
  generation. Parses the GrimTools item db (`itemdb.js`) and the calc skill
  data (`calc.js`) with node, then resolves the GT name tags to local records
  via the new `gdmm map-tags` command (one store load, candidate dump with
  full field sets). Candidates are picked by exact stat match against the GT
  entry (tolerance 0.5); ties and gaps are reported, never fabricated.
- `gdmm map-tags` (new gd-cli subcommand, main.rs): maps tags to candidate
  records (itemNameTag / affixNameTag / lootRandomizerName / skillName /
  skillDisplayName / description / itemNameOnly) and runs stat-field queries.
- Raw GT build exports: `evidence/gt-raw/{Zealot,Dervish,Warder}.json`
  (the page's `window['buildInfo']` blob, plus `gt_url` provenance).
- Full `gdmm build` outputs: `evidence/gt-evals/{name}.txt`.

## Builds

### Zealot (https://www.grimtools.com/calc/ZrGERj0N)
- classes 09+10 (Oathkeeper + Mystic), level 100, GD 1.3.0.6
- spec: `fixtures/gt-builds/Zealot.json`
- main_skill: `records/skills/default/defaultweaponattack.dbr` (quickbar
  mouse1 = GT sk1350, the default attack)
- mapping: all 14 GT equipment slots mapped; 18/19 skills mapped
- headline: DPS 5,698 (default attack, 1.739/s), life 11,933, energy
  2,308 available, 0/s sustained cost, resists_ok: true, skill pts 228,
  devotion pts 0
- unmapped: skill sk2633 (12 pts, Celestial Wrath — pet sub-skill, not a
  class-tree skill in gdmm's model)

### Dervish (https://www.grimtools.com/calc/VLJ3gzdN)
- classes 03+10 (Occultist + Mystic), level 100
- spec: `fixtures/gt-builds/Dervish.json`
- main_skill: default weapon attack (same binding)
- mapping: 14/14 slots mapped (12 fully, 2 with item only — the amulet's
  unique affixes are unmappable, see gaps); 19/21 skills mapped
- headline: DPS 13,469, life 14,996, energy 3,817 available, resists_ok:
  false (Fire 49% / Lightning 49% / Pierce 19% uncapped), skill pts 235
- unmapped: skills sk1206 (11), sk1205 (3) (Raven sub-skills); amulet
  prefix pre11262 + suffix suf11286 (unique affixes)

### Warder (https://www.grimtools.com/calc/NnMa5OdZ)
- classes 03+10 (Occultist + Mystic), level 100
- spec: `fixtures/gt-builds/Warder.json`
- main_skill: default weapon attack (same binding)
- mapping: 13/14 slots (Off Hand dropped, see gaps); 19/25 skills mapped
- headline: DPS 26,615 total (24,566 of it pet damage from the hellhound),
  player-only 2,049, life 11,560, energy 2,026 available, resists_ok: false
  (Pierce 3% / Fire 23% / Lightning 23% uncapped), skill pts 191
- unmapped: skills sk1201/02/03/05/06/07 (59 pts, hellhound + raven
  sub-skills)

## Mapping gaps (reported, not fabricated)

1. **Pet sub-skills are not class-tree skills** (Zealot sk2633; Dervish
   sk1205/1206; Warder sk1201-1203/1205-1207). The game's own
   `_classtree_classNN.dbr` records do not list the pet sub-skills (Raven's
   heal/storm spirit, Hellhound's breathe fire/hellfire aura, the Celestial
   Guardian's Celestial Wrath), so gdmm cannot spend points there. The GT
   allocations were dropped from the specs (points become unspent).
2. **Unique affixes** (Dervish amulet pre11262, suf11286): resolved to
   `prefixunique/d101_conduiteldritchsecrets_03h.dbr` and
   `suffixunique/d101_conduitofeldritchwhispers_01c.dbr` by stats + skill
   modifier chain, but gdmm's affix pools only index `/prefix/`, `/suffix/`,
   `/lootaffixes/ascended/` and `/completionrelics/`, so the slots stay
   empty.
3. **Dual-wield (Zealot and Warder Off Hands dropped)**: both builds equip
   two Gruldir's Blazing Cleavers. gdmm's validator (TwoHandWithOffhand)
   requires a set-tier dual-wield grant; neither build has a set. The GT
   calc does not enforce the game's dual-wield rule. Whether the Mystic's
   dual-wield passive (playerclass10/passive01, dualWieldOnly=1) grants it
   in-game is an open question the differential test can settle — if it
   does, the offhands should be restored.
4. **Relic bonus bta370 (Dervish)**: two table members grant the same
   skills (+1 wpattack02, +1 Amatok's Pact); stats and granted-skill tags
   both match, so the first (ashifter_20a) was chosen; the choice is
   evaluation-neutral.
5. **GT skill points are not gdmm skill points**: GT accounts mastery
   separately from class skills. The spec's totals reconcile exactly with
   GT's own accounting (allocated + mastery + unspent = 250) after
   excluding the granted shapeshift abilities (sk3646/47/48/49, which the
   game levels automatically and gdmm does not model).

## Skill point reconciliation (per build)

- Zealot: 128 spec + 100 mastery + 10 GT unspent = 238 (12 pts excluded for
  sk2633)
- Dervish: 143 spec + 92 mastery + 1 GT unspent = 236 (14 pts excluded)
- Warder: 116 spec + 75 mastery + 0 GT unspent = 191 (59 pts excluded)

All under the 250 budget. Excluded points are the gaps above, minus the
granted shapeshift abilities which cost nothing.

## Verification

- `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features`
  (only the known pre-existing gd-search warning), `cargo nextest run
  --release`, `cargo test --doc --workspace`: all green.
- All three `gdmm build` runs complete successfully (exit 0).
