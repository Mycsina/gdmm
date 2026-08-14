# M21f — Cross-build differential testing + build-level fuzzing

- **Track**: A (harness + fuzz, autonomous) + B (in-game direction checks, owner)
- **Status**: not started
- **Depends on**: M4 (ledger), M12 (delta/cache/hash), B (ablation), M8 (allocator), M18 (archive)
- **Blocks**: the "predictions point the same way the game does" gate
- **Owner decisions (locked)**: the owner WILL provide GrimTools build
  links (2-3 to start) for differential testing — the harness must resolve
  them into specs via the existing `resolve` subcommand. Until links
  arrive, the mutation engine runs on our fixtures (acceptance spec,
  honest spec, M5 archetypes).

## Context

Two quality gates from the review. (1) Differential testing: mutate a real
build one input at a time; compare predicted direction+magnitude vs
in-game direction+magnitude. Direction errors are the most serious —
predicting an upgrade is a downgrade usually indicates a semantic defect; a
10% magnitude error is calibratable. (2) Build-level fuzzing: property-based
generation of legal full builds asserting the evaluator's internal
consistency invariants.

## Scope (Track A — autonomous)

1. **Mutation engine** (8 classes, from the review): replace one item;
   remove one component; change one augment; move one skill point; remove
   one devotion; change one proc binding; toggle one buff; change one
   target profile. Output per mutation: predicted direction (ΔDPS, Δsurv),
   predicted magnitude, source attribution (ledger/provenance).
   **Prediction categories** (many GD changes are NOT globally monotonic —
   energy feasibility, overcap waste, set/requirement interactions,
   conversion pools, rotation occupancy, proc/WPS behavior can all flip a
   direction):
   - `Strict`: must increase/decrease under stated preconditions. Every
     strict invariant declares its preconditions explicitly (example:
     "adding +100% fire damage must not reduce isolated fire-hit damage,
     provided: skill damage mix unchanged; no energy/complexity constraint
     change; no conversion change; no cap/penalty crossed; rotation
     occupancy unchanged").
   - `Conditional`: expected direction only when the listed interactions
     are absent.
   - `Numerical`: compare against a calculated expected delta within a
     tolerance.
   - `Unknown`: mutation exists for differential reporting but has no
     asserted direction.
   The report tags every mutation with its category; direction errors on
   Strict mutations are hard failures, on Conditional they are flagged for
   review, on Numerical they are reported with the delta.
2. **Differential harness** (`gdmm mutate <spec> --mutations <n>`):
   generates the mutation list, computes predictions, writes a
   mutation-report JSON. Track B fills the in-game columns; the checker
   flags direction errors (hard failures) and magnitude errors (reported).
3. **Fuzzing harness** (property-based): random but legal builds (items +
   addons from the item db pools, legal skill allocations via the M8
   allocator's legality rules, random devotion layouts via DevotionRules,
   random target profiles, random mutation sequences). Assertions
   (invariants from the review):
   - full and incremental evaluations agree (extends M12 metamorphic)
   - serialization round-trips (spec JSON in/out)
   - build hash is stable across re-evaluation
   - equip order is irrelevant (slot permutation invariance)
   - explain ablations reconcile (B's honesty check at scale)
   - search output always validates
   - archive insertion order does not change the represented front
   - removing a source removes exactly its provenance contribution
   - static and one-skill rotation evaluation agree under documented
     conditions (M16's single-skill equivalence)
   Use rand (already a dependency) + deterministic seeds; a fixed seed
   corpus runs in the test suite, an extended corpus via
   `GDMM_FUZZ_ITERS`-gated runs. No new heavyweight deps unless needed.
   **Failure protocol**: on extended-fuzz failure — save the seed; save
   the complete spec and mutation; MINIMIZE the reproducer; pin it as a
   regression test; continue unless a configured failure ceiling is
   reached. Stop hard on data corruption, panic loops, or repeated
   invariant failures; tolerate single floating-point discrepancies.
4. **Seed corpus**: store the failing seeds discovered (regression pins).

## Scope (Track B — owner provides)

- In-game direction/magnitude for a subset of mutations (10-30 mutations
  on the Sorcerer or any real character, screenshots/notes per the
  capture protocol's discipline).

## Acceptance

- All 9 invariants implemented with a fixed-seed corpus in the suite.
- `gdmm mutate` produces the prediction report.
- With ≥10 owner-verified mutations: zero unpredicted direction errors
  (or a named-cause fix); magnitude errors reported with distribution.
- Full suite green.

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- mutate fixtures/acceptance/sorcerer_ZP4m7YGZ.json --mutations 50 --out /tmp/mutations.json
GDMM_FUZZ_ITERS=5000 cargo nextest run --release -E 'test(fuzz)'   # extended corpus
```

## Report back

Files touched; mutation classes implemented; fuzz invariant results (seed
corpus size, failures found and fixed); mutation-report format; any bugs
the fuzzer found (the point of the milestone); OPTIMIZER_PROGRESS.md entry.
