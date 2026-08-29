# Current owner sheet residual

Status: `WAITING_FOR_OWNER_EVIDENCE`.

This report rebuilds the model-side sheet calculation for the fixed current
owner save. It does not claim that the first live-game divergence is known.
The old sheet value `160642` is historical evidence only. It is not the
acceptance target for this owner state.

## Inputs and fingerprints

The current owner save is:

```text
fixtures/import/owner_60420b38.gdc
size: 51990 bytes
sha256: 60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952
```

The save found in the CrossOver bottle is byte-identical to this fixture:

```text
~/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/userdata/182501360/219990/remote/save/main/_bate em mim/player.gdc
```

The imported build is level 100, classes `[2, 5]`, attributes `[50, 15, 44]`,
55 devotion points, and Grenado as the selected main skill. It has 14 gear
slots with the imported item, affix, component, augment, relic, and roll
identity.

The installed game data is:

```text
game version: steam-build-24619876
executable sha256: 219e5506875e49d00f3879bc8cd53bc87a65a0b6ecd81edaea42eebc465d641d
data fingerprint: d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d
database.arz sha256: 2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd
```

No current capture bundle exists under `captures/bate-em-mim/`. The only
capture files in the repository are historical Sorcerer captures.

## Reproduction

Run these commands from the repository root:

```sh
cargo run --release -p gd-cli -- import-save \
  fixtures/import/owner_60420b38.gdc \
  --main-skill grenado \
  --output /tmp/current-owner.json

cargo run --release -p gd-cli -- build \
  fixtures/acceptance/sorcerer_ZP4m7YGZ.json \
  --roll-mode imported

cargo run --release -p gd-cli -- dev ledger \
  fixtures/acceptance/sorcerer_ZP4m7YGZ.json \
  --roll-mode imported > /tmp/current-owner-ledger.txt

GDMM_DEBUG=1 cargo run --release -p gd-cli -- build \
  fixtures/acceptance/sorcerer_ZP4m7YGZ.json \
  --roll-mode imported > /tmp/current-owner-debug.txt

cargo run --release -p gd-cli -- explain \
  fixtures/acceptance/sorcerer_ZP4m7YGZ.json > /tmp/current-owner-confidence.txt
```

The imported owner build currently reports:

```text
combat DPS: 300596
sheet-mode DPS: 125914
sheet per-hit: 95167
rate: 1.3231/s
```

The model sheet identity is:

```text
sheet DPS = sheet per-hit x charge-cycle rate
          = 95167 x 1.3231
          = 125914
```

This identity has no outgoing crit roll, target resistance reduction, target
mitigation, retaliation, damage-over-time damage, or trigger-stream proc
damage. Those terms belong to combat evaluation and are not part of the
current sheet residual.

## Model-side calculation

The ledger has four active direct-damage types for Grenado in this build.
The values below are mean per-hit values before target resistance unless the
row says otherwise.

### Base and flat sources

| source group | physical | fire | cold | lightning | aether | evidence |
|---|---:|---:|---:|---:|---:|---|
| Grenado and allocated skill modifiers | 2715.0 | 808.0 | 0.0 | 0.0 | 0.0 | `dev ledger`, base section |
| item skill modifier | 0.0 | 0.0 | 0.0 | 240.0 | 0.0 | D009 Grenado modifier |
| global flat pool after source separation | 112.0 | 330.0 | 10.0 | 172.0 | 11.0 | debug pre-conversion pool, rounded |
| converted-in contribution before percent pools | 0.0 | 0.0 | 0.0 | 3338.9 | 2.4 | conversion section and hit rows |

The debug output gives the combined pre-conversion pools as physical 2827,
fire 1138, cold 10, lightning 412, and aether 11. The physical pool is
converted to lightning before percentage bonuses. The off-hand fire pool and
ring cold pool are converted in the later conversion stages.

### Conversion

| source | rule | model amount |
|---|---|---:|
| `records/skills/playerclass02/grenado1b.dbr` | 100% physical to lightning | 2827.0 |
| `records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr` | 45% fire to lightning | 1137.7 |
| `records/items/gearaccessories/rings/d115_ring.dbr` | 25% cold to aether | 9.7 |

Several additional zero-value or zero-tier conversion rows are present in
the ledger. They are recorded, but they do not change this result.

### Percentage pools

The ordinary character-side and global pools are:

| type | character-side percent | global percent | skill-local term | expected chance term | effective multiplier |
|---|---:|---:|---:|---:|---:|
| physical | 149 | 82 | 310 | 0 | 6.41 |
| fire | 1329 | 82 | 122 | 0 | 16.33 |
| cold | 583 | 82 | 0 | 0 | 7.65 |
| lightning | 2526 | 82 | 0 | 75 | 27.83 |
| aether | 333 | 82 | 0 | 0 | 5.15 |

The physical skill term comes from `grenado2.dbr`. The fire skill term comes
from `grenado3.dbr`. The global 82 percent is the sum of the ordinary
all-damage pools.

The expected lightning term is from
`records/skills/devotion/tier2_13e.dbr`: authored +250% lightning with a 30%
chance, represented by `250 x 30% = 75` in the deterministic model. The
current model keeps this in the chance-gated skill stream. It does not add
the authored +250 to the ordinary character pool.

### Direct hit and displayed hit

The model's direct hit rows are:

| type | own after conversion | converted in | effective multiplier | combat hit |
|---|---:|---:|---:|---:|
| physical | 0.0 | 0.0 | 6.41 | 0.0 |
| fire | 625.7 | 0.0 | 16.33 | 10218.0 |
| cold | 7.2 | 0.0 | 7.65 | 55.5 |
| lightning | 412.2 | 3338.9 | 27.83 | 104393.6 |
| aether | 11.0 | 2.4 | 5.15 | 69.1 |

The combat-hit sum is about 114736. The displayed tooltip path removes the
uncovered tree-modifier flat that the current transmuted-tooltip rule keeps
out of the displayed line. The resulting model sheet per-hit value is 95167,
so the structural difference between the combat-hit sum and the displayed
hit is about 19569. This is a model path boundary, not a live residual
measurement. Current screenshots are needed to test whether this boundary
matches the owner character.

### Rate and charge contribution

Grenado has effective level 26, three charges, and these rate inputs:

| term | value | status |
|---|---:|---|
| raw cooldown | 1.600 s | modelled from the skill record |
| global cooldown reduction | 28% | imported build value |
| effective cooldown | 1.152 s | modelled |
| displayed recharge used by sheet identity | 1.2 s | modelled display rounding |
| cast time | 0.356 s | modelled from cast speed |
| charge count | 3 | imported skill record |
| sustained rate | 1.3231/s | `3 / (3 x 0.356 + 1.2)` |

The old capture used a nearby cast-time value of 0.357 s. That old value and
the old sheet number are not current owner measurements.

### Terms not included in the sheet line

The following model terms are deliberately outside the sheet identity:

| term | current model observation | reason |
|---|---:|---|
| outgoing crit | crit multiplier about 1.3568 in combat | the sheet line has no crit roll |
| retaliation | 2193.4 added per hit in combat | the tooltip/sheet line carries no retaliation term |
| Grenado physical DoT | 1045.9/s | the sheet line is direct hit damage only |
| Thermite Mine resistance reduction | 33 fire/cold/lightning | target-side combat effect |
| item and devotion trigger streams | included in combat DPS | not part of the isolated sheet hit |
| target resistance and armor | zero in this diagnostic target | target mitigation is not a sheet term |

The combat DPS of 300596 must therefore not be compared with a game sheet
value.

## Residual and hypothesis ledger

The current live-side column is intentionally pending. No current game-derived
number has been entered.

| hypothesis | model-side observation | possible live observation | bounded magnitude | confidence |
|---|---|---|---|---|
| H1: skill-side chance routing or display consumer choice | Game.dll evidence shows separate ordinary and chance modifier channels. The model uses +75 expected lightning points in the deterministic skill stream. | The current lightning modifier or Grenado tooltip changes by a value different from the model. | The known authored term is 250 points; its deterministic expected value is 75. | Supported for channel separation; current Grenado display consumer unknown |
| H2: Tempest sheet exclusion | Historical sheet evidence showed lightning 2607 versus the old model's 2858, compatible with the +250 Tempest star. The current model ordinary lightning pool is 2526 + 82 = 2608 and keeps +75 in the chance stream. | Removing only Tempest changes lightning by about 250, leaves it unchanged, or produces another delta. | 0 to about 250 lightning-percent points for the one-star comparison; +4 total speed is a separate check. | Tentative; historical only |
| H3: flat-damage composition or sheet-only skill mix | The model combat hit is about 114736 while the displayed sheet hit is 95167. The existing ledger does not prove which flat records the game sheet selects. | Naked and equipped damage pages identify a different flat source or skill mix. | The currently un-attributed display-path gap is at most about 19569 per hit before live comparison. | Unknown |
| H4: transmuted tooltip excludes uncovered tree flat | The model explicitly excludes tree-modifier flat in types not covered by the skill conversion from the displayed line while keeping it in combat. | The current Grenado tooltip includes or excludes the same tree-modifier flat in a naked/equipped comparison. | The model-side display exclusion is contained within the about 19569 per-hit combat/display difference. | Modeled; current live validation pending |
| H5: charge-cycle rounding | The model uses displayed 1.2 s recharge and a 0.356 s cast time to obtain 1.3231/s. | The current sheet shows a different recharge, cast time, charge count, or DPS rate. | Rate uncertainty is bounded by the displayed current recharge and cast-time screenshots; no current values are supplied. | Supported formula; current display values unknown |
| H6: current saved/live state differs from the old capture | The fixed save differs from the old save in inventory size, tokens, play summary, and several saved enabled flags. Both still import the same build-relevant gear and skills. | The current capture records different toggles, temporary effects, form, difficulty, or equipment state. | No numeric bound without a current capture. | Confirmed snapshot difference; effect on this sheet unknown |

The earliest current live divergence is therefore **not determined**. The
model can identify the calculation stages, but it cannot label a stage as the
first mismatch without current game-derived values.

## Minimum owner capture still needed

Use the fixed owner save and the same game/data fingerprint for all states.
The existing request in `evidence/m23/capture-request-owner.md` is sufficient:

1. `equipped-current`: complete sheet, damage page, Grenado tooltip, skill
   tree, active toggles, temporary effects, and exported save hash.
2. `naked`: remove gear and item effects, set manually assigned spirit to
   zero, keep Grenado and its modifiers, then capture the same screens.
3. `equipped-without-tempest-star`: remove only Tempest if the devotion change
   is legal. If it is not legal, record the exact affinity blocker and do not
   use a confounded multi-star change.

For each state record the game-derived values when visible:

```text
raw_skill_damage.{type}
flat_modifier_pool.{type}
converted_{source}_to_{type}
pct_pool.{type}
total_damage_multiplier
final_tooltip_min.{type}
final_tooltip_max.{type}
```

Also record the current sheet DPS, all modifier rows, Grenado level and
charges, recharge, cast speed, difficulty, forms, toggles, and temporary
effects. Missing values must remain absent, not estimated.

The decisive comparisons are:

- `naked` against its model: tests raw skill, tree flat, conversion, and
  tooltip exclusion before gear is involved;
- `equipped-current` against its model: tests the complete current sheet;
- `equipped-without-tempest-star` against `equipped-current`: tests Tempest
  inclusion and its speed contribution without changing other inputs.

Until those files arrive, all game-derived residual cells remain
`WAITING_FOR_OWNER_EVIDENCE` and no evaluator correction is justified.

## Static checks

This report was checked against the current command output from the fixed
owner build:

```text
build: combat DPS 300596, SHEET-MODE dps 125914,
       per-hit 95167 x rate 1.323/s
ledger: direct hit rows 10218.0 fire, 55.5 cold,
        104393.6 lightning, 69.1 aether
debug: character pools physical 149, fire 1329, cold 583,
       lightning 2526, aether 333; global 82; Tempest EV 75
```

No Rust source, evaluator behavior, semantic version, fixture, or fingerprint
was changed for this report.
