# M21a — Capture campaign, tooltip-multiplier resolution, roll corpus, mechanics matrix

- **Track**: B (owner-in-the-loop) + A (ingestion tooling)
- **Status**: not started
- **Depends on**: game access (owner), `gdmm import-save` (M11), ledger (M4), coverage (M1), roll modes (M11)
- **Blocks**: nothing (feeds M21b interpretation and future evaluator fixes)

## Context

The reviewer's verdict: the ledger has zero internal residual, but the
captured game result still shows Grenado lightning ~44.8× in-game vs ~24.3×
model, a 354-point lightning-% gap (2607 vs 2253), and unidentified
`SkillAttributeAccumulator` bonus entries. This is more significant than any
search plateau: a systematic multiplier error changes every item and skill
ranking. No further constant fitting — decompose until the missing
contribution has a record, engine, or state-dependent explanation.

## Scope (Track A — tooling, autonomous)

1. **`gdmm compare-capture <manifest>`**: reads a capture manifest
   (docs/capture-protocol.md schema), imports each state's save, runs the
   ledger, and emits the per-term model-vs-game table (exact columns from
   the protocol doc). Validates the manifest (fingerprint match, state
   discipline fields present). Emits JSON + rendered table.
2. **`gdmm capture-rolls <manifest>`**: extracts the `rolls_observed`
   entries into the roll corpus (extends M20's rollcorpus collector;
   corpus gains observed-value rows).
3. **Roll analysis**: with ≥100 observed rolls, test uniformity within the
   published range, quantization, same-item cross-stat correlation, and
   seed-dependence (independent vs sequential draws per stat family) —
   the four questions from the review; output a verdict document.
4. **Mechanics/confidence matrix** (`docs/mechanics-matrix.md`): generated
   from M1 coverage output + M5 archetype statuses + this campaign's
   results. Row per mechanic: supported / partial / unsupported; column:
   source (data rule / unit test / in-game capture / none). Skeleton
   buildable today; campaign fills the capture column.
5. **v11 save crack** (conditional — owner answer): the level-100
   Sorcerer's save is v11-layout and import-save rejects it; fresh captures
   will be v11. If approved, crack the v11 inventory block first so the
   campaign's saves import.

## Scope (Track B — owner provides)

- The capture bundle per docs/capture-protocol.md (minimum decisive set
  first: naked, equipped, +lightning, +alldmg, +spirit, +skill, +flatmod,
  +conv-global, +conv-local, toggle, form).
- 100-300 observed roll values (screenshots or transcription; the protocol
  template supports both).
- Saves for each state.

## Acceptance

- `compare-capture` runs on the bundle and produces the table; every
  difference is either zero or has a named cause (record/engine/state).
- Roll corpus ≥100 observations with the four-analysis verdict.
- `docs/mechanics-matrix.md` published with the capture column filled.

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- compare-capture captures/sorcerer-lvl100/manifest.json
cargo run --release -- capture-rolls captures/sorcerer-lvl100/manifest.json
cargo run --release -- coverage   # matrix source
```

## Report back

Files touched; the compare table (paste); the multiplier verdict (resolved
or bounded to named cause); roll-analysis verdict; matrix updates;
OPTIMIZER_PROGRESS.md entry.
