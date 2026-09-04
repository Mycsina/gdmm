# M29 integration candidate preflight

## Current behavior

The integration base at `a42fc9f` contains the provisional M29 CLI/session
workflow adapters. Discover checkpoint identity and specialized workflow
parity work exist on follow-up commits and are not yet in this base.

## Relevant types and modules

- `crates/gd-cli/src/main.rs` — command definitions, dispatch, and CLI parity tests.
- `crates/gd-cli/src/funnel.rs` — discover checkpoint/funnel ownership.
- `crates/gd-cli/src/gearswap.rs` — specialized swap workflow reporting.
- `crates/gd-session` — shared runtime/session semantic contract.

## Invariants and evidence inputs

This integration is interaction/evidence work. It must preserve the M29
task's `INV-INT-*` contracts and the M28 evaluation/session identity evidence;
no evaluator, legality, policy, ranking, archive, or search semantics are
being changed.

## Exact gap

The candidate needs the accepted frontier/roll and discover checkpoint parity
fixes plus specialized workflow adapters/tests reconciled onto the provisional
M29 base. Main-command conflicts must retain all accepted session routing,
frontier projection, imported-roll errors, assumptions, and compatibility.

## Planned files

`crates/gd-cli/src/main.rs`, `crates/gd-cli/src/funnel.rs`,
`crates/gd-cli/src/gearswap.rs`, and the corresponding M29 evidence files.

## Semantic impact and gates

Impact is `INTERACTION` with supporting `EVIDENCE`. Required focused gates are
formatting, `cargo check -p gd-cli`, all `gd-session` tests, focused M29 CLI /
funnel / gearswap / improve / optimize / why / explain tests, and
`cargo test -p gd-cli --bin gd-cli --no-run`. Full workspace gates are outside
this integration candidate.

## Non-goals and stop conditions

Do not alter M28 semantic design, evaluator formulas, search/controller
research, cache performance, discover productionization, or evidence-debt
status. Stop if reconciliation requires a second semantic interpretation or
changes imported-roll improve away from its typed deferred/unsupported error.
