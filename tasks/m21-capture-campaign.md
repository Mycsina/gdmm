# M21a — Capture campaign, tooltip-multiplier resolution, roll corpus, mechanics matrix

- **Track**: B (owner-in-the-loop) + A (ingestion tooling)
- **Status**: not started
- **Depends on**: game access (owner), `gdmm import-save` (M11), ledger (M4), coverage (M1), roll modes (M11)
- **Blocks**: nothing (feeds M21b interpretation and future evaluator fixes)
- **Owner decisions (locked)**: screenshots for extraction (owner captures,
  tooling extracts); FULL 11-state protocol (not the minimal set); v11 save
  crack is the FIRST work item of this milestone (fresh captures will be
  v11-layout).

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
5. **v11 save crack** (FIRST — owner locked): the level-100 Sorcerer's save
   is v11-layout and import-save rejects it; every fresh capture will be
   v11. Crack the v11 inventory block (item encoding per slot, affix/addon
   attachments, seeds) so `gdmm import-save` handles v11 saves. This is a
   standalone sub-task runnable in parallel with the other M21a tooling.
   **Graduated success criteria** (byte-exactness is NOT a prerequisite —
   it only makes sense if unknown fields, padding, checksums, record
   ordering, scrambling state, and version metadata are fully preserved):
   1. **Parse success**: all v11 equipped + inventory items decode.
   2. **Semantic success**: items, affixes, components, augments, seeds
      round-trip semantically.
   3. **Non-destructive patch success**: modifying one known item preserves
      all unrelated bytes/fields.
   4. **Byte-exact success**: untouched parse-and-write reproduces the
      original file.
   The agent is useful at levels 1-2. ALSO: preserve a corpus of original
   v11 save files and decoded summaries (results/v11-corpus/) so a
   plausible-but-wrong parser cannot silently pass against its own
   serializer (decode summaries are reviewed independently of the codec).

## Scope (Track B — owner provides)

- The capture bundle per docs/capture-protocol.md (minimum decisive set
  first: naked, equipped, +lightning, +alldmg, +spirit, +skill, +flatmod,
  +conv-global, +conv-local, toggle, form).
- 100-300 observed roll values (screenshots or transcription; the protocol
  template supports both).
- Saves for each state.

## Acceptance

- A capture bundle exists: manifest + saves + screenshots, fingerprint-valid.
- `compare-capture` runs on the bundle and produces the table; the
  multiplier gap is **resolved, or narrowed to explicitly named unresolved
  terms** — no fitted residual constant permitted. If resolution requires
  information the game does not expose, the report names the unresolved
  terms precisely (that is a legitimate outcome, not a failure).
- Roll corpus ≥100 observations with the four-analysis verdict.
- `docs/mechanics-matrix.md` published with the capture column filled.
- No empirical value is ever inferred or fabricated: any field the owner
  has not supplied is reported as pending, never guessed.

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
