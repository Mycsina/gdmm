# Tanky exploration — the owner's Grenado Sorcerer (2026-08-14)

Question: make the build tankier. Pain: low HP despite high DPS.

## Why the HP is low (provenance, `gdmm why`)

- Flat life 4,560 = base 250 + mastery bars 2,100 (Demolitionist 1,200 +
  Arcanist 900) + chest 780 + ring 220 + devotion stars 610 + components.
- The %life modifier stack is only **32%**: devotion stars 23 (tier1_25b 3,
  tier1_29d 4, tier2_28d 8, tier2_31f 8), head Arcane Diamond 4, feet Mark
  of Mogdrogen 5.
- Total 12,006 model / 12,119 game. The Sorcerer's mastery bars give less
  flat life than tankier class pairs, and the build has almost no %life —
  that is the whole story.

## What the search found (nominal rolls, the honest celestial target)

| Build | dps | life | armor | absorption | DA |
|---|---|---|---|---|---|
| Theirs (warm-start seed) | 83,122 | 12,006 | 1,779 | 78.4% | 2,446 |
| Balanced selection | 94,707 (+14%) | 10,301 (-14%) | - | - | 2,218 |
| min-life 14,000 constraint | 64,968 (-22%) | **14,007 (+16%)** | 2,141 | 86.8% | 2,186 |

The 14k build changes 12 of 14 gear slots (both pistols stay locked) and
drops Ulzuin's Chosen (Grenado goes from 3 charges to 2 — part of the dps
cost). Its %life is actually lower (23%); it reaches 14k via flat life,
%physique gear, and armor.

## Honest verdict

1. The model cannot find a build that keeps their dps AND raises HP
   meaningfully: on the found frontier, +16% HP costs -22% dps. Their
   build sits at the dps-rich end of that frontier — which matches their
   description of the problem.
2. The cheapest HP levers for THEIR build (addon-only, no gear swap):
   flat-life components **Living Armor** (head/shoulders) and **Lodestone**
   (amulet/medal) — the pieces the 14k build uses for the same job — and
   %life from devotion stars if they re-shape the tree.
3. Model caveats (unchanged): survival dims are evaluator-only; the dps
   numbers are nominal at the celestial target (their imported rolls score
   higher); the real test is in-game.

## Tooling notes found during this run

- `--save` is silently ignored under the M18 archive-based `--objective
  balanced` selection (the build had to be recovered from `--archive`).
- The `--objective balanced` scalar mode (life/DA/armor weights) is
  deprecated; `--dps-weight/--survival-weight` are accepted but ignored.
- A seed spec carrying both `devotions` and `devotion_stars` passes the
  search's warm-start path but is rejected by `gdmm build` (strip one).
