# M22 optimize-mode validation

`gdmm optimize <SPEC.json>` — the "optimize my current build" mode: load a
spec, fix its gear, skills, devotions, and attributes exactly, and search
only the changeable addon layer (per-slot components, augments, and the
relic completion bonus). The loot problem does not apply — gear stays the
user's — and the search space is small.

## Run

Setup (owner's Sorcerer, imported save):

```sh
gdmm import-save fixtures/import/sorcerer_v11_fixture.gdc --output /tmp/opt-sorc.json
# main_skill patched to records/skills/playerclass02/grenado1.dbr (python3)
gdmm optimize /tmp/opt-sorc.json \
  --enemy-da 3000 --enemy-armor 4000 --enemy-absorption 100 \
  --enemy-resists 60,60,60,60,60,60,60,60,60,60 \
  --seconds 60 --save /tmp/opt-sorc-optimized.json
```

The target is the showcase's honest celestial target (ultimate, enemy DA
3000, armor 4000, absorption 100, resists 60 x10). Roll mode defaults to
`imported` when the spec carries roll seeds (14 slots reconstructed) — the
mode evaluates the fixed gear at the user's exact in-game stat rolls, and
the report names the mode it used.

The saved spec: `evidence/m22/optimize-mode-owner-spec.json` (the input spec
with the addon changes applied — skills, gear, devotions, and roll seeds
preserved verbatim).

## Results

| Metric | Before (spec as imported) | After |
|---|---|---|
| DPS (showcase target, imported rolls) | 87,853 | 119,067 (+31,214, +35.5%) |
| Constraint violations | 0 | 0 |
| build_viable | true | true |
| Effective resists | all >= 80 | Fire 89, Cold 95, Lightning 83, Poison 89, Pierce 92, Aether 94, Chaos 138, Vitality 90, Bleeding 81 |

Wall time: 18.0 s (model load ~5 s, search ~13 s; the 60 s budget was far
more than needed). Evaluations: 87,932.

### Per-slot change list (this run)

| Slot | Kind | Before | After | dps delta |
|---|---|---|---|---|
| Head | augment | Outcast's Skyguard Powder | Armor | +0 |
| Head | component | Prismatic Diamond | Bladed Plating | +699 |
| Shoulders | augment | Outcast's Skyguard Powder | Armor | +0 |
| Shoulders | component | Silk Swatch | Living Armor | +622 |
| Chest | augment | (none) | Outcast's Skyguard Powder | +0 |
| Chest | component | Sacred Plating | Chains of Oleron | +2,116 |
| Hands | augment | (none) | Kymon's Blessing | +0 |
| Hands | component | Molten Skin | Spellwoven Threads | +1,271 |
| Legs | augment | (none) | Armor | +0 |
| Legs | component | Silk Swatch | Bladed Plating | +699 |
| Waist | augment | Outcast's Skyguard Powder | Outcast's Elemental Scales | +0 |
| Waist | component | Molten Skin | Bladed Plating | +699 |
| Feet | augment | (none) | Outcast's Skyguard Powder | +0 |
| Feet | component | Mark of Mogdrogen | Bladed Plating | +699 |
| Amulet | augment | Slith Venom | Accessory | +1,416 |
| Amulet | component | Soul Shard | Tainted Heart | +938 |
| Ring 2 | augment | Slith Venom | Accessory | +1,416 |
| Ring 2 | component | (none) | Bloodied Crystal | +0 |
| Main Hand | augment | Weapons | Oleron's Fervor | +5,511 |
| Main Hand | component | Seal of Resonance | Seal of Corruption | +373 |
| Off Hand | augment | Weapons | Oleron's Fervor | +5,511 |

Deltas are marginals measured in the final context (the final build with
that one change reverted). The +0-dps augment swaps are not noise: they cut
resistance overcap waste (the search rank discounts overcap beyond the
configured ceiling), which is why the effective resists settle just above
the 80% floor.

No relic-bonus change in this run; earlier runs swapped the completion leaf
(ademo_18a -> ademo_13a) at +0 dps. Gear items, skills (27), devotions
(55), and attributes are untouched by construction and verified unchanged.

## Context numbers

- `gdmm build /tmp/opt-sorc.json --roll-mode nominal` (default target):
  207,908 dps — exactly the showcase's published baseline.
- `gdmm build /tmp/opt-sorc.json --roll-mode imported` (default target):
  248,773 dps — the owner's real rolls are ~20% better than nominal.
- The optimize baseline (87,853) is the same build at the showcase target
  (enemy DA 3000, 60% resists, armor 4000): the target, not the mode,
  explains the drop from 248k.
- The optimized spec at the default target, imported rolls: 294,952 dps
  (+18.6% vs the pre-optimize 248,773).

## Honest observations

1. Run-to-run spread: repeated 60 s runs converge to different local optima
   (after-dps observed 116,544 / 119,067 / 119,231 / 122,069 / 122,748;
   +33-40%). Round 1 is byte-identical across processes; divergence appears
   in later descent rounds through rank-tie cascades. The evaluator is
   deterministic per process (`gdmm build` repeated runs are identical), so
   the noise source is the fold's float-summation order over
   randomly-ordered HashMaps (a pre-existing engine property, last-ulp
   differences flipping `rank > rank` comparisons). Feasibility and the
   headline magnitude are stable across runs.
2. Design flaw found and fixed during validation: the first version applied
   all per-slot picks jointly (each scanned against the original build),
   and the joint application could break constraints (baseline 0 violations
   -> final 2 violations, e.g. Vitality 58%, Bleeding 36%). The mode is now
   a coordinate descent: every pick is applied only on a strict rank
   improvement, and feasibility outranks dps, so the build stays at least
   as legal as the spec at every step (0 -> 0 violations in every run).
3. No downgrade accepted: the acceptance rule is strict rank improvement;
   "leave the slot empty" is a candidate the scan already considers.
4. `GDMM_DEBUG=1` runs are slow (per-eval eprintln) and can reach the
   descent deadline before round 1 finishes — the report then shows no
   changes. Cosmetic; the normal path converges in ~2-10 rounds well within
   the budget.

## Verification

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets --all-features`: 0 errors; only pre-existing
  gd-model warnings (rollcorpus/build_spec — untouched files).
- `cargo nextest run --release`: 563 passed, 49 skipped (heavy markers).
- `cargo nextest run --release --profile full`: see commit message / run
  log.
- `cargo test --doc --workspace`: 0 doc tests, ok.

New tests: three gd-search unit tests (exact-equip init fixes every spec
slot and mutation guards skip them; the optimize run upgrades the addon
layer and freezes the build; unresolvable spec gear is reported and left
unequipped), a gd-cli CLI-parse test, a clap help smoke test, and a
live-data integration test (imports the owner save, optimizes it, asserts
every gear path unchanged and the saved spec parses).

Note on dev-mode live-data tests: the installed game data has drifted past
the pinned fingerprint (unknown `armorClassification` fields on npcgear
records), so the dev-build audit fails live-data tests — this is
pre-existing on fb70fe4 (verified on the pristine main repo) and does not
affect the release-mode gates above.
