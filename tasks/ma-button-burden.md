# A — Button-burden complexity model (replaces `--actives`)

- **Phase**: 1
- **Status**: not started
- **Depends on**: M9 (harness — the model's effect on build quality must be
  measurable before it is adopted)
- **Blocks**: M13 (`low-button-count` repair operator), M16 (rotation uses
  the same classes)
- **Gate**: no — but must land before M13 so ALNS's repair pool and the
  objective it optimizes already include playability

## Context

From the review (original item 11): the current `--actives` classifier
counts press-to-cast skills, default-attack replacers, and toggles
together. These have very different player costs:

- toggle activated once
- held/default-attack main skill
- regular rotation button
- infrequent debuff
- movement skill
- reactive defensive button
- temporary transformation
- potion/consumable
- auto-cast proc

The official item-skill documentation itself distinguishes rotation,
emergency, and aura skills (ref [7]). Compute: rotation buttons, setup
toggles, reactive buttons, movement buttons, estimated actions per minute,
buff maintenance frequency, ground-targeted skill count. Make complexity a
soft objective or user constraint (examples): max 4 regular rotation
buttons; at most 1 ground-targeted maintenance skill; movement skill
required; reactive buttons ignored; toggles ignored after setup.

## Scope

1. **Classification**: extend/replace `is_active_skill` with a
   `ButtonClass` enum (Toggle, HeldMain, Rotation, Debuff, Movement,
   Reactive, Transformation, Potion, Proc) — derive from skill type +
   record fields (mana cost, cooldown, duration, movement fields,
   transform fields); fall back to the current classifier's families where
   records are ambiguous (document each mapping; M1 coverage helps).
2. **Metrics**: per build — rotation button count, setup toggle count,
   reactive count, movement count, estimated APM (from M7/M16 rate models;
   approximate until M16), buff maintenance frequency (duration/cooldown
   ratio), ground-targeted count.
3. **Constraint/objective surface**:
   - constraint: `--max-rotation-buttons N`, `--max-ground-targeted N`,
     `--require-movement-skill`, `--max-apm N`
   - soft objective term: `complexity_waste` style penalty (mirror the
     overcap-waste pattern from the committed soft-constraint work) for
     unconstrained modes
   - deprecate `--actives` (keep parsing it, map onto the new classes,
     document in `OPTIMIZER_PROGRESS.md`)
4. Search: constraints feed `BuildConstraints`/`ConstraintReport`; the
   init/fill/mutate paths respect them (analogous to the existing actives
   range enforcement); `print_result` shows the metrics block.

## Non-goals

- No rotation scheduler (M16) — APM is approximate here.
- No survival interplay (M17).
- No ALNS (M13) — only the constraint surface it will consume.

## Read first

- `ROADMAP.md` milestone A + ref [7]; `SYSTEM.md` §5 (constraints),
  §8 item 2
- `crates/gd-model/src/skills.rs` (is_active_skill, classifier tests),
  `quality.rs` (actives_range, ConstraintReport, overcap_waste pattern),
  `search.rs` (init/fill/mutate actives enforcement)

## Acceptance criteria

- Every previously-classified active skill maps to exactly one
  ButtonClass; the deprecated `--actives` counts equal the sum of the
  classes it mapped to (mapping table test).
- `--max-rotation-buttons 4` rejects a 5-rotation-button build; the soft
  APM term moves rankings without changing feasibility.
- A movement-skill requirement is satisfiable only by builds with a
  movement-classed skill (fixture).
- M9 benches: `--max-rotation-buttons` variants of restricted instances
  included.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- build <spec>          # metrics block printed
cargo run --release -- search 2 5 --skill grenado --max-rotation-buttons 4 \
  --seconds 30
cargo clippy --release
```

## Report back

ButtonClass mapping table (type → class → source fields), metrics block
format, constraint/soft-term semantics, deprecation behavior of
`--actives`, and an `OPTIMIZER_PROGRESS.md` entry (constraint surface
change).
