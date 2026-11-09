# gdmm — Grim Dawn minmaxer

`gdmm` is an in-development reverse-engineering and optimization toolkit for
[Grim Dawn](https://www.grimdawn.com). It parses the game's binary data files
(`.arz` databases and `.arc` localization archives), builds a typed model of
class skill trees, items, devotions, augments, components, and sets, and uses
that model to predict build performance and search for viable high-quality
builds. Damage is optimized inside defensive and legality constraints; it is
not the sole definition of build quality.

Grim Dawn is the only supported game. The primary workflow improves an existing
or manually edited character under explicit allowed changes and constraints.
Discovery and research commands support that workflow.

Game research, verified findings, and open questions live in the existing
[Grim Dawn wiki](../knowledge/README.md).

> **For players:** use the command examples below. For longer explanations,
> see the [user guide](docs/user-guide.md) or run `gdmm guide <topic>`.

> **Status:** early, active development. The current implementation is a
> correctness-oriented foundation, not yet a complete optimizer for every
> Grim Dawn mechanic.

## Layout

This is a Cargo workspace with eleven crates:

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
- `crates/gd-constraints` — shared build-feasibility and policy constraints.
- `crates/gd-session` — shared evaluation and improvement workflows.
- `crates/gd-app` — typed application services used by the GUI and CLI.
- `crates/gd-cli` — the `gd-cli` binary (clap command name `gdmm`), which
  wires the workspace crates together.
- `crates/gd-gui` — the native `eframe` desktop interface.

All eleven crates are explicit workspace members. See
[the document map](docs/README.md) for the current project documents.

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

## Common workflows

The commands below use `cargo run --release -p gd-cli --` so Cargo selects
the CLI package even though the workspace also has a GUI binary. Replace each
`<...>` value with a path or value from your installation. The CLI discovers
a CrossOver Steam install by default. For another install, put
`--game-dir "<Grim Dawn install>"` immediately after the `--` separator.

### Launch the desktop GUI

```sh
cargo build --release -p gd-gui
./scripts/package-gui-macos.sh release
open target/release/gd-gui.app
```

For development, `cargo run -p gd-gui` launches the unbundled binary directly.

Set the game-data directory and character save in Configuration. These paths
are saved locally. Import the save, choose an allocated main skill, set search
assumptions and allowed changes, then run the improvement search.

### Import and evaluate a character

```sh
cargo run --release -p gd-cli -- import-save "<player.gdc>" \
  --main-skill "<skill name fragment>" --output build.json
cargo run --release -p gd-cli -- build build.json --roll-mode imported --scenarios all
```

`build` evaluates the imported build and prints survival results for the six
modeled scenarios. All values are model predictions. Import checks the selected
action and modeled build legality. Improving imported rolls also requires an
exact physical inventory source. Current mechanic and acceptance limits are
indexed in [`STATE.md`](STATE.md).

### Improve an existing build

Without `--item-pool`, mutable gear is searched hypothetically from legal game
items. `improve` runs a bounded five-preference damage/survival search; it does
not claim a global optimum. Save the selected build and the complete front:

```sh
cargo run --release -p gd-cli -- improve build.json \
  --encounter sustained-boss --portfolio-candidate-evals 10000 \
  --save improved.json --front improve-front.json
cargo run --release -p gd-cli -- front improve-front.json
```

`--survival-floor <scenario=seconds>` adds a hard minimum, and
`--practical-dps-floor <percent>` keeps alternatives above that percentage of
baseline practical DPS. `build --scenarios all` shows individual scenario
results. Use `gd-cli improve --help` for the accepted scenario names.

Use `--only` to allow changes to just the named parts; every omitted part stays
fixed to the input build. Selectors can be repeated or comma-separated:

```sh
# Components only; every other part stays fixed
cargo run --release -p gd-cli -- improve build.json --only components

# Components and augments, or add devotions and attributes
cargo run --release -p gd-cli -- improve build.json \
  --only components,augments,devotions,attributes

# Ascended bonuses only, weapon gear only, or a hand-picked combination
cargo run --release -p gd-cli -- improve build.json --only ascended
cargo run --release -p gd-cli -- improve build.json --only weapon
cargo run --release -p gd-cli -- improve build.json \
  --only prefix:weapon,component:Ring1,augment:Ring2
```

Other selectors include `base`, `prefix`, `suffix`, `component`,
`augment`, `relic-bonus`, `skills`, `attributes`, `devotions`, and
`gear`. Gear selectors can be narrowed to one slot. Masteries and rotation
remain fixed. See the
[selector contract](docs/current-search-architecture.md#m36-composable-improve-selectors)
for the exact grammar. The legacy `optimize` command has four fixed scopes:
scope 1 searches components and augments; scope 2 adds attributes; scope 3
adds Ring 1, Ring 2, and Medal gear; scope 4 adds devotions to scope 2 while
keeping all gear fixed. Scope 4 is a separate branch from scope 3.

### Compare the established optimize scopes

These commands run the four current `optimize` presets from the same baseline.
Each writes the accepted build and a trace:

```sh
mkdir -p target/gauntlet
cargo run --release -p gd-cli -- optimize build.json --scope 1 \
  --save target/gauntlet/addons.json --trace target/gauntlet/addons-trace.json
cargo run --release -p gd-cli -- optimize build.json --scope 2 \
  --save target/gauntlet/attributes.json --trace target/gauntlet/attributes-trace.json
cargo run --release -p gd-cli -- optimize build.json --scope 3 \
  --save target/gauntlet/rings-medal.json --trace target/gauntlet/rings-medal-trace.json
cargo run --release -p gd-cli -- optimize build.json --scope 4 \
  --save target/gauntlet/devotions.json --trace target/gauntlet/devotions-trace.json
```

Add `--objective survival` to rank an optimize run by its modeled
six-scenario survival objective. For a flexible damage/survival tradeoff with
arbitrary selectors, use `improve --only ...` instead.

For a selector-based gauntlet, run each comparison from the same baseline and
save a separate front:

```sh
mkdir -p target/gauntlet
cargo run --release -p gd-cli -- improve build.json --only components,augments \
  --front target/gauntlet/addons-front.json --save target/gauntlet/addons.json
cargo run --release -p gd-cli -- improve build.json --only components,augments,devotions \
  --front target/gauntlet/addons-devotions-front.json --save target/gauntlet/addons-devotions.json
cargo run --release -p gd-cli -- improve build.json --only components,augments,devotions,attributes \
  --front target/gauntlet/addons-devotions-attributes-front.json \
  --save target/gauntlet/addons-devotions-attributes.json
```

### Restrict improvement to owned items

A `gdmm-item-pool-v2` GDIA export can be passed directly to `--item-pool`.
To combine sources, convert the GDIA database and merge it with character and
transfer saves into a `gdmm-inventory-v1` envelope:

```sh
python3 scripts/gdia-export.py "<GDIA userdata.db>" gdia-pool.json
cargo run --release -p gd-cli -- inventory-build --player "<player.gdc>" --output player-items.json
cargo run --release -p gd-cli -- inventory-build --transfer "<transfer.gst>" --output transfer-items.json
cargo run --release -p gd-cli -- inventory-build --gdia gdia-pool.json --output gdia-items.json
cargo run --release -p gd-cli -- inventory-build --player "<player.gdc>" \
  --transfer "<transfer.gst>" --gdia gdia-pool.json --output owned-items.json
cargo run --release -p gd-cli -- improve build.json --item-pool owned-items.json \
  --only gear,components,augments --save owned-improvement.json --front owned-front.json
```

Pass only the sources you have. Repeat `--transfer` for multiple `.gst`,
`.dst`, or `.cst` files. An imported-roll build needs its exact owned
inventory source for improve; generic imported-roll improve without that
source is unsupported. With `--item-pool`, every mutable gear layer is
restricted to the exact physical rows provided.

### Search a new build or discover candidates

Use `search` when you have selected masteries and a main skill. `discover` is
the bounded CLI route for generating candidate build shapes; the GUI currently
focuses on improving an imported character.

```sh
cargo run --release -p gd-cli -- search soldier nightblade --skill cadence \
  --seconds 60 --top 3 --save search-best.json --front search-front.json
cargo run --release -p gd-cli -- discover --style caster --class-pair 2,5 \
  --evals 2000 --portfolio-limit 2 --seconds 60 --out target/gdmm/discovery
```

Discovery is bounded and does not claim a global optimum. Use
`gd-cli discover --help` and `gd-cli search --help` for current filters and
budgets.

## Build and test

```sh
# Build and run the desktop GUI
cargo build --release -p gd-gui
cargo run --release -p gd-gui

# Check formatting and lint the workspace
cargo fmt --check
cargo clippy --workspace --all-targets --all-features

# Fast and full Rust test profiles, then doc tests
cargo nextest run --release --profile fast
cargo nextest run --release --profile full
cargo test --doc --workspace
```

Test categories and the current merge-gate protocol are in
[`TESTING.md`](TESTING.md). Counts vary by checkout.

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
