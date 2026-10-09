# M50 — real E2E and integration test pivot

Status: ACTIVE (2026-10-04). Eighty-three test removals are integrated. Eleven
focused backend checks passed on source `24270a1`. M49 F passed 59 GUI tests
before ten GUI test removals; the post-cut GUI suite passed 49/49. The release
package and copied-save baseline inspection passed. The final post-trim
workspace gate ran against code source `18e0117` (code unchanged through current
`55e745d`) and failed: 121 tests passed, six failed, two ignored tests were
skipped, and 1,145 tests were not run after fail-fast. Do not report the
checkpoint as green. Failure details, commands, logs, and unresolved optional
skip branches are in the [batch manifest](../evidence/m50/test-trim-batch-1.md).

The copied-save owned CLI run completed with no alternatives under evaluator
identity v14. Linked-modifier conversion numbers and confidence changes await
game-behavior investigation and measurement, per the owner's preference. M49
still has open GUI viewport and error-recovery checks,
diverse-build alternatives, and owner-capture evidence. See the linked M49
evidence and this file's batch manifest for exact results and proof limits.

The owner authorized reducing implementation-mirroring tests and prioritizing
real public-workflow E2E and integration checks without mocks. Test counts are
not quality or correctness scores. Exact cuts, retained proof, and pending
checks are recorded in [the batch manifest](../evidence/m50/test-trim-batch-1.md).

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
the baseline with no alternative. See `evidence/m49/C-owned.md`. For future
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
[`search-smoke-removal-2026-10-09.md`](../evidence/m50/search-smoke-removal-2026-10-09.md).
