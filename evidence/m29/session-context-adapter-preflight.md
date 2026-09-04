# M29 session-context adapter preflight

## Current behavior

`EvaluationSession` stores a target, optional `ExecutionProfile`, and matrix
execution settings. Rotation evaluation reconstructs a `RotationConfig` from
the profile, so a caller-supplied complete scheduler configuration would lose
priority, energy, seed, filler, and other fields at the session boundary.

## Relevant types and modules

- `crates/gd-session/src/lib.rs`: `SessionContext`, typed context mutation,
  evaluation, and named comparison.
- `crates/gd-rotation/src/lib.rs`: authoritative `RotationConfig` and
  `evaluate_rotation_targets` implementation.
- `crates/gd-evaluator/src/hashes.rs`: evaluator/data semantic identity.

## Invariants and evidence inputs

The adapter preserves `INV-SEM-01`, `INV-SEM-02`, `INV-EVAL-01`,
`INV-EVAL-03`, `INV-INT-01`, `INV-INT-03`, and `INV-INT-04`. M28 evidence
establishes session/static/rotation identity, typed invalidation, and the
imported-roll boundary. The M29 task requires exact complete-rotation parity
and explicit assumptions, without CLI or evaluator changes.

## Exact gap and plan

Add an optional complete `RotationConfig` to `SessionContext`, validate and
mutate it through a rotation-only invalidation, and make evaluation and named
comparison prefer it over profile-derived configuration. Expose a data-only
`SessionAssumptions` value with target, execution/rotation, roll, data, and
evaluator semantic identities. Add a direct parity test covering all
configuration fields.

## Impact, gates, and non-goals

Impact classes are `INTERACTION` and `EVIDENCE`; no evaluator, policy,
legality, ranking, search, cache, or persistence semantics change. Focused
gates are `cargo fmt`, the `gd-session` unit suite, and the new complete
rotation parity test. CLI routing, formatting, imported improve, cache
redesign, archive ownership, and performance work are explicit non-goals.

## Stop conditions

Stop if complete rotation inputs do not match direct rotation evaluation,
profile/matrix behavior changes, custom rotation mutation marks build/static
domains changed, or implementation needs CLI/evaluator/search changes.
