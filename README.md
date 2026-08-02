# gdmm — Grim Dawn minmaxer

`gdmm` is an in-development reverse-engineering and optimization toolkit for
[Grim Dawn](https://www.grimdawn.com). It parses the game's binary data files
(`.arz` databases and `.arc` localization archives), builds a typed model of
class skill trees, items, devotions, augments, components, and sets, and uses
that model to predict per-hit damage and DPS and to search for high-DPS
builds.

> **Status:** early, active development. The workspace has no commits yet.

## Layout

This is a Cargo workspace with three crates:

- `crates/gd-data` — low-level parsers for `.arz` (records) and `.arc`
  (localization + templates) files, plus the tag parser.
- `crates/gd-model` — the typed game model (skills, items, devotions,
  charsheet/damage pipeline) and the beam-search / simulated-annealing
  optimizer.
- `crates/gd-cli` — the `gd-cli` binary (clap command name `gdmm`), which
  wires the two libraries together.

All three crates are explicit workspace members.

## Prerequisites and game data

- Rust toolchain with Cargo (workspace uses edition 2024).
- A Grim Dawn installation containing the required base data:
  - `database/database.arz`
  - `resources/Text_EN.arc`

The game directory can be supplied with `--game-dir <DIR>`. It must contain
`database/database.arz`; anything else is rejected with an error. If
`--game-dir` is omitted, the CLI auto-discovers a macOS CrossOver bottle at:

```
$HOME/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn
```

The DLC expansions are optional but detected when present; see
[Optional DLC data](#optional-dlc-data) below.

## Build and test

```sh
# Build everything (debug)
cargo build

# Build in release mode
cargo build --release

# Run the full test suite (unit + integration)
cargo test
```

Integration tests in `crates/gd-data/tests/real_data.rs` run against the real
game data and are skipped (with a note) when the game is not installed at the
auto-discovered location. The exact record/string counts they assert pin the
currently installed game version (v1.2.1.x including Fangs of Asterkarn); if
the game updates, those numbers must be refreshed deliberately.

The release profile enables full-fat LTO (`lto = "fat"`) and single
codegen-unit compilation, so release builds are slow to compile but fast to
run.

## CLI usage

Run the binary as `cargo run -- <command>` (the built binary is `gd-cli`).
Every command accepts `--game-dir <DIR>` to point at the game installation.

```sh
# Parse the game databases and print a data census (records, types, tags)
cargo run -- census

# Build the typed model (class trees, items, devotions) and report coverage
cargo run -- index

# Evaluate a fixed demo build end-to-end (validation harness)
cargo run -- check

# Reproduce a known validation character against the in-game sheet
cargo run -- validate

# Evaluate an arbitrary build from a JSON spec file
cargo run -- build path/to/build.json
```

### `tooltip` — per-level damage for a single skill

Predict per-hit damage and DPS for a skill at every level, with no gear and no
other skills (a minimal validation setup). Class arguments accept a mastery id
(1–10) or a name fragment (e.g. `soldier`).

```sh
# Unarmed Cadence, Soldier + Nightblade
cargo run -- tooltip 1 4 cadence

# With a weapon (name fragment or record path) and a target profile
cargo run -- tooltip soldier nightblade cadence --weapon cutlass
cargo run -- tooltip 1 4 cadence --weapon records/items/weapons/.../sword.dbr \
  --enemy-da 2300 --enemy-armor 1500 --enemy-absorption 70
```

Options: `--weapon <WEAPON>` (default: unarmed), `--aps <APS>` (default `1.5`,
the validated unarmed attacks-per-second), `--enemy-da <N>` (default 0),
`--enemy-armor <N>` (default 0), `--enemy-absorption <N>` (default 0).

### `resolve` — map name fragments to record paths

Resolve record paths by tag/name fragment across item, skill, and affix name
fields. This is the bridge between GrimTools build links and local records.

```sh
# Find records matching "cutlass" in item/skill/affix names
cargo run -- resolve cutlass

# Restrict to one record type and print full field dumps
cargo run -- resolve cutlass --type-name WeaponMelee_Sword1h --show

# Limit matches per field kind
cargo run -- resolve cadence --limit 5
```

Options: `--type-name <TYPE>` (e.g. `WeaponMelee_Sword1h`), `--show` (print
the full field dump for exactly-matching records), `--limit <N>` (default
`20`). An exact record-path match prints the record's fields directly.

### `search` — minmax build search

Run the minmax search for a class combination and main skill. The search
engine uses beam search over gear, simulated annealing over skills and
attributes, and beam search over devotions, within a wall-clock budget.

```sh
# Search Soldier+Nightblade around Cadence, DPS objective, 60s budget
cargo run -- search 1 4 --skill cadence

# Short budget, more results reported, and persist the best build as a spec
cargo run -- search soldier nightblade --skill cadence --seconds 30 --top 5 \
  --save best.json

# dpsperphysres objective, target resists, and a seeded run
cargo run -- search 1 4 --skill cadence --objective dpsperphysres \
  --enemy-resists 30,30,30,30,30,30,30,30,30,30 --seed 7
```

Options: `--skill <SKILL>` (name fragment or record path), `--objective <OBJ>`
(`dps` or `dpsperphysres`, default `dps`), `--seconds <N>` (wall-clock budget,
default `60`), `--enemy-resists <LIST>` (10 comma-separated percents, default
all `0`), `--top <N>` (builds reported, default `3`), `--beam <N>` (beam
width), `--seed <N>` (RNG seed), `--save <PATH>` (write the best build as a
JSON spec), `--enemy-da <N>`, `--enemy-armor <N>`, `--enemy-absorption <N>`.

The search enforces the 80% resist cap on the 9 constrained resist types
(fire, cold, lightning, poison, pierce, aether, chaos, vitality, bleeding);
physical resist is reported but not constrained. Capped builds always rank
above uncapped ones.

## Build spec (JSON)

`gdmm build` and `gdmm search --save` both use a single JSON build-spec
format. All fields are optional except where noted; skill/devotion/gear
references accept name fragments or record paths and are resolved against the
model.

```json
{
  "classes": ["demo", "arcanist"],
  "mastery": [50, 50],
  "attributes": [phys, cunning, spirit],
  "skills": { "Grenado": 26, "High Impact": 22 },
  "devotions": ["Bat", "Kraken"],
  "gear": {
    "MainHand": {
      "item": "records/items/.../gun.dbr",
      "prefix": "records/lootaffixes/prefix/.../dbr",
      "suffix": "records/lootaffixes/suffix/.../dbr",
      "component": "records/items/components/.../dbr",
      "augment": "records/items/upgraded/.../dbr"
    }
  },
  "main_skill": "grenado",
  "enemy_resists": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  "enemy_da": 0,
  "enemy_armor": 0,
  "enemy_absorption": 0
}
```

Field meanings:

- `classes` — two entries, each a mastery id (1–10) or name; defaults to
  `[2, 5]` (Demolitionist + Arcanist).
- `mastery` — mastery points per class (`[50, 50]` default).
- `attributes` — invested attribute points as `[physique, cunning, spirit]`
  (`[0, 0, 0]` default). Total attribute budget at level 100 is 48
  (33 from leveling + 15 from quests).
- `skills` — map of skill name/path fragment to points invested.
- `devotions` — list of devotion name fragments.
- `gear` — map of slot name (e.g. `Head`, `Main Hand`, `Relic`, `Ring 1`) to
  either a bare item path or an object with optional `item`, `prefix`,
  `suffix`, `component`, `augment` paths.
- `main_skill` — the skill used as the damage source.
- `enemy_resists` — 10 enemy resist values (percent) in the fixed type order:
  Physical, Pierce, Fire, Cold, Lightning, Aether, Chaos, Vitality, Poison,
  Bleeding.
- `enemy_da`, `enemy_armor`, and `enemy_absorption` — target defenses used by
  outgoing crit and physical-mitigation calculations (all default to zero).

`gdmm search --save` writes the same schema, including the complete target
profile, ready to be fed back to `gdmm build`.

## Output and limitations

`census` and `index` print human-readable summaries only; there is no machine
readable export. The `resolve` command dumps record fields to stdout.
`tooltip` prints a per-level table of per-hit damage and DPS.

Known limitations (do not rely on behavior not listed here):

- The damage model targets tooltip/sheet-grade accuracy and is validated
  against specific in-game measurements, but many constants are flagged
  `TODO(validate)` in `crates/gd-model/src/charsheet.rs` and `damage.rs`.
  `VeryFast`/`VerySlow` weapon-speed tags are provisional.
- Damage prediction is per-skill with no gear by default (`tooltip`); the
  `check`/`validate` commands exercise a few fixed builds, not the full game
  rule set (procs, passives, buffs, crowd control, and similar are not
  modeled).
- Search scoring and final reporting use the same explicit target profile.
- Only English localization (`Text_EN.arc`) is read.

## Optional DLC data

The base game data is required. The following DLC directories are loaded
when present and skipped when absent:

- `gdx1` — Ashes of Malmouth
- `gdx2` — Forgotten Gods
- `gdx3` — Fangs of Asterkarn

Each contributes `gdxN/database/GDXN.arz` and `gdxN/resources/Text_EN.arc`
when those files exist. Record paths duplicated across databases are overridden
by the later (higher-indexed) database; duplicates are counted. `census`
reports DLC databases and archives as `MISSING` when not installed, so the
record/tag counts it prints depend on which expansions are present. Search,
tooltip, and resolve operate on whatever merged store results from the
installed DLC set.
