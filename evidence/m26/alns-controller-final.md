# M26 ALNS controller adequacy checkpoint

Status: `CONTROLLER-FAIL` for independent destroy/repair selection only.

Production integration commit: `55b4b49d49af03b2031ce6a8539369d15d4568c2`.
Final warning-cleanup commit: `614a329`.

This checkpoint tests ALNS after solver-backed composed repairs became
available. It does not claim that ALNS is a failed global optimizer. Global
quality and real cross-start seed sensitivity remain unproven.

## Scope and inputs

The reviewed opt-in harness uses the normal evaluator, the production
composition repair path, and the complete player-usable gear domain. It uses
the owner start and two composed feasible starts. The owner input is the
fixed imported fixture used by the corrected compatibility control. Game-data
fingerprint:

`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`

The natural matrix has 12 real-Grenado cells: three starts, adaptive or
uniform independent selection, and seeds 17 and 41. Each cell used one thread,
a 60-second deadline, and the existing 2,000-request evaluation budget. The
compatible control used the same owner start, fixed two-slot or four-slot
scopes, round-robin selection, eight required kernel observations per cell,
and a 120-second deadline. The different limits are recorded and prevent a
quality-parity claim between natural and scheduled modes.

## Movement

The bounded composed topology matrix passed. Across 48 fixture runs it
produced 576 repaired attempts, 378 distinct repaired candidates, 210
accepted moves, and 114 improving moves. All 42 applicable requirement,
+skill, coupled-pair, and package/set witnesses crossed. No repair returned an
infeasible, limit, backend, translation, authoritative, or specialized-stage
failure in that matrix.

The natural real-Grenado matrix selected the kernel path seven times and
repaired zero candidates. Five selections used a non-gear destroy scope and
two reached limits. The fixed compatible controls repaired all 32 scheduled
attempts, produced two distinct two-slot candidates and four distinct
four-slot candidates, and accepted two improving four-slot candidates.

Conclusion: the repair boundary can generate legal distinct moves. The
independent selector does not expose that boundary reliably.

## Seed sensitivity

The bounded fixtures showed matching final frontier hashes for requirement,
+skill, and coupled-pair cases across their two feasible start variants. The
package fixture has two endpoint hashes because the fixed four-change repair
deliberately exercises both package directions.

The corrected real-Grenado matrix found seed-dependent natural frontier hashes
in several cells, but it did not provide enough kernel movement for a basin
quality conclusion. It also did not contain a matched cross-start experiment
with one selector and one scope. Therefore real cross-start seed sensitivity
remains unmeasured.

## Valley crossing

Requirement and +skill transitions passed through the named downstream repair
stages. Earlier accepted two-slot and four-slot topology evidence and the real
Grenado pair and four-slot repair evidence are reused. The current study did
not rerun those independent topology proofs.

The new evidence supports repair reachability, not global ALNS valley-crossing
ability. The natural selector failure occurs before a kernel candidate is
repaired, so it cannot distinguish controller quality from operator pairing.

## Resource use

The natural 12-cell matrix recorded 74 iterations, 11 accepted moves, 22,038
full evaluator requests, 859,008 allocator probes, and 171,399 unique
proposal hashes over 89.08 seconds. It selected the kernel path seven times:
five non-gear-scope failures and two limits.

The scheduled two-slot control took 148.96 seconds across two cells, with
45,824 pre-finalization full-evaluator requests and 253,664 allocator probes.
The scheduled four-slot control took 99.63 seconds across two cells, with
55,168 pre-finalization full-evaluator requests and 379,828 allocator probes.
Controller bookkeeping was negligible. The dominant cost is evaluator and
allocator work inside repair. This is a resource finding, not permission to
change production budgets or semantics.

## Corrected and superseded evidence

The earlier compatibility-control report and raw results are retained as
superseded. They used an owner-only pool, invalid study constraints, a public
selector variant, or insufficient kernel observations. The corrected artifacts
are:

- `evidence/m26/alns-compatibility-control/corrected-addendum.md`;
- `corrected-results-final.json`;
- `corrected-summary-final.json`.

The bounded synthetic report is retained as supporting movement evidence. No
public `CompatibilityUniform` variant is present. The opt-in study selector
and harness do not alter default search behavior.

## Semantic and fingerprint disposition

Identical evaluator inputs retain their existing numerical semantics. The
study changes no evaluator formulas, ranking rules, kernel domains, default
search behavior, policy semantics, persisted identities, or fingerprints.
The changes add opt-in study wiring and categorized telemetry only. No fixture
repin is required.

## Decision and next step

The bounded outcome is `CONTROLLER-FAIL` for independent destroy/repair
selection. The compatible controls show that the production repair service is
healthy. They do not prove that ALNS is globally poor.

Do not tune ALNS, broaden the kernel, start macro-search, or start a Search
Space Compiler from this evidence. The next smallest decision study is a
compatible scheduling design that retains the full operator portfolio and
compares it with the unchanged independent selector under a documented
resource budget. That study must measure global quality and matched
cross-start sensitivity before choosing `PASS`, `LOCAL-ONLY`, or
`CONTROLLER-FAIL` for ALNS as a global controller.

## Verification

Focused production tests passed: 32/32 `gd-constraints` tests, 1/1 kernel
ALNS repair test, 6/6 composition tests, and 1/1 serialization test. The
ignored evidence harness test remains an evidence generator, not a default
gate; its accepted run is recorded in the corrected compatibility-control
artifacts.

Integration gates passed serially:

- `cargo fmt --check`;
- `cargo check --workspace --all-targets`;
- normal workspace Clippy (the accepted baseline has warnings; strict
  `-D warnings` still reports older baseline warnings);
- fast nextest: 1,086/1,086 passed, 73 skipped;
- full nextest: 1,153/1,153 passed, 6 skipped;
- workspace documentation tests: all 8 crates passed with zero doctests.

The final full gate recorded 12 slow tests, including live-data discovery and
long-budget ALNS checks. No timing-sensitive failure occurred, and no
production semantics were changed to affect timing.
