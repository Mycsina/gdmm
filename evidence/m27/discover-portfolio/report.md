# M27 bounded discover portfolio preflight and start feasibility

## Result

The fixed diverse cohort produced 30/30 ordinary complete starts. Every start
passed all six authoritative gates, and all three starts for each skeleton had
distinct canonical build hashes. There were no duplicate-start losses and all
10 skeletons had three distinct validated starts.

The run used the installed data, not the M23 evidence fingerprint:

- game: `steam-build-24825149`
- version source: `steam-manifest`
- data fingerprint: `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`

The complete per-start gate and build-spec sidecar is in `starts.json`.
Machine provenance is in `provenance.json`.

## Smallest diverse cohort

Use two structural families per row, with two skeletons per family:

| family | fixed skeletons |
|---|---|
| attacker | Cadence `[1,2]`; Onslaught `[2,10]` |
| caster | Grenado `[2,5]`; Arcane Missile `[5,7]` |
| channel | Aether Ray `[1,5]`; Aether Ray `[5,7]` |
| pet | Hellhound `[1,3]`; Briarthorn `[2,6]` |
| DoT | Bloody Pox `[3,4]`; Devouring Swarm `[2,6]` |

This is the smallest balanced cohort that exercises distinct mastery pairs,
skill allocation shapes, and damage families without spending a 513-skeleton
campaign. It is fixed by `COHORT` in the study binary and checked against the
authoritative M23 skeleton file.

## Start factory and gates

For each skeleton:

1. `S0` solves the ordinary complete build through `ConstraintKernel::solve`
   over all player-usable item domains.
2. `S1` uses one `RestrictedRepair` with free
   `{Head,Shoulders,Chest,Legs}`, exactly four base changes, and excludes the
   S0 base item in each free slot.
3. `S2` chains two disjoint production `RestrictedRepair` calls: first
   `{Feet,Hands,Ring1,Ring2}`, then `{Waist,Amulet,Medal,Relic}`. Each call
   makes exactly four base changes and excludes the S0 base item. The final S2
   therefore has a deterministic minimum distance of eight gear slots from
   S0 without expanding the kernel's four-slot topology.

The template pins the main skill at its policy minimum of one point. This is
important for current hard caps, including Bloody Pox. The kernel owns and
reports `complete`, `validator`, `policy`, `requirements`, `constraint_report`,
and `set_parity`; the harness records those values without replacing them.

## Uniform local-LNS matrix (configured, not run here)

The helper creates one compatible `SearchConfig` per ordinary start:

- `SearchMode::Alns`, injected `initial_build`, `preserve_initial_build=true`;
- joint compatible action selection with `JointActionSelector::Uniform`;
- 128 actions, 2,000 evaluator requests, 20,000 allocator probes;
- 60 seconds, one restart, nominal rolls, practical rotation profile;
- deterministic seeds `17` and `41`.

The recommended first run is therefore 10 skeletons × 3 starts × 2 seeds = 60
cells. Do not add a third seed or expand the cohort until this matrix has been
replayed and classified.

## Pooled Pareto and basin accounting

`Archive::replay_diagnosed` routes entries through the existing transactional
archive predicate and counts only non-fatal losses: duplicate canonical hash,
dominated cell, and same-cell representative loss. It does not redefine
epsilon cells, tie-breaking, or Pareto semantics. The explicit `--run-lns`
study mode emits this accounting per cell, per skeleton, per study family,
and for the pooled archive, including input/accepted counts, occupied cells,
final members, retained-family coverage, and start duplicate-basin metrics.
The study caller sorts pooled candidates by canonical hash before replay.

Each LNS cell also records raw evaluator/allocator/kernel work from the
production `WorkSnapshot`, practical-rotation starting quality evaluated by
the same primary-result path used by `SearchEngine`, final quality/front,
and the nearest recorded structural start. A cross-family flag is only a
nearest-start diagnostic; it is not evidence that LNS is globally adequate.

The runner fail-closes matrix publication. It writes a complete `lns.json`
only for exactly 10 skeletons × 3 variants × 2 seeds (60 unique cells) and
requires all skeleton and family aggregate rows, including zero-count rows.
Missing or duplicate cells instead produce `lns.partial.json` with
`matrix_status: "partial"` and a machine-readable error; no partial run can
be treated as a portfolio decision.

For the portfolio result, report per-skeleton and pooled:

- validated starts and distinct canonical hashes;
- archive insertions;
- duplicate-hash, dominated-cell, and same-cell losses;
- unique occupied epsilon cells and final archive members;
- duplicate-basin rate = duplicate hashes / validated starts;
- basin coverage = distinct canonical hashes / validated starts;
- family coverage = families contributing at least one retained archive entry.

## Decision thresholds

- `PORTFOLIO-SUFFICIENT`: at least 90% of requested starts validate, at least
  8/10 skeletons have three distinct starts, no family has zero validated
  starts, and at least three structural families contribute retained pooled
  archive entries. Duplicate-basin rate must be ≤25%.
- `STRUCTURAL-GAPS`: the feasibility gates pass, but fewer than three families
  contribute retained entries, a family has zero retained entries, or duplicate
  basin rate exceeds 25%. Expand only the implicated family or skeleton type.
- `LOCAL-SEARCH-BOTTLENECK`: starts validate (the current phase is 30/30),
  but a compatible LNS cell produces no new archive cell across both seeds for
  at least 80% of its starts while another family still contributes new cells,
  or two seeds converge to the same basin in ≥75% of starts. Increase local
  budget or repair topology only after ruling out structural gaps.

These are study classifications, not evaluator or Pareto changes. The start
phase alone is `PORTFOLIO-SUFFICIENT` for feasibility; structural and local
search classifications require the unrun 60-cell matrix.

## Gates run and scope limits

- `cargo fmt --all -- --check`
- `cargo check --manifest-path tools/prototypes/Cargo.toml --bin discover-portfolio-starts`
- `cargo test -p gd-search archive::tests::deterministic_replay_counts_nonfatal_archive_losses --lib`
- start-feasibility binary: 30 starts, 30 validated, no LNS cells
- explicit LNS runner: `discover-portfolio-starts ... --run-lns` (configured,
  not run in this phase)

No GA, macro search, Search Space Compiler, kernel expansion, or production
discover routing was added. The only production-library addition is the thin
diagnostic archive replay wrapper, which preserves the existing insertion
predicate and is covered by the focused deterministic test.
