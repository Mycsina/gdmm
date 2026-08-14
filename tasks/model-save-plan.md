# Plan: model correctness, save crate, and the evaluation backbone

SUPERSEDED on 2026-08-14 by tasks/m23.md (owner milestone spec). The
task mapping lives in tasks/m23-carryover.md. This file stays as the
record of the fact-finding reports.

Status: FOR VERIFICATION BY THE OWNER. No task starts until the owner
approves this report.

Date: 2026-08-14

## 1. Purpose

This report lists the tasks for the next working period. It also lists the
dependencies between tasks and the files that two tasks share. The owner
verifies this report before any task starts.

The previous period caused agents to edit the same files at the same time.
This report prevents that with a fixed execution order and a file-owner rule.

## 2. The language rule

All text that a user sees must follow Simple English (STE). This includes:

- CLI help text, notes, and errors
- `docs/user-guide.md` and the README
- All future user-facing text

The report follows the same rule.

## 3. Historical artifacts vs current work

"Historical" means: the work is done, the record stays, do not touch.
"Current" means: the item is open, work is planned.

| Area | Status | Where the record lives |
|---|---|---|
| DPS calibration, charge cycle | Historical | evidence/m22, KB 04 |
| Vindictive Flame mechanics | Historical | evidence/m22, KB 07 |
| Tier audit, lock-tier fix | Historical | evidence/m22 |
| Loot pool, GDIA export | Historical | evidence/m22, KB 09 |
| Optimize mode validation | Historical | evidence/m22 |
| Warm start, usability wave | Historical | evidence/m22, KB 09 |
| Tanky exploration | Historical | evidence/m22/tanky-report.md |
| Survival scenario model | Parked | KB 11 |
| Conversion E (tooltip min/max) | Current, deferred | KB 10 |
| `\|base\|*bonus/100` pool term | Current, deferred | KB 10 |
| Items 2, 3, 5, 8-12 of the open list | Current, this plan | KB 10, this report |

Historical artifacts in the code: the ignored CLI flags. `--dps-weight`,
`--survival-weight`, and `--baseline-*` are accepted but do nothing. The
"actives off" constraint is deprecated. Task 7 removes them.

## 4. Task list

| # | Name | Source |
|---|---|---|
| T1 | Granted skills, complete | Open list item 2 |
| T2 | Display deltas: Ascension, medal tier, attack speed, crit damage, leech | Open list item 3 |
| T3 | Attribute requirements | Open list item 5 |
| T4 | Spec I/O fixes | Open list items 8 and 9 |
| T5 | Archive life dimension | Open list item 10 |
| T6 | Simple English rewrite of CLI text | Open list item 11, new rule |
| T7 | Dedup and repo hygiene | Open list item 12 |
| T8 | gd-save crate: read, write, manipulate | New |
| T9 | Evaluation cache as interactive backbone | New, cache layer 2 |

## 5. Task details

### T1. Granted skills, complete

Goal: the model must describe every skill that items and sets grant, at the
correct level. The dual-wield grant is done and verified. The rest is not.

Files: `crates/gd-model/src/skills.rs`, `items.rs`.

Evidence: the game sheet excludes granted-skill damage. The model does the
same. The grants table itself must still be complete and correct.

Dependencies: none. Conflicts: shares gd-model files with T2 and T3.

### T2. Display deltas

Goal: close the known gaps between the model and the game:

- FoA Ascension, belt fire 85 vs 56
- Medal tier 84 vs 90
- Attack speed 155 vs 162
- Crit damage +7 vs +2
- Leech display, -25%

Each gap needs an in-game capture to arbitrate. The owner must do the
captures, or the task starts with a capture list.

Files: `crates/gd-model/src/skills.rs`, `items.rs`, `crates/gd-evaluator/src/build.rs`.

Dependencies: T1 first (same crate, one agent at a time).
Conflicts: shares gd-model with T1 and T3. Needs owner captures.

### T3. Attribute requirements

Goal: model the attribute requirements on gear (physique, cunning,
spirit), and make feasibility check them. This changes search results,
because some builds become illegal.

Files: `crates/gd-model/src/items.rs`, `crates/gd-evaluator/src/quality.rs`,
`crates/gd-search/src/search.rs` (attribute operator).

Dependencies: none. Conflicts: shares gd-model with T1 and T2, gd-evaluator
with T9.

Order rule: T3 must finish before T5 and T9. The archive and the cache sit
on the final model semantics.

### T4. Spec I/O fixes

Goal: two fixes to the spec pipeline.

- `--save` must write the build under the archive-balanced objective. Today
  it silently does nothing. Recovery is only possible via `--archive`.
- The seed spec must not carry both `devotions` and `devotion_stars`. The
  search accepts both; `gdmm build` rejects the pair. Choose one canonical
  shape and enforce it in one place.

Files: the save path in `crates/gd-cli/src/main.rs`, the spec
serialization in `crates/gd-model/src/build_spec.rs`, the warm-start path
in `crates/gd-search/src/search.rs`.

Dependencies: T4 before T8. The save crate writes specs in the canonical
shape that T4 decides.
Conflicts: shares main.rs with T6 and T7.

### T5. Archive life dimension

Goal: add a life (HP) dimension to the search archive. Today the archive
has no HP dimension, so the balanced objective cannot target HP. The tanky
exploration proved the need: the balanced selection found lower HP than
the owner's build.

Files: `crates/gd-search/src/archive.rs` (DIMENSIONS), `search.rs`, the
objective list in `crates/gd-cli/src/main.rs`.

Dependencies: T7 first (the objective list refactor), T3 first (model
semantics final). Conflicts: shares main.rs with T4 and T6.

### T6. Simple English rewrite of CLI text

Goal: all user-facing text in Simple English. This includes:

- The clap doc comments in `crates/gd-cli/src/main.rs`. 83 lines carry
  milestone codes such as M18, M21, M22.
- 13 printed strings with milestone codes.
- `suggest.rs` hints, the guide text, the mechanics-matrix header.
- `crates/gd-model/src/rotation_report.rs` line 151.
- `docs/user-guide.md` and the README (both are already clean).
- Re-generate `docs/mechanics-matrix.md`.

Then add a gate test: a test that scans all user-facing strings for
banned tokens (milestone codes, "should", "leverage", contractions).
The test fails the build when new text breaks the rule.

Files: `crates/gd-cli/src/main.rs`, `suggest.rs`, `rotation_report.rs`,
`docs/mechanics-matrix.md`.

Dependencies: none. Runs first.
Conflicts: main.rs is shared. The gate test protects later tasks.

### T7. Dedup and repo hygiene

Goal: remove the five duplications the audit found:

1. CLI enemy defaults (main.rs:674) must call
   `TargetProfile::preset("celestial")`.
2. gd-survival lib.rs:338 must use the same preset.
3. Test fixtures in bench.rs, delta.rs, hashes.rs use the preset.
4. rollcorpus.rs:74 must use `damage::TYPE_NAMES`.
5. Add `Objective::name()` and derive the CLI list from it.

Also remove the committed `.DS_Store` files and prune the large run
artifacts in `evidence/` (keep the reports, remove the dumps).

Files: gd-cli, gd-search, gd-evaluator, gd-model, gd-survival.

Dependencies: T7 before T5 (item 5 of the list is the objective list).
Conflicts: touches many crates, one line each. Do it early, when the tree
is quiet.

### T8. gd-save crate

Goal: a complete crate that reads, writes, and manipulates `player.gdc`
files. The agent report on the current reader gives the facts.

Current state:

- The reader is one module, `crates/gd-model/src/save.rs`. It decodes the
  header, blocks 1-17, gear, skills, mastery, attributes, devotion star
  names, and per-item roll seeds.
- The file version must be exactly 8. Blocks 5, 6, 7, 10, 12-16 are only
  shallowly walked. Stash and bag contents are parsed and then discarded.
- A test-only writer exists (save.rs:1092). It implements the full stream:
  key table, XOR-encrypted ints, byte-wise strings, block framing,
  in-place length patching, trailing state markers. No production code
  path writes `.gdc` bytes.
- Two seeds exist. The first four bytes, XORed with `0x55555555`, form
  the obfuscation key. Each item carries roll seeds: `seed`,
  `component_seed`, `augment_seed`, plus reroll counters.
- The save stores record paths and seeds only. It never stores resolved
  stat values.

Missing for read, write, and manipulate:

- A production writer (only the test writer exists)
- Full field-level decoding of blocks 5, 6, 7, 10, 12-16
- Full decoding of stash and bag contents
- Byte-exact round-trip verification: parse, write, compare
- A real corpus on disk at `results/v11-corpus/` (the directory does not
  exist yet)
- A policy for the obfuscation key: keep the original for byte-exact
  writes, or regenerate
- Semantics of the unknown fields, so re-encoding is safe
- A definition of the editable state: gear, skills, and points are
  decoded; quest state, UIDs, and stash contents are not
- A devotion layout decode. Only the star record names are captured.
- A manipulation model. Stat edits must re-roll via the seed engine, or
  change the seeds, because the save has no resolved values.

The manipulation model is the design core: changing an item's stats means
changing its seeds and re-rolling. The roll engine already exists, ported
from Item Assistant. The crate must call it on write.

Consumers to protect: `import-save`, `roll-corpus`, `compare-capture`,
`capture-rolls`, `dump-save`, `v11-corpus` in gd-cli; `rollcorpus`,
`rollengine`, and the roll-validation tests in gd-model. Warm-start does
not read saves. It reads the JSON spec that `import-save` produces.

The save crate closes the loop with GrimTools: a modified build becomes a
`player.gdc`, and the game and GrimTools load it.

Scope decision: extract the reader from gd-model into the new crate, or
keep the parser and add the writer in a new crate that wraps gd-model.
The report makes both viable. The extraction keeps one home for the save
format; the wrap keeps gd-model quiet. The owner decides in section 9.

Dependencies: T4 first (canonical spec shape). Conflicts: if the task
moves code out of gd-model, it must run after T1, T2, T3.

### T9. Evaluation cache as interactive backbone

Goal: change one parameter and get the new numbers without a full
rebuild. The agent report on the fold pipeline gives the facts.

Key finding: the incremental backbone already exists. `BuildDelta` in
`crates/gd-evaluator/src/delta.rs` decomposes the fold into four additive
slices: character, gear plus sets, skills, devotions. Each slice has a
dirty flag. One skill-rank change re-folds only the skills slice. One
gear change re-checks the gear-to-skill dependency map and marks the
skills slice dirty only when the map changed. The ablations and the gear
beam in gd-search already use it.

Current state:

- The three memo caches in `cache.rs` key by the full build hash. One
  changed rank misses all three and re-folds everything.
- The folded base is target-independent, but an enemy-setting change
  re-folds it. That is structural waste.
- `fold_sources` is additive per source and sums exactly to the full
  fold, but it is not cached.
- The hash layer has per-slot Zobrist gear hashes and per-subsystem
  signatures. These are ready-made cache keys.
- `roll_mode` and the imported slot rolls are NOT in the hash or the
  signature. Cache keys must add them, plus a model-version fingerprint,
  so a model change can never return stale results.

The work:

- Expose `BuildDelta` as the mutation API for the interactive tool
- Cache the target-independent base separately from the per-target DPS
  passes. An enemy change then re-runs only the DPS passes.
- Cache per-source contributions, keyed by their component lists
- Add roll mode, imported rolls, and a model fingerprint to every key
- Add a persistent on-disk layer, like the data store cache
- Guard composition with the existing exact verification: signatures,
  base compare, combat compare, ledger zero-residual

Feasibility verdict: feasible. The remaining per-change work is the DPS
pipeline itself, which is smaller than the full fold it replaces.

Files: `crates/gd-evaluator/src/delta.rs`, `cache.rs`, `hashes.rs`,
`build.rs`, `ledger.rs`.

Dependencies: T3 and T5 first (model semantics and dimensions final).
Conflicts: shares gd-evaluator with T3.

## 6. Execution order

The order keeps one agent in each crate at a time. It also keeps the
shared cargo target directory free of concurrent builds.

Phase 0: T6. The gate test then protects all later text.
Phase 1: T1, then T2. One at a time in gd-model. T2 waits for owner
captures.
Phase 2: T3. The model and the constraints become final.
Phase 3: T7, then T5, then T4. The refactor first, the dimension second,
the spec fixes third.
Phase 4: T8. The save crate. It needs the canonical spec shape from T4.
Phase 5: T9. The cache backbone on the final model.

Two tasks never share a crate in the same phase.

## 7. Operational rules

- One build at a time. Concurrent worktrees poison the shared cargo
  target directory. A phase ends with a clean gate.
- A task that touches main.rs does the full gate: 596 fast, 643 full,
  fmt, and the new STE test.
- Every phase re-checks the KB acceptance anchors before merging.

## 8. Deferred items

- Conversion E: tooltip min/max range, -11/-13.6%
- `|base|*bonus/100` pool term: the sheet line residual, -9.8%
- Survival battle-model redesign (parked, KB 11)
- Search resume from a checkpoint (cache layer 3)
- HTML viewer / export page

Deferred items explained in detail (open list item 6):

- Seed-driven pooled evaluation. The `--item-pool` search restricts gear
  to the items the owner owns. Each owned item carries its real roll
  seeds. The search evaluates with nominal rolls. A pooled build must
  show its true dps under the seeds of its items. The owner's real gear
  already beats the stash with nominal rolls. With real seeds, the
  comparison can shift.
- Base charge count without Ulzuin's Chosen. The model parses
  `cooldownCharges`: Grenado has 1 base charge, Ulzuin's Chosen grants 2
  more, so 3 charges total. This matches the game sheet's burst cycle.
  What is not verified: the base count of 1 on a character without
  Ulzuin's Chosen. One in-game capture settles it. The owner must do the
  capture.
- Rotation-mode sheet line. The `gdmm build --rotation` output prints
  0.0 on the sheet-mode DPS line. The sheet formula is not implemented
  under rotation mode. The fix is small.

## 9. Questions for the owner

1. Confirm the task order in section 6.
2. Confirm that T6 runs first and adds the gate test.
3. Confirm that T3 (attribute requirements) changes feasibility, so
   search results will change.
4. Confirm the gd-save scope: full round-trip write support is a large
   task. Choose one split: extract the reader from gd-model into the new
   crate, or wrap gd-model and add the writer only.
5. T2 needs captures. Which captures can you make this week?
6. The Grenado showcase chains ran about 240 seconds each. The report
   corrects the earlier "600 seconds" figure.
7. Confirm the T9 reframing: the incremental backbone (`BuildDelta`)
   already exists. The task exposes it, adds the cache layers, and adds
   persistence. This is smaller than the original scope.
