# M23 A3 — Mechanics confidence: phase 2 wiring (classification + explain)

Status: IMPLEMENTED (branch `m23/a-conf`, phase 2 continuation of fe6be35).
Owner evidence: none blocking; the three A2 capture requests are the
documented evidence for the Approximate levels.
Task: `tasks/m23.md` §5 A3, phase 2.

## 1. Scope

Phase 1 (`crates/gd-evaluator/src/confidence.rs`) built the ordinal
framework (five levels, Relevance, ComponentConfidence, ConfidenceReport,
combine semantics, 16 tests). Phase 2 classifies the major evaluation
components of a build, attaches the report to the explain/ablation
candidate surface, and renders the confidence block in `gdmm explain`.

Confidence is metadata: no evaluation output, cache key, or rank term
changed, so no EVALUATOR_SEMANTIC_VERSION bump, no fixture repin, and no
OPTIMIZER_PROGRESS.md entry (per the semantic-change discipline).

## 2. Classification (component -> level -> evidence)

| Component | Level | Evidence |
|---|---|---|
| cooldown charges, Grenado with Ulzuin rank 0..15 | CaptureValidated | P0-A pinned curve 1/2/2/2/3 (owner capture 2026-08-14, KB 04) |
| cooldown charges, any other main skill | RuleValidated | data-driven additive rule + per-level arrays, record/tooltip tests (P0-A audit) |
| charge cycle rate | Modeled | decompiled `Player::CalculateSkillDps` cast-gate; 0.19% cast-speed residual documented (KB 04) |
| damage pool skill-side bonus term (`|base| x bonus/100`, bonus = 0) | Approximate | A2 residual ledger, capture request 1 |
| Tempest tier2_13e star (+250% lightning) | Approximate | A2 residual ledger, capture request 2 |
| granted skills, explicitly unsupported (WPS under non-WPS main, when-hit procs, Other class) | Unsupported | A1 flags consumed verbatim (record/mechanic/relevance/reason) |
| granted skills, evaluated auto-cast procs | Modeled | A1 shared proc machinery, stream-derived trigger rates |
| granted skills, evaluated toggles/pressables/passives | RuleValidated | A1 folds/schedules like the native equivalent |
| crit damage display | RuleValidated (Minor, cancels) | A2 item 5: folded 2+5 = game +7% |
| life leech display | Modeled (Minor, cancels) | A2 item 5: folded pool 10.0%; game row not captured (capture request 3) |
| attack speed display | Approximate with the Tempest star, else RuleValidated (Minor, cancels) | A2 item 5: model 162 vs game 155 |
| survival magnitudes | Approximate | KB 11: evaluator-only, never capture-validated |
| conversion order | RuleValidated | A2 item 1: verified on the owner's build |
| rotation scheduler (rotation mode) | Modeled | expectation-based stream scheduling |

Cancels-in-relative: the display components only. They are display-only
diagnostics; no delta claim in the report depends on them.

## 3. Wiring

- `build_confidence_components` (confidence.rs): classifies one evaluated
  build from the evaluator, the build, the resolved main skill, and the
  BuildResult (its `grants` field is the A1 report, consumed verbatim).
- `relative_confidence_for_delta` (confidence.rs): the candidate pairing —
  a component with the same classification in the baseline and the
  candidate cancels in the delta; components present in only one report
  count. This is the baseline-relative semantic for candidate deltas.
- `AblationReport.confidence` (ablation.rs): the report the explain path
  renders now carries the ConfidenceReport (absolute + relative + flagged
  components).
- `gdmm explain` (main.rs): prints the `== confidence ==` block after the
  report header: `confidence: absolute X / relative Y`, then every
  approximate/unsupported mechanism as
  `record | mechanic | expected relevance | reason`, then the policy
  verdicts (FLAGGED / BLOCKED).

All new user-facing text is Simple English; the A1 grant reasons are
consumed verbatim (they are A1's data, not new text).

## 4. Owner-build verification (the imported spec with real rolls)

`gdmm explain fixtures/acceptance/sorcerer_ZP4m7YGZ.json` (static mode):

```
== confidence ==
confidence: absolute unsupported / relative unsupported
  approximate/unsupported mechanisms (record | mechanic | expected relevance | reason):
    records/skills/playerclass02/grenado1.dbr | damage pool skill-side bonus term | headline | ...
    records/skills/devotion/tier2_13e.dbr | damage pool: the game sheet excludes this star | headline | ...
    records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr | weapon-pool attack ... | headline | ...
    records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr | weapon-pool attack ... | headline | ...
    records/skills/itemskills/legendary/item_duelist.dbr | weapon-pool attack ... | headline | ...
    records/skills/itemskills/legendary/item_lightningchain_01.dbr | auto-cast proc (when hit) | headline | ...
    records/skills/itemskillsgdx1/legendary/stormfield.dbr | auto-cast proc (when hit) | headline | ...
    sheet display | attack speed display | minor | ...
    survival model | life / DA / armor magnitudes | supporting | ...
  BLOCKED: depends on an unsupported mechanism — ... (headline relevance): ...
  FLAGGED: depends on an approximate mechanism — ...
round-trip honesty: 231 states verified against a full re-evaluation — all consistent
```

Rotation mode binds the attack/crit procs: lightningsphere, pyroclasm,
conjurecinderwind leave the flagged list; the three WPS grants and the two
when-hit procs stay unsupported with the A1 reasons.

Relative semantic (demonstrated on the owner build, in-process): moving
one point between the two canister skills leaves every classified term
identical, so the delta's relative confidence is CaptureValidated while
the absolute stays Unsupported — a change that only touches validated
components keeps a high relative confidence even where the absolute is
approximate or unsupported.

## 5. Tests

New: 3 unit tests (gd-search ablation.rs), 1 live-data component test
(gd-search ablation.rs, GDMM_REAL_TEST-gated), 3 live-data CLI tests
(crates/gd-cli/tests/confidence.rs):

- `explain_report_carries_the_confidence_block`
- `unsupported_grant_surfaces_as_an_unsupported_component`
- `delta_relative_confidence_stays_high_while_absolute_is_approximate`
- `owner_build_confidence_classification_live_data` (GDMM_REAL_TEST-gated)
- `explain_prints_the_confidence_block_live_data`
- `owner_build_flags_every_unsupported_grant_live_data`
- `rotation_explain_keeps_evaluated_procs_out_of_the_flagged_list_live_data`

Phase-1 framework tests (16) unchanged and green.

## 6. Gates

- cargo check --workspace --all-targets: clean (one pre-existing warning
  in gd-model/src/rollcorpus.rs, not touched).
- cargo fmt --check: clean.
- clippy scoped to gd-evaluator/gd-search/gd-cli: no new warnings (the
  documented baseline `search` too_many_arguments remains).
- cargo affected run --release: 49 tests run, 49 passed (the new test
  file has no coverage data — collected before this branch — so the three
  CLI tests were run directly by name: 3 passed).
- explain honesty sweep (acceptance + 8 archetypes + devotion layouts):
  3 passed.
