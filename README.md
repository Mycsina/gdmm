# gdmm — Grim Dawn minmaxer

`gdmm` is an in-development reverse-engineering and optimization toolkit for
[Grim Dawn](https://www.grimdawn.com). It parses the game's binary data files
(`.arz` databases and `.arc` localization archives), builds a typed model of
class skill trees, items, devotions, augments, components, and sets, and uses
that model to predict build performance and search for viable high-quality
builds. Damage is optimized inside defensive and legality constraints; it is
not the sole definition of build quality.

> **For players:** the [user guide](docs/user-guide.md) walks through the
> main workflows with copy-paste commands (or run `gdmm guide <topic>`).

> **Status:** early, active development. The current implementation is a
> correctness-oriented foundation, not yet a complete optimizer for every
> Grim Dawn mechanic.

## Layout

This is a Cargo workspace with seven crates:

- `crates/gd-data` — low-level parsers for `.arz` (records) and `.arc`
  (localization + templates) files, plus the tag parser.
- `crates/gd-model` — typed game data structures, build specs, skills, items,
  devotions, save import, and roll handling.
- `crates/gd-evaluator` — character-sheet, damage, cache, confidence, and
  target-evaluation logic.
- `crates/gd-rotation` — deterministic multi-skill rotation scheduling and
  proc binding.
- `crates/gd-survival` — scenario-based incoming-damage and survival scores.
- `crates/gd-search` — coordinate search, ALNS, optimize mode, archives, and
  mutation/search support.
- `crates/gd-cli` — the `gd-cli` binary (clap command name `gdmm`), which
  wires the workspace crates together.

All seven crates are explicit workspace members. See [the document map](docs/README.md)
for the current agent and project documents.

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

The suite is split into a fast inner-loop profile and a full pre-merge
profile via nextest (`.config/nextest.toml`); categories, the per-category
selection commands, and the measurement protocol are in
[TESTING.md](TESTING.md).

The current merge gates are `cargo fmt --check`,
`cargo clippy --workspace --all-targets --all-features`, the fast nextest
profile, the full nextest profile, and `cargo test --doc --workspace`. Counts
are checkout-specific; run the commands in [TESTING.md](TESTING.md).

Integration tests in `crates/gd-data/tests/real_data.rs` run against the real
game data and are skipped (with a note) when the game is not installed at the
auto-discovered location. The exact record/string counts they assert pin the
currently installed game-data snapshot (including Fangs of Asterkarn); if the
game updates, those numbers must be refreshed deliberately.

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

# Find constrained damage/survival tradeoffs from the current build
cargo run -- improve path/to/build.json --item-pool pool.json --seconds 60 --top 3

# Print a devotion construction/respec sequence for a build spec's final
# devotion layout (every prefix legal, star names, costs, running affinity);
# unreachable layouts get a blocking-affinity report
cargo run -- respec path/to/build.json
cargo run -- respec fixtures/devotion-layout-A.json --from-layout fixtures/devotion-layout-B.json
```

The `improve` command reports each result as `Current -> Candidate`. It shows
structural changes, metric deltas, the change-count vector, and confidence
verdicts. Unsupported mechanics are shown as `BLOCKED`; approximate mechanics
are shown as `FLAGGED`, with the reason. Practical DPS comes from a separate
post-search practical-profile evaluation. Static DPS stays static DPS. Use
`gdmm explain` for detailed DPS reasoning. When `--save` is used, the report
gives a runnable explain command for the saved candidate.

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

### `archetypes` — the archetype evaluator matrix (M5)

Evaluate the ten fixture builds (one per evaluator path: cooldown caster,
spam caster, channeling, default-attack replacers, WPS pool renormalization,
DoT stacking, pets, retaliation/RATA, shapeshift, static rotation), print the
locked regression table, and fail if any row moved.

```sh
cargo run -- archetypes
cargo run -- archetypes --fixtures fixtures/archetypes
```

Each fixture under `fixtures/archetypes/` carries its locked expected values
and its reference basis (in-game capture where available, otherwise the
data-driven expectation from the official combat guide with the capture that
awaits). The regression test `crates/gd-cli/tests/archetypes.rs` fails when a
later evaluator change moves a row.

### `search` — build optimization search

Run the minmax search for a class combination and main skill. The default
search uses deterministic skill and attribute allocators, devotion layout
search, and a gear beam. `--search-mode alns` adds whole-build destroy/repair
search, and `--search-mode optimize` evaluates addon improvements around a
fixed build. Rotation, Pareto archive, diverse-search, and confidence options
are available through the corresponding build and search workflows.

```sh
# Search Soldier+Nightblade around Cadence, DPS objective, 60s budget
cargo run -- search 1 4 --skill cadence

# Short budget, more results reported, and persist the best build as a spec
cargo run -- search soldier nightblade --skill cadence --seconds 30 --top 5 \
  --save best.json

# Ascendant-ready constraints, target resists, and a seeded run
cargo run -- search 1 4 --skill cadence --difficulty ascendant \
  --min-resist 80 --min-overcap 20 --min-life 12000 --min-da 2800 \
  --enemy-resists 30,30,30,30,30,30,30,30,30,30 --seed 7
```

Options: `--skill <SKILL>` (name fragment or record path), `--objective dps`
(damage is optimized only within the feasible build set), `--seconds <N>`
(wall-clock budget, default `60`), `--enemy-resists <LIST>` (10 comma-separated
percents, default all `0`), `--top <N>` (builds reported, default `3`),
`--beam <N>` (beam width, default `64`), `--seed <N>` (RNG seed), `--save <PATH>` (write the
best build as a JSON spec), `--enemy-da <N>`, `--enemy-armor <N>`, and
`--enemy-absorption <N>`.

Build constraints are configured with
`--difficulty normal|elite|ultimate|ascendant` (default `ascendant`),
`--min-resist <N>` (default `80`), `--min-overcap <N>`,
`--max-overcap <N>`, `--max-rotation-buttons <N>`,
`--min-life <N>`, `--min-da <N>`, `--min-armor <N>`,
`--min-absorption <N>`, and `--max-energy-deficit <N>`. Life, DA, armor,
absorption, overcap, and sustain default to disabled (`0`, or unset for energy)
because their correct thresholds depend on the target boss and build style.
The optimizer ranks every feasible build above every infeasible one; among
infeasible builds it closes constraint violations before considering damage.

`--max-overcap <N>` caps uncapped resistance above the current maximum for
the same 9 types as `--min-overcap`, so gear cannot waste its resistance
budget and components/augments carry the required overcap instead. Note that
a tight ceiling can make the feasible region a narrow ridge the per-slot
gear beam cannot always reach; start with a wide ceiling (e.g. `90`) and
tighten it once the build's overcap is visible. `--max-rotation-buttons <N>`
limits the number of allocated rotation buttons (press-to-cast skills,
default-attack replacers, and toggled buffs; modifiers, passives, and procs
do not count). The search refuses to plant points in buttons beyond the
ceiling, strips them when over, and reports the count on every build.

The optimizer treats legality and user-selected survivability requirements as
constraints, then maximizes damage among feasible builds. The resistance
constraint covers the 9 primary non-physical types (fire, cold, lightning,
poison, pierce, aether, chaos, vitality, bleeding); physical resistance is a
separate defensive measure rather than an 80%-cap requirement. Components and
augments are part of the equipped build and must both apply to the actual base
item in their slot.

Difficulty penalties are applied before checking resistance feasibility. In
the current game data, Ultimate applies -50 to fire/cold/lightning/poison/
pierce, -25 to aether/chaos/vitality/bleeding, and no penalty to physical
resistance. Thus a raw fire resistance of 80 is only 30 effective in Ultimate.
Ascendant mode retains these Ultimate player-resistance penalties; its enemy
scaling and encounter modifiers are not represented by the difficulty enum and
must be handled by the target profile and explicit build constraints.

### `discover` — find promising builds without picking a class first

Generate every plausible build shape (mastery pair plus engine skill) from the
game's own skill data, filter it, and run the staged discovery funnel over what
matched. Results land in `funnel.md`, ranked with the confidence gate: a build
whose headline mechanic is unsupported cannot rank above validated or modelled
builds unless you pass `--allow-approximate`; confidence labels stay visible
either way.

```sh
# Channel-style engines, never pets, tiny budgets for a first look
cargo run -- discover --style channel --no-pets \
  --sweep-evals 30000 --survivor-evals 30000 --final-evals 40000 \
  --top-survivors 2 --top-finalists 2

# One mastery pair only (Soldier=1, Nightblade=4)
cargo run -- discover --class-pair 1,4 --seconds 30
```

Filters: `--style attacker|caster|channel|pet` and `--no-pets` come from the
parsed skill data; `--class-pair <id,id>` restricts the mastery pair. Budgets
(`--sweep-evals`, `--survivor-evals`, `--final-evals`, `--top-survivors`,
`--top-finalists`, `--seconds`) match `dev funnel`. The command prints how many
of the generated skeletons matched, writes the filtered list to
`discovered-skeletons.json`, and the full summary to `funnel.md`. Damage-type
and button-limit filters arrive after discovery results carry those metrics.

## Optimization progression

Correct build semantics come before throughput tuning. If profiling later
shows that search throughput is the limiting factor on the target PC, the
planned progression is:

1. Replace repeated path/name lookups in hot loops with stable numeric IDs and
   fixed slot arrays.
2. Replace sparse skill/devotion membership checks with indexed vectors and
   bitsets.
3. Intern remaining repeated strings in long-lived model and search state.
4. Only if measured peak memory still requires it, construct the model through
   a streaming/consuming pipeline instead of retaining intermediate records.

Each step should be benchmarked against the same deterministic search fixture,
including elapsed time, evaluations per second, peak resident memory, and the
quality/feasibility of the returned build. An optimization is accepted only if
it preserves build validation and final ranking for that fixture.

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
  (`[0, 0, 0]` default). Total attribute budget at level 100 is 109
  (99 from leveling + 10 from quests), and each point grants 8 of the chosen
  attribute.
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

## Execution profiles

Use one scheduler for isolated, perfect, practical, relaxed, burst, and
sustained evaluations. Select a named profile with `--execution-profile`:

```sh
gdmm build build.json --rotation --execution-profile practical
gdmm explain build.json --rotation --execution-profile relaxed
gdmm improve build.json --execution-profile practical
gdmm search 2 5 --skill grenado --rotation --execution-profile sustained-60s
```

The built-in profiles are `isolated-perfect`, `rotation-perfect`, `practical`,
`relaxed`, `burst-5s`, `burst-15s`, `sustained-30s`, and `sustained-60s`.
`practical` uses 75% cooldown utilization, a 0.10 second ready delay, 15%
movement loss, and a 90 APM limit. `relaxed` uses 50% utilization, a 0.25
second ready delay, 30% movement loss, and a 60 APM limit.

Rotation builds print a target-by-execution matrix in text and JSON form. The
matrix values come from the same action scheduler. Utilization changes casts,
charges, procs, damage-over-time refresh, filler, and energy use. It does not
multiply final DPS by a utilization number. Energy dry-out remains a
diagnostic and does not stop the simulated stream.

Search can score a selected list of execution profiles with
`--execution-profiles practical,relaxed --execution-aggregation weighted`.
This changes the search objective only; the `ArchivePoint` shape stays the
same.

`gdmm improve` uses the practical execution profile and the five-chain
damage/survival portfolio by default. Without `--item-pool`, mutable gear is
searched hypothetically. With `--item-pool`, every mutable gear layer is
restricted to the exact owned physical rows in that source. The two product
axes are practical DPS and selected-encounter survival. Use `--single-objective`
for the bounded legacy workflow. `--only` accepts legacy domains or composable
parts such as `ascended:Head`, `component`, `augment:weapon`, and
`devotions`; repeat the option or comma-separate selectors to combine them.
`--portfolio-candidate-evals` is a soft full-evaluator request target divided
across the five chains; an atomic search step can overshoot it. Saved output
records the actual request count and the overrun.
Use `--practical-dps-floor P` to require every retained candidate to keep at
least `P` percent of the baseline practical DPS; the comparison is
baseline-relative.

## Output and limitations

`census` and `index` print human-readable summaries only; there is no machine
readable export. The `resolve` command dumps record fields to stdout.
`tooltip` prints a per-level table of per-hit damage and DPS.

Known limitations (do not rely on behavior not listed here):

- The damage model targets tooltip/sheet-grade accuracy and is validated
  against specific in-game measurements, but many constants are flagged
  `TODO(validate)` in `crates/gd-model/src/charsheet.rs` and `damage.rs`.
  `VeryFast`/`VerySlow` weapon-speed tags are provisional.
- Damage prediction is per-skill with no gear by default (`tooltip`). The
  evaluator models the supported passive, proc, rotation, and survival paths;
  unsupported or approximate mechanisms are reported in confidence and
  explain output instead of being presented as fully validated.
- Search scoring and final reporting use the same explicit target and
  execution profile.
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
