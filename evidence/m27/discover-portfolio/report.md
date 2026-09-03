# M27 bounded discover portfolio preflight and start feasibility

> **Correction (2026-09-04):** The earlier `STRUCTURAL-GAPS` statement in this
> report is superseded by the corrected decision at the end of this report.
> The raw matrix and its prior interpretation remain unchanged.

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

## 60-cell portfolio replay (completed)

The configured matrix was replayed exactly once on the installed
`steam-build-24825149` data. It used the release harness at commit
`af0539b98d1ccf39630b0c5fa89b21e0920c9f72`, one Rayon worker, practical
rotation, nominal rolls, uniform compatible joint actions, and the fixed
budgets in the configuration: 128 actions, 2,000 evaluator requests, 20,000
allocator probes, 60 seconds, one restart, and seeds 17 and 41. The exact
invocation is preserved in `lns.command.txt`; machine output is in
`lns.json`.

The runner reports `matrix_status: "complete"`, 60 runs, ten skeleton rows,
and five family rows. The matrix validator found no missing, duplicate, or
unexpected cells. The current executable and data identity are recorded in
`lns.json` and `provenance.json`.

### Starts and structural diversity

The replay regenerated the fixed 30-start cohort: 30/30 starts passed all six
authoritative gates, with 30/30 distinct canonical hashes and a duplicate-basin
rate of 0/30 (0%). Within every skeleton, the deterministic structural
distances were S0-S1 = 4 gear slots, S0-S2 = 8, and S1-S2 = 12; skill L1 and
devotion symmetric difference were zero. Thus the portfolio starts differ in
the intended gear families while holding skeleton and policy fixed.

### Per-skeleton outcome

`final DPS` is the range over the two seeds and three variants. `archive`
reports input front entries and insertions after the per-skeleton replay;
`final` is the resulting archive member count. Seed-paired archive Jaccard is
computed over exact final-front canonical hashes for each variant. The 27
non-empty seed pairs all had Jaccard 0/union; the three dot-pox pairs were
empty-vs-empty and are reported as N/A.

| skeleton | start DPS range | final DPS range | improved cells | archive entries / insertions | dominated / same-cell | final | seed Jaccard |
|---|---:|---:|---:|---:|---:|---:|---:|
| attacker-cadence | 1109.63–1400.98 | 1299.73–5659.55 | 6/6 | 9 / 9 | 0 / 0 | 5 | 0/3 |
| attacker-onslaught | 772.10–822.78 | 816.71–2363.07 | 6/6 | 6 / 6 | 0 / 0 | 3 | 0/3 |
| caster-grenado | 878.83–993.17 | 2047.13–4040.94 | 6/6 | 6 / 6 | 0 / 0 | 4 | 0/3 |
| caster-arcanemissile | 406.95–568.48 | 1591.35–1806.91 | 6/6 | 6 / 3 | 3 / 0 | 1 | 0/3 |
| channel-aetherray-1-5 | 789.05–1257.56 | 2132.12–2413.61 | 6/6 | 6 / 2 | 3 / 1 | 2 | 0/3 |
| channel-aetherray-5-7 | 794.04–1265.07 | 2462.63–2682.59 | 6/6 | 6 / 3 | 2 / 1 | 1 | 0/3 |
| pet-hellhound | 467.25–553.28 | 836.14–1483.46 | 6/6 | 6 / 4 | 2 / 0 | 3 | 0/3 |
| pet-briarthorn | 473.22–560.84 | 1113.97–2634.49 | 6/6 | 6 / 6 | 0 / 0 | 4 | 0/3 |
| dot-pox | 725.08–736.38 | no finalist | 0/6 | 0 / 0 | 0 / 0 | 0 | N/A |
| dot-devouringswarm | 866.62–960.07 | 1072.15–2234.24 | 6/6 | 6 / 6 | 0 / 0 | 4 | 0/3 |

Across the 30 start variants, 27 improved under both seeds (54/60 cells);
dot-pox produced no final archive entry under either seed. There were 57
front entries in the 60 cell outputs; the remaining three cells with a
non-empty front had a two-entry front, while 54 cells had one entry.

### Pooled archive and family coverage

Stable-hash ordering followed the documented caller order before the
authoritative replay. The pooled replay saw 57 entries, inserted 12, rejected
45 as dominated, and rejected 0 as duplicate hashes or same-cell
representatives. It occupied 11 epsilon cells and retained 11 final members.
The retained pooled families were attacker, caster, and pet. Channel and DoT
entries existed in their own family pools, but none survived the pooled
cross-family Pareto replay. The pooled archive DPS point range was
276.50–5659.55.

For family-level movement, all four non-pox families improved in every one of
their 12 cells. DoT improved in 6/12 cells because the six Bloody Pox cells
had no finalist; the six Devouring Swarm cells improved. The observed
start-to-final DPS delta ranges were attacker +44.61–+4258.57, caster
+1068.90–+3047.77, channel +1066.84–+1858.41, pet +368.88–+2161.27, and DoT
+186.40–+1274.17 where a finalist existed.

| family | cells improved | archive entries / insertions | dominated / same-cell | final members | evaluator requests | allocator probes |
|---|---:|---:|---:|---:|---:|---:|
| attacker | 12/12 | 15 / 9 | 6 / 0 | 5 | 24,044 | 59,648 |
| caster | 12/12 | 12 / 9 | 3 / 0 | 5 | 24,040 | 59,696 |
| channel | 12/12 | 12 / 5 | 5 / 2 | 3 | 24,044 | 49,740 |
| pet | 12/12 | 12 / 10 | 2 / 0 | 7 | 24,044 | 57,709 |
| dot | 6/12 | 6 / 6 | 0 / 0 | 4 | 24,026 | 43,811 |

The resulting decision is **STRUCTURAL-GAPS**. Feasibility and start diversity
passed (30/30, 10/10 skeletons with three distinct starts, 0% duplicate-basin
rate), but only three of five families contributed retained pooled archive
entries; channel and DoT were absent from the retained pooled frontier. This
is a portfolio coverage result, not evidence that the evaluator or archive is
wrong. It identifies the implicated structural families for any later bounded
follow-up.

The result is not **LOCAL-SEARCH-BOTTLENECK** under the predeclared rule:
only three of 30 starts (10%) had no archive cell under both seeds, and the
non-empty seed-paired final fronts had zero exact-hash overlap rather than
converging to one basin in at least 75% of starts. No finalist crossed into a
different structural family by the recorded nearest-start diagnostic. That
diagnostic is local evidence only and does not establish global LNS adequacy.

### Work and cost

Across all 60 cells, the production counters recorded 120,198 full evaluator
requests, 270,604 allocator probes, 279,264 constraint checks, and 337,602
validation checks. Kernel repair work was 7 repair/solve requests, 7 model
builds, 11 of each completeness/validator/policy/requirements/constraint-report
gate, and 4 set-parity checks. Total reported cell elapsed time was 65.8 s
with one worker. Relative to the 11 retained pooled finalists, this is about
10,927 evaluator requests, 24,600 allocator probes, and 30,691 validation
checks per useful finalist (5.98 s of summed cell time per finalist). These are
raw work counters, not claims about an alternative scheduler.

No ALNS/UCB comparison was rerun. No GA, evolutionary population search,
macro search, Search Space Compiler, larger MILP domain, or production
`discover` routing was implemented. This study does not answer the separate
real-start sensitivity question for constrained `improve`.

## Corrected portfolio decision

This section supersedes the earlier `STRUCTURAL-GAPS` conclusion. It does not
change `lns.json`, `starts.json`, or any other raw artifact.

The corrected decision is **PORTFOLIO-SUFFICIENT** at the tested
objective/archive level. The matrix had 30 valid starts, 10 of 10 skeletons
had three distinct starts, all five families had valid starts, and the
duplicate-basin rate was 0%. Three families contributed retained pooled
members. These results meet the declared portfolio threshold.

### Channel and Devouring Swarm

The channel family produced 12 improved cells and retained entries in its
family archive. The six Devouring Swarm cells also improved and retained
entries in the DoT family archive. The pooled replay rejected these entries as
dominated by retained entries from other families. This is normal
cross-family Pareto domination. It is not evidence of a missing structural
family.

### Bloody Pox

The six Bloody Pox starts were feasible. Each start passed `complete`,
`validator`, `policy`, `requirements`, `constraint_report`, and `set_parity`.
Each start had a distinct hash. The matched boss and practical re-evaluation
also reported zero violations and zero deficits for every start.

Every attempted action candidate in the six cells was rejected as
constraint-infeasible. No candidate was accepted, distinct, or improving. The
completed finalization also failed the resistance floors in every cell:

| start | resistance deficits in both seeds | normalized deficit | minimum margin |
|---|---|---:|---:|
| S0 | Pierce 27, Cold 4, Poison 5 | 0.45 | -0.3375 |
| S1 | Pierce 27, Cold 4, Vitality 20 | 0.63750005 | -0.3375 |
| S2 | Pierce 2, Cold 12, Vitality 21 | 0.4375 | -0.2625 |

The final gate passed `complete`, `validator`, `requirements`, `loadout`, and
`policy`. All other recorded deficits were zero. This is one specific
evidence/harness defect with a local-search failure signal. It does not show
that the Pox family is structurally absent. It does not show that the start
factory produced an invalid incumbent.

### Limits and next use

The corrected result does not establish global LNS adequacy. It does not answer
the real-start sensitivity question for constrained `improve`. It does not
justify a macro or hierarchical search layer. It does not reopen controller
research. The local LNS plus diverse-start portfolio remains the supported
`discover` basis at this checkpoint.

The earlier `STRUCTURAL-GAPS` text remains above as historical evidence. This
section is the current decision and supersedes that earlier interpretation.
