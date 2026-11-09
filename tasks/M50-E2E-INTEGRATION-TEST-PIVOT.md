# M50 — real E2E and integration test pivot

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: ACTIVE (updated 2026-10-09). Eighty-six test removals are integrated.
The previously recorded post-trim workspace gate ran against source `18e0117`
and failed fast: 121 passed, six failed, two ignored tests were skipped, and
1,145 tests were not run. The first full current-main release gate on source
`7897477137c41b4370f36ff1f9f6a4a22f70f81c` ran 1,272 tests: 1,255 passed,
17 failed, and 2 were skipped. The next gate on source
`2941fae430f716e4e067bfaa5fe954f1b405fc11` ran 1,269 tests: 1,268 passed,
one failed, and 2 were skipped. The latest full current-main release gate on
source `63b2894bdc87f8591b519bc7e7ffe1b161c4a913` passed: 1,269 passed, 2
skipped, and 0 failed. Both earlier failure records remain historical. The
latest gate record, input hashes, commands, and package proof are in the
[2026-10-09 final checkpoint](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).
Full gate outputs are in `/private/tmp/gdmm-m50-oct9-final-7897477.log`,
`/private/tmp/gdmm-m50-oct9-final-after-fixes-HEAD.log`, and
`/private/tmp/gdmm-m50-oct9-final-session-fixed-63b2894.log`. The GUI package
is at `target/release/gd-gui.app`; it was not launched. Earlier failure details
and logs remain in the [batch manifest](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

A focused debug-profile devotion fixture check was worker-reported as 1 passed,
0 failed, 0 ignored, and 2 filtered in 156.58 seconds; only the worker
transcript remains, with no raw log file. A debug archetype sweep was stopped
before its final summary; it produced no pass count or numeric calibration
claim. These focused runs provide no game-mechanics calibration. A later full
release-profile suite passed on source `63b2894`; that suite outcome also adds
no game-mechanics calibration.

The copied-save owned CLI run completed with no alternatives under evaluator
identity v14. Linked-modifier conversion numbers and confidence changes await
game-behavior investigation and measurement, per the owner's preference. M49
still has open GUI viewport and error-recovery checks,
diverse-build alternatives, and owner-capture evidence. See the linked M49
evidence and this file's batch manifest for exact results and proof limits.

The owner authorized reducing implementation-mirroring tests and prioritizing
real public-workflow E2E and integration checks without mocks. Test counts are
not quality or correctness scores. Exact cuts, retained proof, and pending
checks are recorded in [the batch manifest](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## Scope and contracts

Use public entrypoints with installed CrossOver game data and copied current
Steam Cloud saves. Keep original saves read-only; record source and copy hashes
before and after each run. Require `database.arz` for full-profile live-data
checks, fail closed when it is absent, and never turn a required check into a
skip. Do not write to the game or saves, access the network, or publish owner
data.

The active M49 B1 implementation is integrated on main as of `689ef8b`; batch
1 uses an isolated worktree. Preserve production behavior, evaluator identity,
and independent math, exhaustive, integrity, and real-data proof. Do not move
unit tests to another directory and call them integration tests.

## Acceptance subset for subsequent real-data work

Use a copied real save, the installed `database.arz`, and public import/build,
session, and CLI workflows. Compare outputs with source facts or explicit
invariants, not successful exit status alone:

- Import preserves independently decoded level, skill ranks/enabled state,
  stable UIDs, layers, and item seeds where the independent decoder provides
  those facts. Require conservation of source equipment and item identity.
- Owned locks preserve duplicate-instance identity and provenance; stale
  ownership/source data must be rejected or explicitly reported. Hypothetical
  and owned-lock scopes must produce their declared feasible universes.
- Ascended selection must stay inside the live database legal pool and agree
  with tier metadata. Product confidence must expose unsupported headline
  mechanics instead of presenting an unqualified result.
- Session/CLI round trips must preserve selected role and effective skill
  levels. Separate import/round-trip correctness from numerical combat
  correctness.
- For diverse-build damage and survival claims, require known witnesses from
  an independent game sheet, tooltip, or controlled capture. Keep unknown
  mechanics named until independently supported; do not invent live evidence.
- GUI workflow acceptance is a manual public-flow check, not a copy of internal
  assertions. GUI persistence needs a real isolated-settings restart check.

The copied-save CLI acceptance used public import, build, inventory-build, and
improve commands. The owned run completed without an alternative under
evaluator identity v14. The release binary hash begins `d524e17f`; the run
made 107 candidate evaluations and 325 full evaluator requests, then retained
the baseline with no alternative. See [the GD wiki](../../knowledge/09-gdmm-architecture.md#import-ownership-and-source-faithful-conversion-limits). For future
commands, verify syntax with current
`gd-cli --help` and use temporary copies. Exit status and JSON output prove
transport or serialization only; combat numbers need independent game
evidence.

## Stop conditions

Stop on a source-hash change, missing required game data, source/UID/layer
ambiguity, malformed or stale provenance, a newly exposed semantic mismatch,
or an unsupported headline mechanic. Do not relax confidence or semantics to
make an acceptance check pass. Run no costly CLI/search/model gate until root
allocates the serialized compute window.

The unsupported real-data devotion-search smoke assertion was removed after
the current-main release failure. Its rationale and the retained synthetic
algorithm oracle are recorded in
[`search-smoke-removal-2026-10-09.md`](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).
