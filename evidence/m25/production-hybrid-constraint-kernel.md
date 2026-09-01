# M25 production hybrid constraint kernel

## Decision

M25 productionizes the accepted hybrid feasibility architecture. The
constraint kernel solves explicit Layer-1 gear and resource feasibility. It
does not solve DPS, rotation, survival, conversion quality, or Pareto score.
ALNS remains `UNPROVEN` and was not started.

## Integration identity

- Base: `7d1aa1c` (`m23/integration` after M24-E integration)
- Accepted implementation tip: `9ecf5b8`
- Integration method: fast-forward, preserving the owner's untracked files
- Final report commit: recorded in the handoff after this file is committed

The preserved owner files are `AGENTS.md`, `MIGRATION_PLAN.md`,
`docs/EPISTEMIC_PROTOCOL.md`, `evidence/m23/tooltip-ev-experiment.md`,
`tasks/M24-D-ALNS-ADEQUACY.md`, and `tasks/TEMPLATE.md`.

## Production boundary

`gd-constraints` owns the solver-independent `FeasibilityBackend` interface,
binary model, Layer-1 request, typed assignment, typed status, and telemetry.
`gd-search` owns `ConstraintKernel<B>`, authoritative game-data projection,
translation to ordinary canonical `Build`, and all validator/policy gates.

The first backend is maintained Rust `highs` 2.4.0 with `highs-sys` 1.15.0
and native HiGHS 1.15.0. Cargo builds the bundled static native library via
the bindings' normal build. The host therefore needs the normal Rust/Cargo
toolchain plus a C/C++ compiler, CMake, and libclang/bindgen prerequisites;
HiGHS is not ported and no custom FFI layer was added.

Layer 1 models base gear, exact set tiers, player-eligible candidate domains,
weapon/offhand compatibility, policy restrictions, and the nine additive
resistance floors. Components, augments, attributes, skills, devotions,
affixes, and all quality terms remain outside the mathematical model.

Every solved assignment becomes a complete canonical `Build`. The service
then runs completeness, `BuildValidator`, `CompiledBuildPolicy`, whole-build
requirements, the authoritative `BuildConstraints` report, and set-tier
parity. A failed gate is an authoritative rejection. The solver never
overrides game semantics.

Statuses are closed and typed: solved, infeasible, limit, backend failure,
invalid request/baseline, translation failure, and authoritative rejection.
There is no retry, beam, fallback, or implicit quality objective.

## Restricted repair

`RestrictedRepairRequest` freezes the baseline outside caller-selected free
gear slots, applies policy and optional maximum base-change limits, requires at
least one actual base change, translates the result to `Build`, preserves the
non-free per-slot state, and runs the same authoritative gates. It returns a
validated Build or a typed failure. It is not wired into ALNS or ordinary
search callsites in this milestone.

## Acceptance evidence

The isolated real acceptance command completed 38/38 Layer-1 cases, including
the fixed 32-case cohort at 32/32. Grenado, pet, WPS/DAR, channeler, DoT, and
retaliation/RATA controls passed. Solver/validator mismatches were 0/38.
The Grenado case used 10,659 variables, 7,718 rows, and 7,564,520 nonzeros;
the ordinary cohort model used 10,659 variables, 7,716 rows, and 7,554,751
nonzeros. The current Grenado rerun measured 1,614 ms backend and 3,003.554 ms
total wall time. These are feasibility timings, not quality claims.

The nonzero-context and rich Sorcerer preservation controls both passed with
unchanged context hashes and all authoritative gates. The bounded Grenado
repair freed only `Head` from a complete player-usable domain of 744 paths.
It changed `Head`, used 1,330 variables, 323 rows, and 4,960 nonzeros, and
passed all gates in 69.710 ms total with 34 ms backend time.

## Work accounting

The shared evaluator `WorkMeter` remains categorized. Kernel model builds,
solve requests, translations, repair requests, completeness, validator,
policy, requirement, constraint-report, and set-parity checks are separate
from constraint checks, allocator probes, fast/full evaluator requests,
rotation requests, fold/score/ledger/imported-roll requests, and cache hits.
No weighted work unit was invented. Wall time is separate. Legacy
`evals_used()` remains partial and is not total work.

The current repair run reconciled one repair request, one model build, one
solve request, one translation, two completeness/validator/policy/requirement
/constraint-report checks (baseline plus result), and one set-parity check,
with zero infeasible, limit, or backend-failure events.

## Gates

- `cargo fmt --all -- --check`: passed.
- `cargo check --workspace --all-targets`: passed.
- `cargo clippy --workspace --all-targets`: passed with the repository's
  existing warning baseline and non-denied advisory warnings.
- `cargo test -p gd-constraints`: 31 passed.
- `cargo test -p gd-search constraint_kernel`: 26 passed.
- `cargo test -p gd-evaluator cache::tests`: 11 passed.
- Release fast nextest: 1,067/1,067 passed; 72 skipped.
- Release full nextest: 1,083 passed, 1 failed, 5 skipped before the
  cancellation threshold. The failure was the timing-sensitive existing
  `diverse_reaches_more_cells_than_single_objective_on_known_front` fixture
  (4 cells versus 4), not a kernel test. The same test passed isolated in
  12.041 s. The full run also passed 15 slow live-data tests before reporting
  the isolated failure; this is recorded as a timing gate limitation, not
  hidden by a production change.
- `cargo test --doc --workspace`: all eight workspace doc-test binaries passed
  with zero doc tests.

## Complexity and limitations

The model is large because it uses the authoritative player-usable domain and
explicit compatibility/set rows. The model-size increase over the disposable
prototype is understood: production includes authoritative multi-set
membership, zero-stat trailing set tiers, and aggregated compatibility rows.
This is a known model-size/performance caveat, not a validator mismatch.

No components/augments layer, attributes, skills, devotions, affixes, DPS,
rotation, survival, conversion, archive scoring, ALNS integration, Search
Space Compiler, beam fallback, or corpus prerequisite was added.

## Next milestone

Test ALNS as a search controller over solver-backed feasible repairs:

```text
feasible Build -> destroy selected gear -> kernel repair -> authoritative gates
               -> normal evaluator -> ALNS accept/reject
```

That experiment alone decides whether ALNS remains the outer controller,
becomes local-only beneath macro search, or is replaced. STOP here; do not
begin that experiment automatically.
