# M49 C1 — owned inventory resolver census

Status: one read-only run of the current `gd-model` builder and `gd-search`
physical resolver against the retained M48 CCarlos inventories. No source
inventory, save, transfer file, or installed game data was changed.

The loader used the installed Grim Dawn data store at
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program
Files (x86)/Steam/steamapps/common/Grim Dawn`. It returned the same data
fingerprint recorded in C1 preflight:
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
The Store cache was a read-only hit. The production `build_item_db` and
`resolve_physical_pool` code were used; the raw input envelopes were the M48
files `ccarlos-with-transfer.json` and `ccarlos.json`.

| Envelope | Input rows | Candidate gear (`resolved`) | Typed known non-candidates | Blocking unresolved | Restored physical rows |
|---|---:|---:|---:|---:|---:|
| Player save + shared transfer | 210 | 67 | 143 | 0 | 210 |
| Player save only | 44 | 39 | 5 | 0 | 44 |

Known non-candidate counts in the 210-row envelope were 52 components, 4
augments, 39 one-shot consumables, 17 quest items, 14 faction boosters, 4
usable-skill items, 4 difficulty unlocks, 3 notes, 2 devotion resets, 2
attribute resets, and 2 faction warrants. The 44-row envelope contained 3
notes, 1 one-shot consumable, and 1 augment. The typed counts sum exactly to
143 and 5 respectively.

The four equipped story-sign rows are `signh.dbr` (Head), `signt.dbr` (Chest),
`signf.dbr` (Feet), and `signs.dbr` (Shoulders). Store classes and the decoded
equipment slots agree. The current `ItemDb::is_player_usable` predicate returns
`true` for all four, and none is in `not_player_usable`; therefore the current
resolver counted them as candidate gear (67/39, rather than 63/35). This is a
precise result of the existing predicate, not independent proof that the
player can obtain those story records as loot. Retain this limitation in any
claim about player usability. The existing predicate must be reviewed before
any stricter source rule is introduced.

For each envelope, the census compared every original `OwnedItemInstance`
against the snapshot produced by `into_inventory_snapshot`, keyed by its
existing physical `instance_id`; all IDs and all row fields matched. Both
`source_fingerprints` maps were unchanged, and every incoming unresolved
diagnostic remained present. No rows, seeds, layers, reroll counters, or stack
counts were changed. The raw envelopes, complete per-row ledger, and original
fingerprints are documented in `evidence/m49/C1-preflight.md`.

Focused code gates passed before this census: `cargo test -p gd-model --lib`
(332 passed), `cargo test -p gd-search item_pool::tests --lib` (18 passed), and
`cargo test -p gd-cli owned_mode_rejects_legacy_pool_rows --bin gd-cli` (1
passed). The one-shot census also asserted row/fingerprint conservation. Its
temporary example source was removed after the run.

## C2 integrated real-source acceptance (2026-10-03)

This acceptance uses the integrated B1 and C2 implementation from code commit
`689ef8bcff64d226bd319b566c70f6b5fcb3b879` (B1 `11d7c69`, C2 resolver
`4d1961e`, evaluator identity v13 from root commit `689ef8b`). During evidence
capture, `main` advanced to `d7b0dfab855e9469b0202e38874747b6bcd4b599`; that
commit changes only `STATE.md`, so the production source used by the binary is
still exactly the `689ef8b` source tree. The one release binary was built with
`cargo build --release -p gd-cli --bin gd-cli` (exit 0, 1m22s); its SHA-256 is
`c78c5cd6660f016bb138eb78d0e0b49d17f0559f4416db988fed9591c240b22c`.

The copied live inputs were the Steam Cloud files
`.../remote/save/main/_CCarlos/player.gdc` (21,927 bytes) and
`.../remote/save/transfer.gst` (8,234 bytes). Their original and isolated-copy
hashes matched before and after all commands:

| Input | SHA-256 before/after, original and copy |
|---|---|
| `player.gdc` | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` |
| `transfer.gst` | `94c9ad3e24376833c49a68333947b52e886ac6641313333f7a11926277e5d985` |

No game/save file was written. The independent A2 reader had already decoded
this save as header v2/archive v8, level 42 matching `BioLevel`, class tag
`tagSkillClassName0102`, two allowed masteries, 18 class-skill rows, and 12
equipped records. The GDMM import produced level 42, classes `[1,2]`, mastery
bars `[31,20]`, and 16 non-mastery skill entries. This difference is expected:
the A2 count includes the two mastery-bar records. A2's equipped records
include the same 12 physical bases retained by C1.

First, the exact command
`target/release/gd-cli inventory-build --player /tmp/m49-integrated-YgGOBIhy/player.gdc --transfer /tmp/m49-integrated-YgGOBIhy/transfer.gst --output /tmp/m49-integrated-YgGOBIhy/inventory.json`
returned exit 0. It emitted `gdmm-inventory-v1` with 95 rows, 95 distinct
physical IDs, no unresolved rows, and two source fingerprints matching the
hashes above. The output SHA-256 was
`9e1bdb6099cf703519ba66d727e85c798fdf0b47538689946df7ea28f421bf56`. After
canonical JSON sorting, all 95 full rows exactly matched the equipped,
save-inventory, and `transfer.gst` rows selected from the retained C1
210-row envelope. This is a correspondence check against the earlier GDMM
source envelope, not an independent decoder of inventory IDs or rolls. The
installed store was Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`; the
game executable SHA-256 was
`5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e`.

The requested Grenado prerequisite did not hold for this live character.
`target/release/gd-cli import-save /tmp/m49-integrated-YgGOBIhy/player.gdc --main-skill Grenado --output /tmp/m49-integrated-YgGOBIhy/grenado.json`
failed closed with `validating imported main action: main action
"records/skills/playerclass02/grenado1.dbr" has no effective rank: invest in
it or provide an equipped grant or allocated form`. Neither the A2 class rows
nor the imported spec contain Grenado. This explicitly supersedes the
assumption that Grenado is already available on the CCarlos save. No skill
allocation or save data was changed. The acceptance therefore used the
genuinely learned rank-12 Flame Strike at
`records/skills/playerclass02/flamestrike1.dbr`; import and `gd-cli build`
both succeeded with that selected action. The build confidence was approximate,
which permits product gating but does not validate Flame Strike damage. The
reported mechanisms were the item duration buff and on-hit proc rate
assumptions, headline proc-stat uptime assumptions, and evaluator-only life/
DA/armor magnitudes. Charge-dependent weapon/skill-local mechanics and
in-game damage calibration remain open.

Two owned improve runs used the same copied sources, imported Flame Strike
spec, exact owned pool, and `--only base` (all other gear layers, skills,
attributes, and devotions frozen). The 3-second command used
`--seconds 3 --top 1`; the CLI resolved 53 owned base records with zero
dropped rows, but exited 1 with `completed portfolio has no improvement
file`. Its `--save` artifact remains the unchanged imported build and is not
a candidate; the requested front file was absent. This is retained as the
short-run no-improvement result.

The longer command was
`target/release/gd-cli improve /tmp/m49-integrated-YgGOBIhy/flamestrike.json --seconds 30 --top 1 --only base --portfolio-candidate-evals 100 --item-pool /tmp/m49-integrated-YgGOBIhy/inventory.json --save /tmp/m49-integrated-YgGOBIhy/selected-30s.json --front /tmp/m49-integrated-YgGOBIhy/front-30s.json`.
It exited 0 before the 30-second timeout, returned `no_improvement`, and
reported zero selected recommendations and zero improvements. Its 100
candidate-evaluation target was soft: 107 were performed (7 overrun) and 325
full evaluator requests were recorded. The five actual chains were damage,
damage-lean, balanced, survival-lean, and survival; each accepted zero
candidates. The three CLI preference choices are not the chain count. The
front SHA-256 was
`c9fc3ed232cc69fe1a833cbfa088dcd73285ac1e50be1e63891a112546e64ba2`; it
contains zero improvements, baseline hash `24f74730c08d2cb1`, and the inventory
content hash plus both current source fingerprints. The selected JSON SHA-256
was `121be7f305725346e980067e125096066e14b30e7fd37b383e27eb7d20c3931d`; it
also records `no_improvement` and is not a changed candidate. No alternative
was found in these bounded runs; this does not prove that none exists.

The successful front retained 12 baseline physical-source rows. An exact
canonical-JSON comparison against the 12 equipped rows in the fresh envelope
passed: IDs, source slots, base, every represented layer, all item/component/
augment seeds, reroll counters, and stack counts matched. The imported build
projection also matched all 12 bases/layers/seeds/rerolls; the two identical
ring bases remained distinct (`item_seed` 1868884265 and 330638325). The
front's execution record uses imported rolls, sustained-boss encounter, and a
30-second practical profile with 15% movement loss; it records data identity
`2866015982123520430`, evaluator semantic identity
`15147400212353045857`, and roll identity `11525352723644276046`.

There is no CLI archive-replay command in this integrated surface, and the
front has no changed candidate to replay or check for changed-source staleness.
The baseline provenance/source-fingerprint comparison is established; exact
candidate replay remains unproved by this no-alternative run. The independent
A2 decoder structurally covers the player save's listed blocks, but does not
independently decode the transfer inventory's physical IDs or roll seeds.
Story-record loot eligibility and combat calibration are not claimed.

Integrated focused tests passed (1 each):
`cargo test -p gd-app --lib parsed_fixed_level_item_grant_keeps_rank_and_enters_search_as_a_grant`,
`cargo test -p gd-cli --bin gd-cli owned_baseline_resolver_requires_unique_complete_physical_rows`,
`cargo test -p gd-search --lib shared_output_admission_keeps_only_resolvable_builds_and_archive_rows`, and
`cargo test -p gd-search --lib configured_item_grant_anchor_requires_equipped_pressable_witness`.
These verify the integrated fixed-grant/search handoff, strict physical
resolver, and shared main-action admission seams; the full workspace gate is
deferred to the coordinated checkpoint.

### Evidence correction — 3-second run status

The preceding description of the 3-second run as a completed `no_improvement`
result is superseded. Source inspection of the integrated path shows that
`gd-app::product` returns `ProductRunStatus::Canceled` with `file: None` when
its operation deadline expires (`crates/gd-app/src/product.rs`, portfolio
deadline returns). In `crates/gd-cli/src/main.rs`, the tradeoff path writes
the `--save` output before it unwraps the missing front with the error
`completed portfolio has no improvement file`; it derives saved status from
the empty selection and therefore labels the unchanged baseline
`no_improvement`. This run did not complete its 3-second portfolio search,
and that saved baseline is not evidence of a completed search. The 30-second
run is the completed owned-search result above; its explicit front status is
`no_improvement`, with five chain records and zero accepted candidates.

### CLI deadline handling preflight — not yet validated

The public CLI must propagate a canceled product result as a nonzero error
before it computes a no-improvement label or writes `--save`/`--front`. The
implementation places this status check immediately after
`Application::improve_product`; completed empty fronts retain their existing
`no_improvement` behavior. The status does not distinguish deadline from an
explicit cancellation, so the CLI error describes both and states that output
files remain unchanged. This is an `INTERACTION` correction only; it does not
change search, evaluation, archive schema, or persistence identity.

Acceptance remains pending a coordinated real-data window. Use copied
current Steam Cloud save-derived spec and owned inventory, preserve their
source hashes before/after, and exercise a short deadline with pre-existing
sentinel outputs plus absent output paths. A canceled run must exit nonzero,
leave existing bytes untouched, and create no absent output. A completed
30-second empty-front run is the positive no-improvement control. The earlier
3-second run is historical evidence of cancellation, not a deterministic
timing assertion for future runs. No new test harness or mocked backend is
proposed.

### CLI deadline and owned-source acceptance (2026-10-04)

This result supersedes the preceding pending-acceptance note.

The accepted CLI guard was exercised from commit `0da44ba` plus the local
`gd-cli` guard change. `cargo build --release -p gd-cli --bin gd-cli` passed;
the release binary SHA-256 is
`b680cb8910b8d81b02529ba14a04c8b29900f3cfc9e2fb5aa69b9f445fd22b48`.
Game data was Steam build `24825149`, fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, with
`database.arz` SHA-256
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6`.

The source inputs came from the current CrossOver Steam Cloud
`userdata/182501360/219990/remote/save` tree and were copied to
`/tmp/m49-cli-cancel.DfiGyF`. The original source files and copies had matching
hashes before and after the acceptance commands: `player.gdc`
`37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e`, and
`transfer.gst`
`94c9ad3e24376833c49a68333947b52e886ac6641313333f7a11926277e5d985`. The
release CLI imported Flame Strike from the copied save (spec SHA-256
`e6f93c4592f36332898098c8778b0b690edf62aa43099f2b2cb97c4912f22c11`) and
built a 95-row inventory from the copied player save and transfer. All rows
resolved, and the envelope's two fingerprints match those source hashes
(envelope SHA-256
`9e1bdb6099cf703519ba66d727e85c798fdf0b47538689946df7ea28f421bf56`). No
game or save file was written.

The public input preparation commands were:

```text
target/release/gd-cli --game-dir "$GD_ROOT" import-save "$TMP/player.gdc" --main-skill records/skills/playerclass02/flamestrike1.dbr --output "$TMP/flamestrike.json"
target/release/gd-cli inventory-build --player "$TMP/player.gdc" --transfer "$TMP/transfer.gst" --output "$TMP/inventory.json"
```

Two public improve runs used `--seconds 1`, `--top 1`, `--only base`, and that
full exact-owned envelope. Both returned exit 1 through the canceled status
before any completion report: one left pre-existing `--save` and `--front`
sentinels byte-for-byte unchanged (SHA-256 values
`886fd7c88cdc20b5f72257fc52cc5a9b0ec94ff62e6a0484ddc8290b313cbd79` and
`d8528c2ee1fc75dd5ea22dfa378a2b9b4fc9679c73c157d343b03211f96fa1c9`), and
one left both absent output paths absent. The observed error reported an
incomplete search and no output writes. These one-second observations verify
this run's boundary; they do not establish a deterministic wall-clock rule.

The cancellation command was:

```text
target/release/gd-cli --game-dir "$GD_ROOT" improve "$TMP/flamestrike.json" --seconds 1 --top 1 --only base --item-pool "$TMP/inventory.json" --save "$TMP/sentinel-save.json" --front "$TMP/sentinel-front.json"
```

The second cancellation used the same arguments with `absent-save.json` and
`absent-front.json` output paths. The completed control used the same real
inputs with `--seconds 30 --portfolio-candidate-evals 100`, saving to
`selected-30s.json` and `front-30s.json`.

Two additional real-input negatives both returned nonzero without creating
their requested outputs. With the imported build and no `--item-pool`, the
spec's imported rolls selected `RollMode::Imported`; the product operation
rejected missing exact-owned provenance before search. This is the actual
generic imported-roll failure path, not a Rust typed-error enum. With a pool
built from the actual `transfer.gst` alone (51 rows, 14 owned bases resolved),
the full CCarlos baseline failed exact identity at its missing Medal row. It
did not fall back to nominal rolls or write `--save`/`--front`.

As the completed empty-front control, the same imported build and full 95-row
owned pool ran with `--seconds 30 --portfolio-candidate-evals 100`. It exited
0 in 9 seconds, performed 107 candidate evaluations against the soft target of
100 and 325 full evaluator requests, and accepted zero candidates across the
five chains. The front had zero improvements and product status
`no_improvement` (SHA-256
`bc1fa999c8b9362789e9d5d3b849b803cab7bde6e4985f1dadffc129d3c78cf2`); the
saved build's gameplay fields exactly match the imported baseline. This
control shows completed emptiness remains distinct from cancellation. It does
not prove a better build is impossible or validate combat numbers.

No GUI workflow, full workspace gate, or mechanics oracle was run in this
acceptance.

### Current v14 acceptance rerun (2026-10-04)

This rerun uses the v14 evaluator identity on the current integrated production
source. `cargo build --release -p gd-cli --bin gd-cli` exited 0; the binary
SHA-256 is
`d524e17fab2f3461322231a7017c2af9474a2583cb962f7ac409e8d9825cb312`. The
binary was built from production source at `380c0075b5b4e42d131aa5fe3d192738165939a0`;
the evidence checkout is `fc02ee0366a19c1bf783955092bfed216f194bf9`, whose
crate diff from that build source consists of 101 test-only deleted lines.
The raw command logs and outputs remain in `/tmp/m49-v14-cli.5o3jQ2`.

The copied inputs came from
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/userdata/182501360/219990/remote/save`.
Originals and copies matched both before and after these commands:

| Input | SHA-256, original and copy, before and after |
|---|---|
| `main/_CCarlos/player.gdc` | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` |
| `transfer.gst` | `94c9ad3e24376833c49a68333947b52e886ac6641313333f7a11926277e5d985` |

The game-data identity was Steam build `24825149`, executable SHA-256
`5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e`, data
fingerprint `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`,
and `database.arz` SHA-256
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6`.
No game or save bytes were changed.

The copied-save import used the learned rank-12 Flame Strike:

```text
target/release/gd-cli --game-dir "$GD_ROOT" import-save "$TMP/player.gdc" --main-skill records/skills/playerclass02/flamestrike1.dbr --output "$TMP/flamestrike.json"
target/release/gd-cli --game-dir "$GD_ROOT" build "$TMP/flamestrike.json" --roll-mode imported
target/release/gd-cli inventory-build --player "$TMP/player.gdc" --transfer "$TMP/transfer.gst" --output "$TMP/inventory.json"
```

All three exited 0. The build reported level 42 and absolute/relative
confidence `approximate`; its selected action was Flame Strike. The canonical
spec SHA-256 is
`216cedfeb02120c470f0614ad2a7d82fc0bcb25af273ac79fba77071b499feb0`. The
inventory contains 95 distinct physical rows, zero unresolved rows, and two
source fingerprints; its SHA-256 is
`9e1bdb6099cf703519ba66d727e85c798fdf0b47538689946df7ea28f421bf56`. This
remains row correspondence to the retained source envelope, not independent
proof of raw physical UIDs or roll seeds.

An improve invocation without `--item-pool`, using the imported-roll spec and
`--seconds 1 --top 1 --only base`, exited 1 with `roll_mode=Imported requires
exact owned candidate provenance`; it did not write the requested outputs.
Two further one-second runs used the 95-row envelope and the same scope. One
started with existing save/front sentinel files; the other used absent output
paths. Each exited 1 with `Search did not finish within the time limit or was
canceled; no output files were changed`. The existing sentinel hashes were
unchanged at
`01c435ebbb0fc38f7772f3c1c7bdd0da055c4d477899c485430c967ca901f27a` and
`b490a37e58048f25442fcd2fc0af716a650bb932646af76e881095f2a2ac9916`, and the
absent paths remained absent. These are observations for the bounded runs,
not a deterministic timing guarantee.

The completed owned control used the exact copied spec and full envelope:

```text
target/release/gd-cli --game-dir "$GD_ROOT" improve "$TMP/flamestrike.json" --seconds 30 --top 1 --only base --portfolio-candidate-evals 100 --item-pool "$TMP/inventory.json" --save "$TMP/selected-v14.json" --front "$TMP/front-v14.json"
```

It exited 0 before the timeout, returned an empty `no_improvement` front, and
made 107 candidate evaluations against the soft target of 100, with 325 full
evaluator requests. Five search chains accepted zero candidates. The front
SHA-256 is
`cb03e9146f0830f3623fe168dd2e899562688d67a46037bd14cd9e415bfdf27c`; the
saved JSON SHA-256 is
`9352e83421adae3defb2faac461ae237519a861c71e134820e642d3ba27efdd5`. The
front retained the unchanged baseline. No alternative candidate was produced,
so there was no changed candidate to replay or test for source staleness. This
does not show that a better build is unavailable and does not calibrate combat
damage.
