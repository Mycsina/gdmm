# Task briefs — delegation protocol

This directory holds one self-contained brief per roadmap milestone
(`ROADMAP.md`). A subagent picks up a brief, completes it, verifies it, and
reports back. This file defines the protocol every brief expects.

## Before starting any brief

1. Read `ROADMAP.md` (place of this milestone in the dependency order; check
   your gate dependencies are done — ask the owner if not).
2. Read `SYSTEM.md` (system description: pipeline, damage model, constraints,
   objectives, search, known approximations, validation).
3. Read `OPTIMIZER_PROGRESS.md` (changelog of semantic changes; the repo
   convention is to append a dated entry whenever feasible set, ranking, or
   search coverage changes — do this for every completed milestone).
4. Read the brief's "Read first" files.

## Completing work

- Follow existing conventions (see `AGENTS.md` at repo root if present;
  otherwise the crate's surrounding style). Never add comments unless the
  surrounding code documents itself that way.
- The milestone's non-goals are contract: do not scope-creep into adjacent
  milestones, even when tempting.
- Keep the evaluator/search contracts stable where a milestone says so
  (e.g. M1 must not silently change parse semantics).
- All acceptance criteria must be demonstrated by commands in the brief's
  "Verification" section. Tests pass: `cargo test --release` (full suite;
  keep this command documented for full-suite semantics). For default-suite
  (fast inner-loop) work, prefer `cargo nextest run --release`, and the
  full pre-merge gate is `cargo nextest run --release --profile full` —
  see `TESTING.md` for the suite split and category markers.
- Clippy clean: `cargo clippy --release` (no warnings introduced).
- Format: `cargo fmt` before finishing.

## Reporting back

Return in the final message, in this order:

1. **Milestone id** and status (done / done-with-caveats / blocked).
2. **What changed**: files touched with one-line purpose each.
3. **Evidence**: the verification commands and their key outputs (test
   counts, fixture numbers, benchmark table rows).
4. **Semantic changes**: what this does to the feasible set, ranking, or
   search coverage (for the `OPTIMIZER_PROGRESS.md` entry the owner writes,
   or include a ready-to-paste entry).
5. **Open items**: anything deferred, or questions for the owner before the
   next dependent milestone starts.

If blocked: stop, report what is blocking and what was tried. Do NOT
implement around a blocker.
