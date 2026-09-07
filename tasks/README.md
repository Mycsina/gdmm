# Current task map

Task briefs are for active work only. Completed iteration briefs are removed
after their accepted contracts are extracted into the current control-plane
documents.

## Active work

- Narrow Bloody Pox finalization-path correctness.
- Obtain the exact three-state live-sheet capture for sheet reconciliation.
- Revisit `IMPROVE-TOPOLOGY-001` only with genuine A/B inputs and a realistic
  work budget.

## Before implementation

1. Read `AGENTS.md` and `STATE.md`.
2. Read `SYSTEM.md`, `docs/INVARIANTS.md`, and
   `docs/EPISTEMIC_PROTOCOL.md` for the affected plane.
3. Read `TESTING.md` and declare the impact class, exact gap, files, proof
   obligation, non-goals, and stop conditions.
4. Preserve owner evidence and unrelated working-tree changes.

The semantic planes are data, model, legality, policy, evaluation, confidence,
ranking, search coverage/performance, persistence, interaction, and evidence.
Do not expand a task into an undeclared impact class.

## Verification

Use the smallest proof matching the impact class. Integration checkpoints run:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features
cargo nextest run --release --profile fast
cargo nextest run --release --profile full --no-fail-fast
cargo test --doc --workspace
```

Report actual counts, semantic/fingerprint disposition, evidence produced,
known limitations, and remaining owner evidence. Do not invent missing capture
values or rewrite historical evidence to agree with the current result.
