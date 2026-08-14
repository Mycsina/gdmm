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
5. **Save-format delta work (was "v11 crack")** (FIRST — owner locked): the
   level-100 Sorcerer's save does not import; every fresh capture will be
   current-format. The "v11" label is our internal term and MUST NOT be
   assumed to mean archive version 11 or inventory-block version 11 — the
   public GDCX reference (Grim Dawn 1.2.1.6) documents archive version 8,
   inventory as block kind 3 version 4, stash as kind 4 version 6, and a
   version-11 block that is kind 16 (play summary). This is a
   **version-delta investigation, not blind reverse engineering**:

   1. **Audit the public references first** (before writing any parser):
      - **GDCX** (codeberg.org/alex-ilchukov/gdcx, MIT, Go, decode+encode):
        the strongest source — magic `GDCX`, archive header/versioning,
        decryption state, primitive serialization, numbered blocks,
        inventory/equipment/weapon-sets/stash, item (base/prefix/suffix/
        crafting bonus/illusion/seeds/component/augment/relic bonus/
        amount). Treat as a REFERENCE implementation, not a runtime
        dependency. If `go` is available, run it as an external oracle
        (decode → encode → compare; cross-check against gdmm's parser);
        if not, read the Go source as executable documentation.
      - **gd-edit** (Odie's editor, `gdc_reader.clj` Clojure DSL): second,
        older cross-check for field ordering, block framing, historical
        versions, unknown-field handling, decryption — two independently
        written parsers agreeing is strong evidence.
      - **Public decryption tools** (v1.1.9.1-era): validate the
        encryption stream and block framing only; too old for the current
        inventory structure.
   2. **Version/block dump**: before any change, print per save: archive
      version; per-block kind + block version; declared block size; start
      offset; end offset; decryption state before/after. Classify each
      bottle save by (archive version, block kinds+versions). Determine
      precisely what "our v11" actually is.
   3. **Verify gdmm's decryption stream** against the public
      implementations (seed → state → translation table).
   4. **Run GDCX against the v4 corpus AND the current-format corpus**;
      locate the FIRST structural divergence byte in current saves.
   5. **Port the known inventory/item schema** into explicit VERSIONED
      readers (archive v8: block kinds 1-17 with their versions, per
      GDCX); reverse-engineer ONLY the newly inserted/removed/reordered
      fields between the documented 1.2.1.6 format and the current
      format.
   6. **Preserve unknown bytes and block tails losslessly** (never guess
      their meaning; keep them on write).
   **Graduated success criteria** (byte-exactness is NOT a prerequisite):
   1. **Parse success**: current saves decode at the block level; equipped
      + inventory items parse.
   2. **Semantic success**: items, affixes, components, augments, seeds
      round-trip semantically.
   3. **Non-destructive patch success**: modifying one known item preserves
      all unrelated bytes/fields.
   4. **Byte-exact success**: untouched parse-and-write reproduces the
      original file (only meaningful if unknown fields, padding,
      checksums, record ordering, scrambling state, version metadata are
      fully understood).
   The agent is useful at levels 1-2. ALSO: preserve a corpus of original
   current-format save files and decoded summaries (results/v11-corpus/)
   so a plausible-but-wrong parser cannot silently pass against its own
   serializer; cross-validate summaries against GDCX's decode where
   possible.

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
