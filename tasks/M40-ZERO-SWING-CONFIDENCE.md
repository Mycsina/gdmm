# M40 — distinguish zero filler swings from missing filler support

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: IMPLEMENTED / GATES-PASSED; integrated on `main` via `eda5e04`

Owner authorization: separate confidence work after the M39 pilot. M39 remains
`SEARCH_PERF` and `EVIDENCE`; this task does not change its scope or evidence.

## Why now

[the GD wiki](../../knowledge/09-gdmm-architecture.md#search-performance-findings-m39-integrated) records a practical Grenado baseline with
a valid four-row filler plan and simulator stream, but zero executed filler
swings. The three granted WPS rows were classified unsupported because the
zero stream did not publish outcomes. The reason then incorrectly claimed
`--no-filler` disabled the stream, and the product withheld improve before
search.

## Decision/question

Can the evaluator report an explicit, deterministic zero WPS outcome when a
valid filler plan and simulator stream execute zero swings, while keeping
unknown or absent filler outcomes fail-closed?

## Impact classes

`CONFIDENCE`, `INTERACTION`, `SEARCH_COVERAGE`, `PERSISTENCE`, `EVIDENCE`.

## Preflight

- Current behavior: the simulator retains `Some((interval, 0))`, but the
  rotation result only publishes filler outcomes for a positive attack rate;
  a non-WPS-main grant therefore becomes Unsupported. Positive outcomes are
  Approximate. Static and disabled-filler WPS outcomes are Unsupported.
- Relevant code: `gd-rotation/src/lib.rs` (`Simulation`, `FillerPlan`, result
  construction); `gd-evaluator/src/procstream.rs` (`FillerStreamOutcomes`);
  `gd-evaluator/src/build.rs` (`grant_reports` and leech exclusions);
  `gd-evaluator/src/confidence.rs`; `gd-search` candidate confidence gates;
  `gd-cli/src/portfolio.rs` checkpoint identities.
- Invariants: `INV-EVAL-01`, `INV-EVAL-04`, `INV-EVAL-05`, `INV-SRCH-01`,
  `INV-INT-01`, `INV-INT-02`, `INV-INT-03`, `INV-EPI-02`, `INV-EPI-03`,
  `INV-ENG-05`.
- Evidence: M39 pilot report, current source, and current semantic-version and
  portfolio identity code. No owner evidence is inferred.
- Exact gap: a known zero-swing stream is collapsed into a missing outcome.
- Planned files: rotation and evaluator outcome/report code and focused tests;
  confidence/search regression tests; evaluator semantic version and its
  current architecture reference; this brief, `STATE.md`, and an M40 evidence
  report.
- Semantic impact: confidence/status and product gating only; evaluator
  numeric outputs, game legality, policy, and ranking remain unchanged.
- Required gates: focused rotation, evaluator, confidence/search, and portfolio
  identity tests; bounded improve smoke on each of the three checked-in `.gdc`
  fixtures; format, workspace check, and focused Clippy.
- Non-goals: M39 performance measurements or code, numeric evaluator formulas,
  legality, policy, ranking, search operators, and owner/live calibration.
- Stop conditions: any required numeric, legality, policy, or ranking change;
  a zero outcome without both a valid plan and simulator stream; or a missing
  WPS row becoming trusted after positive swings.

## Scope

- Publish an explicit zero filler report/outcome when a valid filler plan and
  simulator stream exist but execute zero swings.
- Mark matching granted WPS rows Evaluated with `proc_dps = 0`; retain
  Approximate for positive filler swings.
- Preserve Unsupported for no/disabled filler plan, static non-WPS-main WPS,
  and a missing WPS outcome despite positive swings.
- Ensure zero WPS outcome rows are recognized by the leech exclusion path.
- Bump evaluator semantics from v11 to v12 because the evaluation report,
  confidence, and persisted semantic identity change. Keep numeric and fixture
  values unchanged; invalidate old local/archive checkpoints through the
  semantics identity embedded in their exact assumptions.

## Acceptance

- A deterministic zero-swing test proves a valid stream reports filler count
  zero and a matching grant as Evaluated with zero DPS.
- Positive-stream and missing-plan/missing-row tests retain Approximate and
  Unsupported behavior respectively; static non-WPS-main remains Unsupported.
- Confidence/search tests prove only the known-zero case clears the prior
  unsupported confidence gate.
- Existing portfolio checkpoint identity checks reject identities whose
  evaluator semantic identity differs. No separate confidence-classifier ID
  is needed if the v12 semantics identity covers every replay route.
- The three checked-in saves report exact exit status, baseline confidence
  gate outcome, and whether search starts under the same bounded smoke budget.
- Numeric DPS, legality, policy, rank ordering, serialized schemas, and data
  fingerprints remain unchanged. Evaluator semantic identity becomes v12;
  checkpoint/archive assumption identities change and old v11 records cannot
  replay. No numerical fixture is repinned.

## Evidence output

[the GD wiki](../../knowledge/12-key-mechanics.md#current-source-status-2026-09-27), separating observation,
interpretation, decision, and remaining unknowns. Preserve the M39 pilot as
historical evidence.

## Results

- A valid filler plan and completed zero-swing stream now publish an explicit
  zero report/outcome. Matching grants are `Evaluated` with `proc_dps: 0.0`;
  positive swings remain `Approximate`, and missing plans/rows remain
  `Unsupported`.
- Zero-swing outcomes are consumed by the leech exclusion path, so a WPS that
  had no opportunity does not retain an unsupported leech marker. Missing rows
  after positive swings retain that marker.
- `EVALUATOR_SEMANTIC_VERSION` is v12. Numeric evaluator fixtures and
  projections were not repinned; the rotation regression compares DPS,
  rotation DPS, and leech numerics to the same schedule with filler disabled.
  Checkpoint rejection is tested against a persisted v11 identity.
- All three checked-in save fixtures passed the documented hypothetical
  nominal route under the same 1-second / 5-request portfolio cap: exit 0,
  baseline confidence accepted, portfolio output reached, zero improvements.
  Exact-owned improve remains unverified because the owner fixture's inventory
  envelope has 32 unresolved rows and correctly fails closed.
- Focused evaluator, rotation, search confidence, and stale-checkpoint tests
  passed 1/1 each; the live CLI confidence suite passed 4/4. Formatting,
  workspace check, focused Clippy, and diff checks passed.
- See [the GD wiki](../../knowledge/12-key-mechanics.md#current-source-status-2026-09-27) for observations, exact commands,
  gate counts, and remaining limits.

## Handoff

Record commit SHA, impact classes, invariants, changed files, exact gate counts,
three-save smoke outcomes, numeric and identity disposition, limitations,
remaining owner evidence, and `MERGE` / `DO_NOT_MERGE` / `WAITING_FOR_EVIDENCE`.

## Integration and GUI smoke — 2026-09-21

Current `main` (`12cfc683`) descends from the implementation commit
`eda5e04`, so the integration-pending status above is superseded. During the
M38/M41 live acceptance run, the current release GUI loaded installed Steam
data and imported `sorcerer_v11_fixture.gdc` with Grenado in hypothetical /
nominal mode. Three bounded searches reached Results, so this fixture did not
hit a baseline confidence rejection under the exercised requests. Each result
had zero alternatives. The GUI run did not show filler outcome rows and does
not add evidence for the zero/positive/missing WPS classification itself; the
focused M40 and CLI evidence above remains the direct proof for that behavior.
