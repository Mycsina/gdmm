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

## Inner loop (affected-first — M21+)

Agents MUST NOT run the full 400-test suite for every dev iteration. The
inner loop is:

1. **Session start**: `cargo affected status` — if the DB is stale or
   absent, run `cargo affected collect` ONCE (takes ~7 min; the DB is
   cached per baseline, do not re-collect per iteration).
2. **Dev cycles**: `cargo affected run` — this is the fast selection
   (~1 test for a one-line change; median ~33 for a rename). Use it after
   every change batch. `cargo build`/`cargo fmt`/`cargo clippy` as usual.
3. **Data collection (for the switch decision)**: append one row per
   session to `.metrics/affected-usage.csv` (gitignored):
   `date, task, affected_runs, selections_min, selections_median,
   selections_max, affected_total_s, full_gate_s, full_only_failures`.
   Report this row in the final message. The owner is gathering data to
   decide whether to fully switch the project to `cargo affected run`.
4. **Full gates run ONCE, at milestone completion** — never mid-iteration.

The merge gate below remains full-suite (fail-closed); affected is the
development loop, not the merge gate.

## Merge gate (unattended mode — M21+)

All M21 work lands on `m21/integration`, never directly on `main`. The
orchestrator merges agent branches sequentially in a FIXED order for
overlapping crates (D → C → E), then promotes `m21/integration` to `main`
only after inspecting the final summary report.

Every merge into `m21/integration` must pass, in order:

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets --all-features` (no new warnings)
3. Fast suite: `cargo nextest run --release` (at the verified M21 integration
   baseline: 412 passed, 38 skipped by the fast profile)
4. Full suite: `cargo nextest run --release --profile full` (at the same
   baseline: 450 passed)
5. `cargo test --doc --workspace`
6. Working tree clean (no uncommitted files)
7. No conflict markers anywhere (`rg '^<<<<<<<|^>>>>>>>'`)
8. `fixtures/bench/optima.json` fingerprint unchanged unless the branch
   explicitly declares a semantic change (then the table regenerates and
   the diff is shown)

Resolver agents: work on `m21/integration` only; NEVER amend, reset,
force-push, or otherwise rewrite history on `main`.
