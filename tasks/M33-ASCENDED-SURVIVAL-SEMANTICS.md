# M33 — Ascended gear and survival semantics

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: COMPLETE; implementation and integration gates passed

## Why now

Grim Dawn v11 character saves carry a distinct GDX3 Ascended gear-bonus
record. Import preserves that record, but the canonical `Build` drops it, so
evaluation, policy, persistence, and search cannot preserve the equipped item.
The current survival optimizer also omits modeled static-proc healing from its
sustain projection and drops its documented DPS tie-break.

## Decision/question

Represent the game's one equipped-item Ascended record as a dedicated build
field and preserve its semantics and identity through every production path;
make survival sustain and ranking agree with the existing evaluator contracts.

## Impact classes

`DATA MODEL LEGALITY POLICY EVALUATION CONFIDENCE RANKING SEARCH_COVERAGE PERSISTENCE INTERACTION EVIDENCE`

## Invariants

- `INV-SEM-01`, `INV-SEM-03`, `INV-SEM-05`
- `INV-EVAL-01`, `INV-EVAL-02`, `INV-EVAL-03`, `INV-EVAL-04`, `INV-EVAL-05`
- `INV-SRCH-01`, `INV-SRCH-04`, `INV-SRCH-09`, `INV-SRCH-10`
- `INV-INT-01`, `INV-INT-02`, `INV-INT-03`, `INV-INT-04`
- `INV-EPI-01`, `INV-EPI-02`, `INV-EPI-03`, `INV-EPI-04`
- `INV-ENG-01`, `INV-ENG-03`, `INV-ENG-05`

## Read set

- `STATE.md`, `SYSTEM.md`, `docs/INVARIANTS.md`
- build specification, validation, policy, roll, inventory, and transfer models
- evaluator fold, source, cache, hash, delta, ledger, and survival paths
- CLI import/build/optimize/gear-advice and search archive/kernel paths
- current Steam build `24825149` data and v11 save parser tests
- accepted Steam Cloud Grenado survival reports and traces

## Write set

- `crates/gd-model`
- `crates/gd-evaluator`
- `crates/gd-survival`
- `crates/gd-search`
- `crates/gd-session`
- `crates/gd-cli`
- current control-plane and evidence documents

## Inputs/evidence

- Owner decision: the game character-save layout is authoritative. It has one
  dedicated Ascended record per equipped item.
- Installed data fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`
  exposes 989 reachable Ascended leaves with additive, skill-level,
  skill-modifier, and life-leech payloads.
- The transfer-stash-only second two-handed field has no game-backed selection
  rule. Preserve it as physical inventory metadata; do not evaluate it.
- Existing survival traces establish the ranking behavior and resistance-floor
  results. They are evaluator evidence, not live-game calibration.

## Current behavior and exact gap

- v11 save parsing and CLI import read `ascended_name`; `GearChoice` and all
  downstream identities omit it.
- Ascended leaves are currently misclassified as possible prefix/suffix values
  in some legality and farmability paths.
- Imported roll reconstruction correctly consumes only base/prefix/suffix
  randomness; Ascended jitter is zero and must not consume roll-stream values.
- Static survival leech uses main-skill damage but omits the evaluator's modeled
  static proc stream.
- Feasible `OptimizeRank` stores zero for the documented DPS tie-break.

## Scope

- Add a per-slot dedicated Ascended selection to canonical `GearChoice`.
- Parse, print, serialize, hash, cache, compare, freeze, validate, fold, explain,
  retain, and round-trip that field through production workflows.
- Fold additive/global payloads as gear sources and retain target-scoped skill
  modifiers in the existing item-skill-modifier path.
- Keep ordinary prefix/suffix selection separate from Ascended selection.
- Preserve Ascended on search mutations and physical gear advice.
- Include modeled static-proc direct healing in static survival sustain.
- Restore DPS as the final feasible survival tie-break.
- Bump evaluator semantic identity and supersede affected current evidence.

## Non-goals

- Infer or evaluate the unverified transfer-stash `Ascended2H` field.
- Search for newly generated Ascended affixes.
- Add target life-leech resistance without game evidence.
- Change the no-heal TTW objective, resistance floors, search topology, or
  survival/live-calibration confidence.

## Acceptance

- The deterministic v11 parser/import fixture emits one dedicated Ascended path
  and the installed-data acceptance fixture evaluates a valid base plus
  Ascended leaf. The current Steam Cloud corpus has no nonempty equipped
  Ascended field, so raw owner live-save E2E is unavailable and no live
  calibration is claimed.
- Dedicated Ascended identity survives canonical archive/spec round-trip,
  hashes distinctly, invalidates caches, appears in delta/ledger output, and is
  frozen by policies unless explicitly mutable.
- Central legality accepts only known, level-valid, table-compatible Ascended
  leaves on eligible bases; ordinary prefix/suffix rules remain unchanged.
- Imported roll replay is unchanged by adding a zero-jitter Ascended record.
- Static survival includes exactly the modeled static-proc healing already
  produced by the evaluator and keeps unsupported exclusions explicit.
- Equal survival vectors prefer the higher-DPS feasible build.
- Full and incremental evaluation agree for an Ascended-only delta.

## Stop conditions

- Character-save evidence contradicts the single dedicated-field model.
- Correct implementation requires selecting the unverified transfer-only
  `Ascended2H` field.
- Work expands beyond the declared impact classes.
- A headline mechanic becomes silently trusted without adequate confidence.

## Gates

- Focused model, evaluator, survival, search, session, and CLI tests.
- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --all-features`
- `cargo nextest run --release --profile fast`
- `cargo nextest run --release --profile full`
- workspace doctests

## Evidence output

[the GD wiki](../../knowledge/12-key-mechanics.md#ascended-items-and-survival-objective-boundary)

## Handoff

- Commit: atomic M33 implementation commit; final SHA recorded by the integration owner.

Impact classes: `DATA MODEL LEGALITY POLICY EVALUATION RANKING
SEARCH_COVERAGE PERSISTENCE INTERACTION EVIDENCE`.

Files changed: `crates/gd-model`, `crates/gd-evaluator`, `crates/gd-survival`,
`crates/gd-search`, `crates/gd-session`, `crates/gd-cli`, current control-plane
documents, M33 evidence, and installed-data acceptance fixtures.

Invariants: `INV-SEM-01`, `INV-SEM-03`, `INV-SEM-05`; `INV-EVAL-01` through
`INV-EVAL-05`; `INV-SRCH-01`, `INV-SRCH-04`, `INV-SRCH-09`, `INV-SRCH-10`;
`INV-INT-01` through `INV-INT-04`; `INV-EPI-01` through `INV-EPI-04`;
`INV-ENG-01`, `INV-ENG-03`, `INV-ENG-05`.

Evidence: installed build `24825149`, fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`; v11
parser/import fixtures; deterministic nonempty Ascended evaluation fixtures;
accepted Grenado survival reports; no current Steam Cloud save with equipped
Ascended.

Gates: `cargo fmt --check`; `cargo clippy --workspace --all-targets
--all-features`; fast nextest `1184 passed / 68 skipped / 2 slow`; full
nextest `1246 passed / 6 skipped / 10 slow`; workspace doctests `9 bins / 0
tests / 0 failures`.

Semantic disposition: evaluator semantic identity is
`gd-evaluator-semantics-2026-09-09-v11`; Ascended changes evaluation and
identity, survival sustain, and feasible ranking. Ordinary search coverage
preserves imported Ascended records without generating new ones.

Limitations: the transfer-stash-only second two-handed field remains
fail-closed metadata; unsupported healing channels, target life-leech
resistance, DoT/pet healing, retaliation-leech eligibility, and ADCTH above
100% remain explicit limits. Raw owner live-save Ascended E2E is unavailable;
no live calibration is claimed.

Recommendation: `MERGE`.
