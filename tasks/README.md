# Current task map

The active task documents are:

- `m23.md` — the product plan and shared agent rules.
- `m23-wave2.md` — the historical BuildPolicy work order.
- `m23-carryover.md` — unresolved items from earlier plans.

Older task briefs were removed because their status and dependencies no longer
matched the code. Their unresolved work is listed in the active M23 documents
or in `RESEARCH_BACKLOG.md`.

## Before work starts

1. Read `AGENTS.md`.
2. Read `tasks/m23.md`.
3. Read `tasks/m23-wave2.md` when the work is in Wave 2.
4. Read `docs/current-search-architecture.md` before changing search or evaluation code.
5. Read the relevant `OPTIMIZER_PROGRESS.md` entries and evidence files.

Write a short implementation map before code changes. Include existing types,
tests, semantics, proposed changes, duplicate implementations, and files to
touch. Do not implement a feature that already exists under another name.

## Historical work order

Wave 2 uses this order:

```
P0-D -> P0-D2 -> P0-E -> B1 -> P0-E2 -> B2 -> B3 -> Wave 2 gate
```

The planned optimizer stages through post-gear validation are complete. The
current owner-review disposition is in `ROADMAP.md` and
`evidence/m23/post-gear-validation-report.md`. The next product milestone is
the interactive `EvaluationSession` after owner review.

The final Wave 2 gate recorded 733 fast tests passed and 63 skipped. The full
branch run recorded 792 passed, 14 slow, and 4 skipped. Workspace doc tests
recorded 0 passed and 0 failed. Clippy reported the same eight known warning
locations. The strict audit remains red by contract: 30,062 unclassified
record-field pairs across 335 fields, plus one unsupported debt field on 102
records. This debt was not hidden or mass relabeled.

This Wave 2 brief is retained as historical task context. Do not treat its
old Wave 3 sequencing text as the current work order.

Use one branch and worktree per task. Merge completed work into
`m23/integration` in order. Do not merge directly to `main`.

## Verification

After each integration merge, run:

```
cargo fmt --check
cargo clippy --workspace --all-targets --all-features
cargo nextest run --release --profile fast
```

At a wave boundary, also run:

```
cargo nextest run --release --profile full
cargo test --doc --workspace
```

Run the strict development audit, fuzz acceptance, bounded benchmark parity,
and the owner-build smoke at the Wave 2 gate. Report actual test counts. Do
not compare against an old fixed count.

## Semantic changes

If a change affects the feasible set, evaluator output, ranking, search
coverage, or archive membership, add a regression test and an
`OPTIMIZER_PROGRESS.md` entry. Record any required fingerprint change and a
before-and-after result. Do not repin a fixture without stating why.

If a task needs a game capture, write the exact capture request and mark the
task `WAITING_FOR_OWNER_EVIDENCE`. Do not invent the missing value.

## Report

Report the task status, changed files, verification commands and counts,
semantic impact, unresolved items, and the next dependency. Stop when a task
is blocked. Do not work around a blocker.
