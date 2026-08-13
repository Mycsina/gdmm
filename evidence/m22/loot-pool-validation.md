# M22 loot-pool validation — pooled search vs the owner's build

Date: 2026-08-13. Branch: `m22/loot-pool` (worktree
`/private/tmp/gdmm-m22-loot-pool`, baseline fb70fe4). Companion files:
`loot-goals.md` (the farm list), `gdia-format.md` +
`gdia-inventory-summary.md` (the GDIA stash evidence).

Scope: the loot-aware search — `scripts/gdia-export.py` (A) plus the
`search --item-pool` restriction (B). Validation 2 asks: can the search,
restricted to the owner's GDIA stash, beat the owner's current gearset
with skills/devotions/attributes frozen?

## 1. Exporter

`python3 scripts/gdia-export.py "<userdata.db>" /tmp/gdia-pool.json`
(read-only; Python sqlite3 `mode=ro` because the macOS `/usr/bin/sqlite3`
cannot open the WAL database, see `gdia-format.md` §6). Self-test on a
synthetic DB: `python3 scripts/test-gdia-export.py` (1 test, OK).

Live run of 2026-08-13:

| Measure | Evidence doc | Exporter |
|---|---|---|
| Stash rows (`PlayerItem`) | 4,033 | 4,033 |
| Distinct base records | 1,427 | 1,422 entries + 5 skipped |
| Skipped unresolved in IA's index | 5 (`c301`/`c303`) | 5 (same ids) |
| Items with component | 55 | 44 distinct bases |
| Items with augment | 0 | 0 |
| Items with affixes | 664 | 312 distinct bases |
| Duplicate rows merged | (up to 9 copies) | 2,606 |

All 1,422 exported base records resolve in gdmm's ARZ (`--item-pool`
reports "0 dropped" — gdmm's ARZ build covers everything IA's index
knows). One entry per distinct base record:
`{record_path, name, level, prefixes, suffixes, has_component,
has_augment, copies, gdia_ids, seeds}`; copies are merged, affix lists
are distinct-sorted, level is the max IA-computed level across the
copies.

## 2. --item-pool mechanics

- Flag: `search ... --item-pool <pool.json>`. The JSON is the exporter
  schema (or a bare entry array; `record_path` per entry).
- Resolution: every entry's `record_path` resolves against the game item
  database; unknown paths are reported and dropped. Zero resolved
  records, an unparseable file, or a missing `items` array is a hard
  error (fail closed — an empty restriction silently means "search the
  whole game database").
- Restriction: the per-slot gear candidate pools (`build_pools`) filter
  `by_slot` to the owned paths. Everything downstream consumes the
  filtered pools: the gear beam's prefilter (whose exemptions — set
  members, conversions, main-skill +skill items — now apply among owned
  items only), the joint attrs+gear oracle, and the ALNS gear repair.
  `set_repair` additionally skips non-owned set members (the leak the
  smoke test caught: unowned `upgraded/` set pieces crept in through
  set completion). Components, augments, and affix rolls stay
  unrestricted (craftable/farmable — the documented choice).
- Locks: `validate_locks` intersects each `--lock-item` fragment's match
  set with the owned records; a lock whose matches all lie outside the
  stash fails closed with an explicit error.
- `--init-build` warm starts are starting points, not candidates: gear
  they carry that lies outside the pool gets a loud warning and stays
  until a gear mutation replaces it.
- `force_equip_locks` (the M21g init) is unchanged — owned by the
  lock-tier task.

## 3. Baseline (the owner's build)

`/tmp/opt-sorc.json` (the optimize-mode agent's import of
`fixtures/import/sorcerer_v11_fixture.gdc`, `main_skill`
`records/skills/playerclass02/grenado1.dbr`), evaluated with
`gdmm build --roll-mode imported`:

- **DPS 248,773** at the default target (the M22 headline; nominal mode:
  207,908).
- At the search target (ultimate, DA 3000, armor 4000, absorption 100,
  resists 60): **nominal 73,485, imported 87,853**. The owner's build
  leans on PTH; at DA 3000 its dps collapses.

## 4. Pooled search

```
gdmm search demolitionist arcanist --skill grenado --objective dps \
  --seconds 300 --init-budget 60 --search-mode alns --difficulty ultimate \
  --enemy-da 3000 --enemy-armor 4000 --enemy-absorption 100 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 \
  --item-pool /tmp/gdia-pool.json --seed 1308 --save /tmp/pool-best.json
```

Result: **objective DPS 135,890**, 712,161 evals, 26 ALNS iterations.
The saved gearset is 12 slots, **12/12 owned base records** (verified by
`scripts/pool-gear-diff.py`): Mythical Ulzuin's Flamespreader (2H gun),
Empowered Herald's Mask/Jacket (2pc Herald), Mythical Alchemist's
Mantle, Mythical Quickdraw Gloves, Mythical Legplates of Valor,
Mythical Crimson Lotus, Mythical Stonetreaders, Vilgazor's Heart,
Kymon's Badge, 2x Mythical Invoker's Burning Hand — no offhand, no
relic. Allocation is free (attributes 500/1297/600 sheet).

## 5. Hybrid comparison (approach chosen and why)

The optimize-mode agent owns the phase-freezing code on the shared
search files; instead of touching it, the pooled search runs freely and
the saved best is then **patched**: its `classes/mastery/attributes/
skills/devotion_stars/devotion_points_spent` blocks are replaced with
the owner's from `/tmp/opt-sorc.json` (gear kept; the search spec's
`devotions` constellation list is dropped because the build evaluator
rejects `devotions` + `devotion_stars` together).
`scripts/patch-hybrid.py` does the patch; `gdmm build` evaluates the
hybrid. Both sides of the comparison are evaluated at the same roll
mode (nominal) and the same target (the search spec's), so the delta is
pure gear:

| Build | DPS at search target | vs owner nominal |
|---|---|---|
| Owner (baseline, nominal) | 73,485 | — |
| Owner (baseline, imported) | 87,853 | +19.5% |
| Pooled best, search allocations | 135,890 | — |
| **Pooled hybrid (owner allocation, searched gear)** | **76,294** | **+3.8%** |

Two extra experiments (same command + `--init-build`, still pooled):

- Warm start from the owner's build (`/tmp/owner-init.json`): the search
  kept the owner's gear and allocation — **73,485, zero gear swaps** in
  300 s (the only drift is +15 skill points on grenado1, dps-neutral).
  At the frozen allocation the search found no pooled gearset better
  than the owner's own gear.
- Warm start from the hybrid: no improvement either (the run stalled in
  the farmability repair operator, 15 iterations, no new best).

So the hybrid's +3.8% comes from gear the search found while the
allocation was free; re-anchoring the search at the owner's allocation
did not rediscover it in the same budget — the frozen-allocation
neighborhood is much harder for the ALNS roulette to reach, and the
budget-heavy repair operators (farmability 119 s/use) crowd it out.

Caveats (reported, not hidden):

- The owner's equipped items are NOT in the GDIA stash (13/14 slots) —
  the stash holds loot, the save holds the equipped set. The pooled
  comparison is therefore hybrid-vs-owner, both at the owner's
  allocation.
- At imported rolls the owner's own gear wins (87,853 vs 76,294): the
  pooled search runs nominal and cannot exploit the stash copies' exact
  rolls, even though the exporter ships every copy's seeds. Exact-roll
  pooled evaluation is the obvious follow-up.
- The hybrid's jewelry carries rare affixes the search rolled freely
  (farmable by design; the stash's own affix rolls are listed in the
  pool but not consumed).

## 6. Gear changes (owner vs pooled hybrid)

| Slot | Owner | Hybrid |
|---|---|---|
| Main Hand | dual 1H guns (d009/d008 upgraded) | Mythical Ulzuin's Flamespreader (2H) |
| Off Hand | 1H gun | (none) |
| Head | c211_head | Empowered Herald's Mask |
| Chest | d107_torso | Empowered Herald's Jacket |
| Shoulders | d019 upgraded | Mythical Alchemist's Mantle |
| Hands | d110_hands | Mythical Quickdraw Gloves |
| Legs | d012 upgraded | Mythical Legplates of Valor |
| Feet | d110_feet | Mythical Stonetreaders |
| Waist | d010_waist | Mythical Crimson Lotus |
| Amulet | a08_necklace02 + real affixes | Vilgazor's Heart + rolled affixes |
| Medal | Kymon's Badge + real affixes | Kymon's Badge (other variant) + rolled affixes |
| Rings | a006_ring03 / d115_ring | 2x Mythical Invoker's Burning Hand |
| Relic | d008_relic | (none) |

## 7. Farm list

`loot-goals.md`: the unconstrained best (objective DPS 187,364) wants
11 base items the stash does not hold — Adversary (2H gun), Dawnshard
Gaze, Miss Gazer Man, Coven Lifebinder Mantle, Tinker's Ingenuity,
Obsidian Stompers, Vilgazor's Heart (other variant), Kymon's Badge
(other variant), 2x Solael Stormfire Seal, Iskandra's Balance. The pool
restriction costs the unconstrained best 27.5% (187,364 → 135,890).

## 8. Wall time

Model load 2.2 s (store cache hit); pooled search 300.0 s + save;
unconstrained 300.0 s; warm-start 300.0 s; hybrid iteration 300.0 s;
each `gdmm build` ~2 s; exporter ~1 s.

## 9. Surprises / open questions

- The set-completion repair equips set members straight from the set
  records, bypassing the candidate pools — the first pooled smoke leaked
  3 unowned `upgraded/` set pieces that way; fixed by filtering
  `set_repair` on the pool.
- Concurrent agents share `CARGO_TARGET_DIR` (mandated) and their
  in-flight crate edits intermittently poisoned my builds (stale rmetas
  linked, the release binary clobbered). Worked around with a private
  target dir for development; the mandated gates were re-run on the
  shared dir at the end (fmt/clippy/nextest/doc all green).
- Open questions: (1) consume the pool's per-copy seeds so pooled
  searches can evaluate at imported rolls; (2) pool multiplicity
  (copies) as search weight; (3) whether the frozen-allocation pooled
  search deserves a dedicated repair operator (the warm-start run found
  nothing in 300 s while the free search's gear hybridizes to +3.8%).
