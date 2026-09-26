# gdmm user guide

This guide is for players. You know Grim Dawn; you do not need to know how
gdmm works inside. gdmm reads your game data, predicts what a build does
against a chosen target, and searches for better gear and addons. All
damage, survival, and clear numbers in gdmm output are model predictions,
validated against in-game captures but not the game itself. Compare builds
relatively (build X vs build Y under the same flags), not against your
in-game sheet.

`gdmm guide <topic>` prints one section of this guide in the terminal
(topics: optimize, stash, search, names, results).

## Setup (one time)

Build the tool and put it on your PATH:

    cargo build --release
    cp target/release/gd-cli ~/.local/bin/gdmm

Every command also accepts `--game-dir <install>` if your Grim Dawn is not
in the auto-discovered CrossOver bottle. Run `gdmm <command> --help` for
every flag.

## Improve your current build

`gdmm improve` runs five constrained damage/survival preferences from your
current build, pools their nondominated results, and shows damage, balanced,
and survival choices. The balanced choice is the default saved build. The
front uses practical DPS and the selected encounter's survival score; the
individual scenario results remain in the front JSON for inspection.
Set the build spec's `difficulty` field to `normal`, `elite`, `ultimate`, or
`ascendant` to select the player resistance penalties and survival model.

By default, mutable gear uses hypothetical legal items. To restrict every
mutable gear layer to exact physical stash rows and imported rolls, pass an
owned item pool:

    gdmm improve build.json --item-pool pool.json --encounter sustained-boss --survival-floor celestial=1.5 --save build-improved.json --front improve-front.json

Use `--only` to unlock exactly the mutable parts you want. Selectors may be
comma-separated or repeated; omitted parts remain locked to the baseline.
Examples:

    gdmm improve build.json --only ascended
    gdmm improve build.json --only component
    gdmm improve build.json --only augment
    gdmm improve build.json --only weapon
    gdmm improve build.json --only prefix:weapon --only component:Ring1
    gdmm improve build.json --only devotions

The gear parts are `base`, `prefix`, `suffix`, `ascended`, and `relic-bonus`.
Use `part:slot` for one slot, or `part:weapon` for Main Hand and Off Hand.
The domain selectors `skills`, `devotions`, `attributes`, `components`,
`augments`, `ascended`, and `gear` remain compatible with existing commands;
masteries and rotation stay fixed by the current model. A bare `weapon`
selector does not unlock the Relic completion bonus; use `relic` or
`relic-bonus:relic` for that slot. Slot qualifiers are valid for gear,
components, and augments only. The saved `improve.selectors` array records the
canonical granular selectors, and tradeoff archives retain the same list in
their product constraints.

Use `--single-objective` only when you need the older bounded single-objective
workflow. Its `--only`, `--axes`, and `--change-cost` options remain available
there. The portfolio accepts exactly two axes, `practical_dps` and `survival`.
Use `--portfolio-candidate-evals` to set a soft target for complete-build
candidate evaluations across the five chains. Atomic search steps can overshoot
the target. Saved output reports candidate evaluations, the overrun, and full
evaluator API requests as separate measures.
The product metadata records `accounting_version: 2`: version 1 used legacy
outcome work for `actual_evals` and `search_actual_evals`, and derived
`total_evaluator_requests` by arithmetic. Version 2 uses engine candidate
evaluations for the actual-evaluation fields and categorized full evaluator
calls for the request field. The outer `ImprovementFile.version` stays at 1
because its structure is unchanged. Only the current product accounting format
is supported; no migration from version 1 is provided.
Use `--practical-dps-floor P` to set a baseline-relative practical DPS floor
for retained candidates.

Owned item-pool improve carries complete physical rows and imported roll
identity through the shared search state. Missing or stale source rows fail
closed before a portfolio chain starts.

First, import the save. Find your `player.gdc` under
`.../Grim Dawn/Save/main/_<character>/player.gdc` (on Windows:
`Documents/My Games/Grim Dawn/Save/main/_<name>/`):

    gdmm import-save "<path to _<name>/player.gdc>" --main-skill grenado --output build.json

`--main-skill` is a skill name fragment; pick your build's main damage
skill. Then optimize the addon layer (the default target: a level 100
monster with 3000 DA, 4000 armor, 100% absorption, 60% everything):

    gdmm optimize build.json --enemy-da 3000 --enemy-armor 4000 --enemy-absorption 100 --enemy-resists 60,60,60,60,60,60,60,60,60,60 --save build-optimized.json

Use `--scope` to select the mutable domains. Skills, mastery, and rotation
remain fixed in every scope:

* `--scope 1` (default): components and augments.
* `--scope 2`: scope 1 plus attributes.
* `--scope 3`: scope 2 plus gear only in `Ring 1`, `Ring 2`, and `Medal`.
* `--scope 4`: scope 2 plus devotions; every gear base and affix stays fixed.

The relic completion bonus stays fixed in every scope because the Relic slot
is not part of the scoped gear domain.

Scope 3 performs a bounded coordinate-local scan of the two rings and medal.
It does not search other gear slots. Scope 4 does not include the scope 3 gear
domain.

The ten `--enemy-resists` values are in fixed order: Physical, Pierce,
Fire, Cold, Lightning, Aether, Chaos, Vitality, Poison, Bleeding. The run
prints an `== addon changes ==` list for component and augment changes:

    Chest       component   Hallowed Ground -> Dread Skull  (dps +2341)
    Head        augment     Survivor's Ingenuity -> Osyr's Temper  (dps +1011)

Each line gives the slot, addon kind, current and proposed values, and the
predicted DPS delta. Apply each listed change in-game:
components at the blacksmith and augments at the faction quartermasters. Then
check the whole sheet with
`gdmm build build-optimized.json`.

Scope 2 attribute changes, scope 3 gear changes, and scope 4 devotion changes
are recorded as accepted domain steps in `--trace` with before/after
observations. The saved spec contains the complete accepted candidate. The
addon list can therefore report no changes when a scoped non-addon phase
made the accepted improvement.

Use `--objective survival` to rank the addon candidates by the six-scenario
survival objective. Feasible candidates are compared by the six no-heal
time-to-wall values exposed by the evaluator. Each value is capped at the
300-second model horizon, so maximin remains informative while one or more
scenarios are below the cap. The worst sustain-per-second vector is compared
next, followed by the normal DPS/`RankKey` tie-break. For example:

    gdmm optimize build.json --objective survival --trace survival-trace.json --save build-survival.json

`--replacements-only` excludes relic completion bonuses and requires at least
one existing component or augment to change from one `Some` value to a
different `Some` value. Empty-slot fills may accompany that replacement, but
cannot qualify by themselves. The command rejects the run when no such
replacement is found.

`--trace` writes JSON with the baseline and final observations plus every
accepted step. Each scenario observation includes no-heal time-to-wall,
sustain time-to-wall, and sustain per second, along with DPS, life, defensive
ability, armor, and absorption. Each step records the domain, round,
before/after observations, rank reason, and addon details when applicable.
For addon steps, `candidates_possible` is the Cartesian candidate upper bound
before applicability and deadline pruning; it is not a count of evaluated
candidates. Non-addon phase steps currently emit `0` for this field.

Roll mode is automatic: an imported spec carries your real roll seeds, and
`optimize` evaluates under `imported` (your actual rolls) unless you pass
`--roll-mode`. Pass `--roll-mode nominal` to compare on listed values
instead. Imported seeds remain only for slots whose base item, prefix, and
suffix are unchanged from the imported build. If one of those records changes,
the slot seed is removed before evaluation and that slot uses nominal values;
addon-only changes keep the slot seed. The saved spec contains this normalized
roll set.

The save format has a separate `ascended` affix field. Normal search still
excludes Ascended leaves unless `--only ascended` is selected. That scope
derives every legal Ascended tier for each equipped base while preserving the
other gear fields; the transfer-stash-only second two-handed field remains
unsupported.

Optimize results are model predictions and bounded searches. A strict
`OptimizeRank` improvement is not proof of global optimality or live-game
calibration. Unsupported or approximate evaluator mechanisms remain visible in
the confidence output; the survival objective uses six deterministic no-heal
scenarios rather than a complete encounter simulation.

## Search with your stash

Search the whole game, then tell it what you do not own? No: restrict the
gear candidates to your stash, so every suggested item is already in your
bank. Export your GDIA (Item Assistant) stash to a pool file:

    python3 scripts/gdia-export.py "<GDIA userdata.db>" pool.json

`userdata.db` is the SQLite database GDIA keeps (next to the GDIA app;
on Windows typically under `%APPDATA%/Grim Dawn Item Assistant/`). Then
run the search with the pool attached:

    gdmm search demo arcanist --skill grenado --item-pool pool.json --save best.json

The header reports how many pool entries resolved against the game
database. Ordinary search keeps affixes, components, and augments
unrestricted. Portfolio improve can combine `--item-pool` with
`--only ascended`; in that mode Ascended choices come only from complete
physical rows whose other layers match the candidate slot, and source
fingerprints and instance IDs are retained in operation metadata.

`best.json` lists complete gear (base + affixes + addons). Split it
against your stash to get the farm list — what you still need to go get:

    python3 scripts/pool-gear-diff.py pool.json best.json

Each line marks a slot `OWNED` (already in the stash) or `FARM` (not
owned; go farm it). Feed a FARM item name to `gdmm resolve` for its
record, or look it up on GrimTools to see where it drops.

## Improve gear from owned items

First, build one inventory file from the sources that you want to use:

    gdmm inventory-build --player player.gdc \
      --transfer transfer.gst --gdia pool.json --output owned.json

Then compare each gear slot with the exact physical items in that file:

    gdmm swap current.json --stash owned.json --save swaps.json

The default ownership scope uses the personal stash, shared transfer stash,
and GDIA. It does not use equipped items or character inventory bags. Use
`--ownership-scope all-owned` when you also want those sources.

Each physical copy is a separate candidate. Its affixes, components,
augments, and roll seeds affect its score. The solver can also repair the
changed slot's addons, attributes, and skills. The report states the repair
level for each result.

Use `--pairs` to check two-item changes:

    gdmm swap current.json --stash owned.json --pairs \
      --pair-top 6 --max-evals 20000 --save pairs.json

The pair evaluation cap includes coupled repair work. If the cap stops the
run, the report gives the number of combinations that it did not check.

## Constrained search

Search flags let you pin gear, warm-start from a build, choose what
"good" means, and keep every interesting trade-off build. Worked example:
search around Grenado, warm-started from a previous result, one item
family locked, keeping the whole trade-off front:

    gdmm search demo arcanist --skill grenado \
      --objective balanced --preset celestial-killer \
      --lock-item barrelsmith \
      --init-build best.json \
      --front front.json --seconds 120 --save best2.json

- `--skill` — the main damage skill, by name fragment or record path.
- `--lock-item` — require at least one equipped base item whose name
  contains the fragment (repeatable; `fragment:2` means two pieces).
- `--init-build` — start the search from a saved spec (a previous
  `--save`, or your imported build) instead of from nothing.
- `--front` — write the whole Pareto front (every good trade-off
  build over damage, clear, survival, complexity, and farm dimensions) to
  a JSON file. `gdmm front front.json` renders it as a table.
- `--preset` — which archive entry is the headline build: `dps`,
  `balanced`, `celestial-killer`, `campaign-clear`, or `survivalist`.
- `--objective` — what the search maximizes:
  - `dps` (default): predicted damage per second against the target
    profile, among builds that satisfy your constraints.
  - `balanced`: the knee of the archive — a build that is good on
    several scales at once (damage, clear speed, survival, complexity)
    instead of extreme on one.
  - `diverse`: run many differently-weighted searches and report the
    whole spread of good builds.
  - `robust` / `survival`: maximize survival (time-to-wall with
    sustain) across the scenario set; `--min-survival` turns a scenario
    into a hard requirement.
  - `ensemble` / `clear`: maximize clear speed across a profile
    ensemble (boss, trash pack, celestial, and friends).

## Finding names

gdmm takes skill names by fragment (`--skill grenado`), but you often
need the exact record path of an item or a raw name tag. `gdmm resolve`
searches record paths and raw name-tag values, and prints each hit with
its record path and display name:

    gdmm resolve grenado                 # the Grenado skill records
    gdmm resolve barrelsmith             # the Barrelsmith set records
    gdmm resolve tagGDX2WeaponMelee2hD201   # a raw GrimTools tag -> record
    gdmm resolve relic --type-name ItemArtifact  # restrict to one type

Note: `resolve` matches record paths and raw tags (like
`tagGDX2WeaponMelee2hD201`), not display names. When nothing matches it
prints the closest display names across the vocabulary. A misspelled
fragment in `--skill`, `--lock-item`, `--objective`, or `--preset` gets
the same "did you mean" treatment.

Importing a GrimTools build: save the build page's name tags into a JSON
file `{"tags": ["tagGDX2WeaponMelee2hD201", ...]}` and run:

    gdmm map-tags tags.json --out candidates.json

`scripts/gt-builds-convert.py` turns the candidate map into a gdmm build
spec.

## Understanding results

- `gdmm build spec.json` — evaluate one build: the full character sheet,
  predicted DPS, constraint report (resists, DA, energy), and survival
  scores. `--scenarios all` adds the per-scenario survival table.
- `gdmm explain spec.json` — the ablation report: per gear slot, skill
  point, and devotion, what removing it would cost in DPS and survival,
  with the best alternative the search considered. A confidence block
  reports how trustworthy the numbers are: the absolute level over all
  classified mechanics, the level relative to a baseline comparison, and
  every approximate or unsupported mechanism the proposed improvements
  depend on, with its record, expected relevance, and reason.
- `gdmm why spec.json <stat>` — for one stat (e.g. `offensiveFireModifier`),
  every source that contributes to it and each contribution, summing to
  the folded value.
- `gdmm dev ledger spec.json` — the damage ledger of the main skill: every
  damage term with its source chain, in the order the model applies
  them (base, modifiers, conversion, % bonuses).
- `gdmm rerank spec.json --roll-mode <mode>` — re-score an existing
  result under a different roll mode without re-running the search.

## What the numbers mean

- Roll modes: `nominal` evaluates every stat at its listed value with no
  roll variance; `min`/`max` at the worst/best rolls;
  `conservative-<percent>` at the p-th percentile of the roll range
  (below 50 = pessimistic); `imported` reconstructs your real rolls from
  the save's roll seeds. An imported spec defaults to `imported`.
- Enemy target flags (`--enemy-da`, `--enemy-armor`,
  `--enemy-absorption`, `--enemy-resists`, `--enemy-freeze-eligible`)
  describe the monster you are tuning against. They change the predicted
  numbers, never your build. Search defaults to all-zero resists (no
  target); `optimize` defaults to 60% resists and capped armor.
- Resistance floors: `--min-resist` is the effective resistance each
  non-physical type must reach (after difficulty penalties); at
  Ultimate/Ascendant that means 130 raw for an 80 cap.
  `--min-overcap`/`--max-overcap` bound the uncapped excess.
- DPS is model-predicted. The model is validated against in-game
  captures, but predicted numbers are not in-game numbers. Rank builds
  relative to each other under identical flags; treat every absolute
  number as an estimate.

## Shell completions

    gdmm completions zsh > ~/.zfunc/_gdmm    # then add fpath=(~/.zfunc $fpath) to .zshrc
    gdmm completions bash > "$(brew --prefix)/etc/bash_completion.d/gdmm"
    gdmm completions fish > ~/.config/fish/completions/gdmm.fish
