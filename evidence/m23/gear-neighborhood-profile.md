# Gear-neighborhood profile

Date: 2026-08-27

Branch: `product/gear-neighborhood-profile`

Source commit: `83c00f04fd857fdfe05a49a69ad93b0146a52113`

This report contains diagnosis and design only. It makes no production code
change.

## Scope

The profile answers this question:

> Why does the existing one-item and two-item gear search fail to give useful
> gear advice?

The Grenado Sorcerer is the owner build. The main skill is:

`records/skills/playerclass02/grenado1.dbr`

The game data is Steam build `24619876`.

The current owner save has this SHA-256:

`60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952`

The GDIA database has this SHA-256:

`3f4a389a3ff6de321de3b4fa3d48f910c40a52a7c1a78ea607998b926f9acc0a`

Both source files were read only.

## Findings

### The historical empty result is stale on this commit

The checked-in historical gear campaign records an empty result for the old acceptance
fixture at a 60-second budget:

| Input | Result |
|---|---:|
| old Grenado fixture, gear-1 | no candidate, baseline 187040.27 |
| old Grenado fixture, gear-2 | no candidate, baseline 187040.27 |

Source: `evidence/m23/wave6/cells/grenado-sorcerer-gear-1.json` and
`evidence/m23/wave6/cells/grenado-sorcerer-gear-2.json`.

The later `4f8063a` change replaced the full gear beam in subsystem mode with
a round-robin one-slot repair. On the current commit, the same campaign
command found candidates:

```text
target/release/gd-cli dev campaign --seconds 5 \
  --builds grenado-sorcerer --modes gear-1,gear-2 \
  --ulzuin false --out /tmp/gdmm-gear-profile2
```

| Mode | Baseline | Best | Gain | Gear changes | Evaluations |
|---|---:|---:|---:|---:|---:|
| gear-1 | 188002.52 | 216120.02 | +28117.50 (+15.0%) | 1 | 1040 |
| gear-2 | 188002.52 | 224036.31 | +36033.80 (+19.2%) | 2 | 1241 |

The direct `improve` run also found a deterministic one-item result in three
repeated five-second runs:

```text
target/release/gd-cli improve /tmp/sorcerer-gear1.json \
  --only gear --seconds 5 --front /tmp/direct-front.json
```

Result: `Head c211_head -> d006_head`, practical DPS `188002.516 ->
216120.016`, one gear base change.

Therefore the old empty cell is a regression fixture for the pre-
`4f8063a` behavior. It is not a current acceptance result. The old fixture
must remain a semantic regression input, but its expected value can change
only through a reviewed semantic record.

### The current path is still not a gear-advice solver

`gdmm improve --only gear` dispatches to ALNS. The selected repair is
`gear_swap_repair` in `crates/gd-search/src/search.rs`.

The repair has these properties:

1. It selects one slot from the fixed `SLOTS` array per repair call.
2. It advances a round-robin cursor, including empty and fixed slots.
3. It evaluates the intact incumbent once.
4. It scans the selected slot's raw game-data pool.
5. It checks policy, requirements, and loadout legality.
6. It evaluates the surviving candidates and keeps only a strict rank gain.
7. It does not carry an ownership record, physical item identity, affixes,
   or GDIA rolls.
8. The two-item result is reached by later ALNS mutations. It is not an
   explicit pair enumeration.

This explains the time sensitivity. In a debug run at five seconds, the
current path completed seven ALNS iterations and 47 evaluations and returned
no improvement. A no-debug run found one result. At 20 seconds, the debug
run completed seven iterations and 211 evaluations and returned no result.
The debug numbers are diagnostic only because output changes the deadline
race. They show that the path can spend most of its budget in one selected
slot scan and reach few slots.

The current search also does not report per-item rejection stages. The
improve rejection counters report final archive outcomes such as dominated,
policy, and baseline-cell candidates. They do not report how many candidates
failed slot matching, ownership, requirements, loadout legality, or the
scoring stage.

### GDIA currently loses physical identity at the search boundary

The live GDIA query produced:

| Measure | Value |
|---|---:|
| `PlayerItem` rows | 4033 |
| unresolved in GDIA's own index | 5 |
| resolved rows | 4028 |
| distinct base records exported | 1422 |
| merged duplicate rows | 2606 |
| multi-copy base groups | 746 |
| duplicate groups with more than one seed | 623 |
| entries with a component | 44 |
| entries with an affix | 312 |
| entries with an augment | 0 |

Command:

```text
python3 scripts/gdia-export.py \
  "$GDIA_DB" /tmp/gdia-full-profiler.json
```

The exporter keeps `gdia_ids` and a set of `seeds` in its JSON output, but
`gd_search::item_pool::resolve_pool` reads only `record_path` and converts
the result to `HashSet<String>`. The search therefore cannot distinguish two
physical copies of one base. It cannot select the copy with the better seed,
affix, component, or augment.

The current `swap` command has the same loss at evaluation time. It resolves
one candidate per base path, removes the candidate slot's prefix and suffix,
and evaluates the base at nominal values. Every reported alternative carries
the note `base-record only; owned affixes/rolls not modeled`.

### Measured single-slot scan

The full GDIA pool was scanned against the old acceptance Sorcerer:

```text
target/release/gd-cli swap fixtures/acceptance/sorcerer_ZP4m7YGZ.json \
  --stash /tmp/gdia-full-profiler.json --top 5 \
  --save /tmp/gdia-swap-report.json
```

The run took 12.32 seconds wall time, including model load, and performed
1187 full evaluations. The scan resolved all 1422 exported base paths.

| Slot | Candidate evaluations | Loadout rejects | Upgrade |
|---|---:|---:|---|
| Head | 93 | 0 | no |
| Shoulders | 81 | 0 | yes, +6072 |
| Chest | 111 | 0 | no |
| Hands | 77 | 0 | no |
| Legs | 65 | 0 | no |
| Waist | 67 | 0 | no |
| Feet | 63 | 0 | no |
| Amulet | 82 | 0 | yes, +15267 |
| Medal | 85 | 0 | no |
| Ring 1 | 80 | 0 | yes, +7010 |
| Ring 2 | 80 | 0 | yes, +2180 |
| Main Hand | 65 | 379 | no |
| Off Hand | 238 | 219 | no |
| Relic | 0 | 0 | no |

The 598 weapon rejects all had the same reason: `illegal loadout
(two-handed/off-hand or dual-wield rules)`. The GDIA snapshot contained no
relic candidates under the current record mapping.

The singles prove that the local question has useful answers. The current
ALNS path does not provide the same deterministic, ownership-aware answer.

### Measured pair scan and pair limitation

The pair run was:

```text
target/release/gd-cli swap fixtures/acceptance/sorcerer_ZP4m7YGZ.json \
  --stash /tmp/gdia-full-profiler.json --pairs --pair-top 6 \
  --max-evals 20000 --top 3 --save /tmp/gdia-swap-pairs.json
```

Four slots improved singly. The pair pass therefore formed `6 * 6` seeds
for each of the six unordered slot pairs: 216 combinations. Six were skipped
because both ring lists used the same base path. The best pair was:

```text
Amulet Thread of Mortality × Ring 1 Glyph of Kelphat'Zoth
Δ practical DPS: +22627
```

The pair pass was not capped. It evaluates only the top `pair_top` entries
from slots that already improved singly. It can miss a pair where neither
single swap beats the baseline but the interaction does. It also treats the
same base path as unusable in both slots, even when GDIA has two physical
copies. This is a correctness issue for owned-only pair search.

## Save and inventory evidence

The fixed current save is a v11-layout save:

| Field | Value |
|---|---:|
| file size | 51990 bytes |
| header | v2 |
| expansion | 7 |
| archive | v8 |
| inventory block | v11 |
| stash block | v11 |
| equipment slots imported | 14 |

The current save's block 3 contains six inventory bags with item counts
`32 + 17 + 17 + 1 + 0 + 0 = 67`. Block 4 contains two personal-stash tabs
with `8 + 1 = 9` items.

`crates/gd-model/src/save.rs` reads every stash item to advance the stream,
then discards it. It also reads inventory-bag items and discards them. The
importer emits only the 12 equipment slots and the primary weapon pair.

This is the direct blocker for the requested union of in-game stash and GDIA
stash. The nine personal-stash items and 67 inventory items cannot enter an
owned-item candidate pool today.

The shared in-game stash is stored outside `player.gdc`. The CrossOver cloud
save contains these transfer files:

| file | size | modified | SHA-256 |
|---|---:|---|---|
| `transfer.gst` | 7,840 | 2026-08-01 18:25:31 +0100 | `d1eec867db0b015a0ef4bba58c6c8e27a0b6e94b0805bf06544d133e40856e98` |
| `transfer.dst` | 14,675 | 2026-07-23 15:28:24 +0100 | `d4ab31f3fe752ef25b34b583c8f4b83e6ab39624254d47dbdd146a941557dc0f` |
| `transfer.cst` | 61 | 2020-05-11 10:11:59 +0100 | `dc282fa3e3cf29ad8fa41b30184533bfb9759ac8b7f8dda0555e5884b7b90f26` |

The repository does not parse these files. Their file types can represent
different game modes or expansion states. The implementation must identify
the applicable formats from their headers and contents. It must not select a
file from its modification time or extension alone.

The owned inventory is the union of equipped items, character bags, the
personal stash, the applicable shared transfer stashes, and GDIA. Each item
keeps its source identity. The resolver must not merge items from different
sources only because their base records match.

## Root causes

The empty or weak result has five separate causes:

1. **Search shape.** ALNS is a whole-build stochastic controller. A one-slot
   question needs deterministic local enumeration.
2. **Reachability.** The round-robin cursor spends calls on 14 slot positions,
   and a selected raw pool can consume the deadline before other slots run.
3. **Ownership data.** `item_pool` is a set of base paths. It is not a set of
   owned physical instances.
4. **Roll data.** `swap` drops owned prefixes, suffixes, components, augments,
   and seeds. `improve` uses the baseline's imported rolls only for unchanged
   slots. A changed base slot gets nominal values.
5. **Pair completeness.** The current pair pass is seeded only by singly
   improving top-K candidates. It is not complete for pair interactions.

The game legality checks are not the main defect. The measured swap run
applied loadout legality and requirements correctly, and it reported the
weapon rejection reason. The missing data identity and neighborhood contract
are the main product gaps.

## Proposed one-slot solver contract

The solver should be a deterministic local solver. It must not use ALNS.

### Inputs

```text
OneSlotRequest {
    baseline: Build,
    inventory: InventorySnapshot,
    ownership: OwnedOnly | GeneralUpgrade,
    roll_policy: ExactPhysical | Nominal | ConfiguredRoll,
    repair_policy: RepairPolicy,
    scorer: SearchScore,
    slot: Slot,
}
```

For each selected slot, enumerate all candidates that match the slot. Apply
these gates in this order:

1. candidate identity and ownership policy;
2. base and slot compatibility;
3. requirements against the baseline with the slot removed;
4. two-hand and dual-wield loadout legality;
5. the selected repair tier;
6. exact evaluator scoring.

The baseline remains outside the candidate list. Every accepted result must
be legal, better than the baseline under the selected primary metric, and
labelled with its repair tier.

### Repair tiers

The request must carry a maximum tier. The solver must report the first tier
that it uses:

| Tier | Allowed changes |
|---|---|
| 0 | base item or exact physical item state only |
| 1 | component and augment on affected slots |
| 2 | attributes needed for requirements |
| 3 | skill allocation when a `+skill` change needs it |
| 4 | devotion repair only when legality or a material evaluator effect needs it |

Tier 0 must be available as a strict gear-only answer. Higher tiers must not
silently rewrite the entire build. The output must list every secondary
change and the tier that required it.

### Ownership and rolls

`OwnedOnly` enumerates every physical copy. Exact affixes and exact seeds are
part of the candidate identity. Two copies with the same base path remain
different candidates when their IDs or rolls differ.

`GeneralUpgrade` permits every player-usable base item. It does not require
the item to be in GDIA. Roll evaluation follows `roll_policy`. Ownership is
not a legality check in this mode.

## Proposed two-slot solver contract

```text
TwoSlotRequest {
    baseline: Build,
    inventory: InventorySnapshot,
    ownership: OwnedOnly | GeneralUpgrade,
    roll_policy: ExactPhysical | Nominal | ConfiguredRoll,
    repair_policy: RepairPolicy,
    scorer: SearchScore,
    slots: (Slot, Slot),
    pair_budget: PairBudget,
}
```

The solver must enumerate legal pairs of candidates from the two slot pools.
It must not require either candidate to improve alone. In `OwnedOnly` mode,
one physical instance can occur in only one slot. Two distinct physical
copies with the same base path can fill both slots when the game allows it.

The solver may use a deterministic candidate cap for a large general pool,
but it must record the cap and the omitted-candidate rule. Set members,
conversions, main-skill bonuses, requirement-bearing items, and candidates
with materially different rolls must be retained as exemptions from a cheap
pre-score.

Pair output must include both slot changes, physical IDs when available,
repair tier, legality result, exact score, and baseline-relative cost.

## Data-model changes required

Add an ownership sidecar. Do not put physical identity into the structural
build hash.

```text
InventorySnapshot {
    source_fingerprints,
    items: Vec<OwnedItemInstance>,
}

OwnedItemInstance {
    instance_id,
    source: Equipped { save_sha256, slot }
          | SaveStash { save_sha256, tab, index }
          | SaveInventory { save_sha256, bag, index }
          | SharedTransfer { transfer_sha256, file_kind, tab, index }
          | Gdia { db_sha256, gdia_id },
    base_record,
    prefix_record,
    suffix_record,
    modifier_record,
    transmute_record,
    component_record,
    relic_completion_bonus_record,
    augment_record,
    item_seed,
    component_seed,
    augment_seed,
    seed_rerolls,
    affix_rerolls,
    stack_count,
}
```

Required changes:

- Extend the save parser to return inventory-bag and personal-stash items,
  including tab, bag, index, dimensions, and v11 theme metadata.
- Add a read-only transfer-stash parser that identifies supported file
  formats from file contents and preserves tab and item positions.
- Keep the current equipped-build import separate from the ownership
  snapshot.
- Replace the base-path-only pool resolver with a physical-instance resolver.
- Keep `is_player_usable` as the shared base legality predicate.
- Add `OwnershipPolicy` and `RollPolicy` to the solver request.
- Preserve GDIA `Id`, save source coordinates, exact rolls, and duplicate
  rows in reports.
- Keep the structural `Build` and its evaluator hash unchanged. Attach the
  selected physical instance beside the structural candidate.
- Keep current change-cost weights frozen. Make them request-configurable
  later, after the local solver has acceptance data.

## Acceptance tests

### Inventory and identity

1. A synthetic GDIA database with two rows for one base and different seeds
   exports two physical candidates.
2. The current GDIA snapshot reports 4033 rows, 4028 resolved rows, 1422
   distinct bases, and 2606 merged rows before the new exporter behavior.
3. The physical resolver preserves all 623 duplicate base groups that have
   more than one seed.
4. The current save fixture exposes two stash tabs and nine stash items.
5. The current save fixture exposes six inventory bags and 67 bag items.
6. A transfer-stash fixture identifies its format from file contents and
   exposes each physical item with its source file, tab, and position.
7. The inventory union keeps equipped, bag, personal-stash, shared-stash, and
   GDIA instances separate when their base records match.
8. The same base path can fill both ring slots only when two owned physical
   instances exist in `OwnedOnly` mode.
9. `GeneralUpgrade` can use a player-usable base absent from GDIA.

### One-slot behavior

1. A fixture with one known stronger replacement returns that replacement at
   Tier 0.
2. A fixture where the base is legal but its current component is not optimal
   returns the Tier 1 result and reports the component change.
3. A requirement-bearing replacement returns Tier 2 only when the attribute
   repair is enabled.
4. A `+skill` replacement returns Tier 3 only when skill repair is enabled.
5. A candidate that fails each gate appears in exactly one rejection bucket.
6. The current owner Grenado build returns deterministic single-slot advice
   from the union of save and GDIA items.

### Two-slot behavior

1. A synthetic pair whose two items are individually worse but jointly better
   is returned.
2. A pair with one physical ID used twice is rejected.
3. A pair with two physical copies of one base path is accepted when legal.
4. Pair output is stable across repeated runs and reports the complete pair
   budget and omitted-candidate rule.
5. The current owner build returns the measured Amulet/Ring interaction when
   those physical candidates are present.

### Regression and product safety

1. The old Sorcerer remains a semantic regression fixture.
2. The current fixed save is the current owner acceptance input.
3. An unchanged control archetype has no material output change after the
   solver lands.
4. Frozen BuildPolicy slots remain frozen at every repair tier.
5. Change cost is measured against the immutable baseline and uses the
   currently frozen weights.

## Performance budget

The measured current baseline is 1187 full evaluations and 12.32 seconds wall
time for one complete 1422-base GDIA single-slot sweep, including model load.
The current ALNS path has variable reachability and does not expose a stable
full-sweep count.

The local solver should meet this budget after model load:

| Work | Budget |
|---|---:|
| all one-slot scans over the 1422-base owner pool | <= 3 seconds |
| one complete 14-slot report, including legality counters | <= 5 seconds |
| two-slot top-12 expansion over all eligible slot pairs | <= 15 seconds |
| exact evaluator calls per single candidate | 1, unless a repair tier requires another evaluation |
| repeated identical request | deterministic output and no more than 10% timing variance |

The benchmark must report raw candidates, each rejection stage, exact evaluator
calls, cache hits, accepted singles, pair combinations, pair skips, and wall
time. A faster run that drops physical identity or pair completeness does not
pass.

## Limits and next experiment

The save parser evidence above comes from a read-only independent decoder of
the v11 block layout and the fixed save hash. The current public parser
deliberately discards stash and bag records, so it cannot yet provide a typed
inventory snapshot.

The next implementation experiment is narrow. Add an inventory-snapshot seam
for equipped items, bags, the personal stash, shared transfer stashes, and
GDIA. Test it against fixed physical-copy fixtures. Do not change ALNS or
global search until the local one-slot and two-slot contracts pass these
tests.
