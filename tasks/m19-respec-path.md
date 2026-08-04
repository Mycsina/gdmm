# M19 — Construction/respec path (devotion), then leveling support

- **Phase**: 3
- **Status**: not started
- **Depends on**: M10 (final-layout devotion search produces the layouts
  this milestone must realize)
- **Blocks**: nothing
- **Gate**: no — explicitly does NOT block the final-layout optimizer
  (M10). It is useful output, not build-quality work.

## Context

From the review: rename "leveling path" — a devotion construction/respec
sequence is NOT a complete leveling path. This milestone is the devotion
sequence: given a legal final layout, produce a valid allocation order
(BFS or A* over legal prefixes). A proper leveling path additionally needs
level-dependent gear availability, skill progression, faction access, and
temporary builds — explicitly out of scope here.

## Scope

1. **Construction search**: from zero devotion points, find a sequence of
   star allocations reaching the final layout where every prefix is legal
   (affinity budget respected at each step; completed-constellation
   self-affinity rule from M10 honored). BFS over star-state prefixes;
   A* if BFS is slow (heuristic: remaining stars requiring affinity).
2. **Respec sequences**: if the final layout is not reachable by pure
   additions from the user's current layout, emit a minimum-edit sequence
   of removals/additions (removal legality per M10; the in-game respec
   cost/cooldown is informational output, not a constraint).
3. **Output**: `gdmm path <spec> [--from-layout ...]` prints the ordered
   sequence (star names + costs + running affinity); a test verifies every
   prefix is legal and the sequence terminates at the final layout.
4. Unreachable layouts are reported with the blocking affinity (no silent
   "impossible" — the layout search in M10 gets this feedback to prune).

## Non-goals

- No full leveling path (gear availability, faction access, temporary
  builds, level-by-level skill plans).
- No search-quality work (M8/M13).
- No changes to the devotion layout optimizer.

## Read first

- `ROADMAP.md` milestone 19; `SYSTEM.md` §8 item 3, §10 item 7
- M10 deliverable (final-layout semantics, removal legality), devotions
  data structures: `crates/gd-model/src/devotions.rs`

## Acceptance criteria

- For every M10 fixture layout: a valid prefix-legal construction sequence
  exists and is emitted; test walks the sequence through the legality
  checker.
- A respec case (layout B from layout A with shared stars) emits a legal
  edit sequence and hits B exactly.
- Unreachable layouts produce a blocking-affinity report, not a crash.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- path fixtures/devotion-layout-A.json
cargo run --release -- path fixtures/devotion-layout-A.json --from-layout fixtures/devotion-layout-B.json
cargo clippy --release
```

## Report back

Search algorithm chosen (BFS/A*), sequence examples, unreachable cases
found (these feed back into M10 pruning), and an
`OPTIMIZER_PROGRESS.md` entry (new output command).
