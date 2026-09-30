# M47 — correctness-first test trim

Status: COMPLETE

## Why now

The default nextest run selected 1,344 tests, but that count mixes independent
algorithm checks with historical output locks and presentation assertions. The
owner wants tests of correct current algorithms, not preservation of an
unreleased implementation's old behavior.

## Decision/question

Which tests have a meaningful current correctness oracle, and which historical
or presentation checks can be removed without losing that proof?

## Impact classes

`EVIDENCE` only. A production behavior change or persisted-format change is a
stop/replan event.

## Invariants

`INV-SEM-05`, `INV-EVAL-04`, `INV-EVAL-05`, `INV-SRCH-01`, `INV-SRCH-04`.

## Read set

`STATE.md`, `SYSTEM.md`, `TESTING.md`, `.config/nextest.toml`, the relevant test
modules and their production entrypoints, and evidence cited by expected values.

## Write set

Test modules and test-only fixtures after reference checks; `TESTING.md` and
`STATE.md` for the resulting gate. Source comments may be corrected when they
claim obsolete evidence. No production behavior change.

## Inputs/evidence

The 2026-09-27 test audit found 1,415 discovered cases, 1,344 selected by the
default profile and 71 filtered. This is an inventory, not code coverage or
correctness evidence. Current game observations and independent mathematical
or exhaustive oracles are stronger than pinned gdmm output.

## Scope

Remove historical implementation-path, stale benchmark-output, and
presentation-copy tests. Retain tests that check current algorithm contracts
against an independent oracle or a necessary data-integrity boundary. Keep
internal parity tests only when they protect an actual alternate execution
path, and label their evidence as internal consistency.

## Non-goals

No automatic repinning, new game-mechanic claim, algorithm change, or invented
live capture. Do not delete a test just because it is old if it remains the
only proof of a current safety boundary.

## Acceptance

- Every deletion has an explicit reason and production-reference check.
- Current independent oracles and essential fail-closed boundaries remain.
- Focused tests, formatting, and the integrated accepted gate pass.
- Report the before/after test inventory and what the remaining suite proves.

## Stop conditions

The expected behavior lacks an independent source, a deletion removes the only
current contract check, or a production semantics change becomes necessary.

## Gates

Focused tests per edited crate, then the full accepted suite at integration.

## Evidence output

The integration handoff records observations, interpretation, decisions, and
remaining unknowns; no generated score is promoted to game truth.

## Integrated changes and limits

Historical evaluator-output tables, stale benchmark floors, strategy-usage
locks, presentation wording/shape checks, and an ignored test preserving known
static/rotation divergences were removed. Pet damage and crit checks now use
independent arithmetic; the pet parser case is a minimal synthetic structure.
Algorithm, legality, persistence, and essential integrity checks remain.

The full nextest profile now fails when the CrossOver game archive is absent,
enables nine previously environment-gated live tests, and selects five
data-dependent tests that previously leaked into the default suite. The
2026-09-27 discovered inventory moves from 1,415 to 1,338 cases; the final
inventory has 1,280 default matches, 1,336 full matches, and two ignored cases.
These counts are not correctness scores.

Current game sheet/tooltip and encounter calibration evidence is still absent.
`docs/capture-protocol.md` says the old Grenado sheet anchors have a different
data identity, while `crates/gd-evaluator/src/confidence.rs` still assigns
`CaptureValidated` to that charge curve. The obsolete test assertion was
removed; correcting the production confidence claim requires a separate
`CONFIDENCE` task. No production semantics or evaluator identity changed.

## Checkpoint verification — 2026-09-30

On integrated main `6eb0009`, the default release nextest run passed 1,280
tests with 56 skipped; the full release profile passed 1,334 with two ignored
tests skipped. Formatting, workspace Clippy (existing warnings), and doc tests
passed. A default-profile `LEAK` status reproduced for
`gd-app::product::tests::portfolio_budget_counts_candidate_evaluations_separately`
despite passing assertions; it did not reproduce in the full run. Read-only
tracing found only a local value and a saturating sum: this test starts no
thread or process and has no external handle to tear down. The diagnostic
remains unexplained; it was not suppressed and no speculative source fix was
applied. Successful nextest output was captured, so these pass counts do not
establish that every optional owner-save/transfer branch executed.
