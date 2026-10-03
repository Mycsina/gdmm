# M50 — real E2E and integration test pivot

Status: ACTIVE. The first reviewed batches are integrated; focused gates are
recorded in the manifest. Further pruning, real workflow acceptance, and the
post-trim full project gate remain pending coordinated compute windows. The
owner-approved Batch 3 core deletions and simplifications are source-edited on
an isolated branch; their exact proof losses are in the manifest, with
focused compile/test gates still pending.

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

Candidate CLI surface, pending root's gate window: use existing
`gd-cli import`, `gd-cli build`, `gd-cli improve`, and session action commands
on temporary copies under a dedicated temporary directory. Verify exact syntax
from current `gd-cli --help` before execution. A zero exit code, emitted JSON,
or successful round trip proves transport/serialization only; combat numbers
need independent game evidence.

## Stop conditions

Stop on a source-hash change, missing required game data, source/UID/layer
ambiguity, malformed or stale provenance, a newly exposed semantic mismatch,
or an unsupported headline mechanic. Do not relax confidence or semantics to
make an acceptance check pass. Run no costly CLI/search/model gate until root
allocates the serialized compute window.
