# M27 search-topology checkpoint

Status: **closed**. This checkpoint integrates two bounded studies and one
separate data-drift report. It does not start another study.

## Decisions

### Constrained `improve`

The real-start sensitivity study is **RESOURCE-LIMITED** for this checkpoint.
The retained raw matrix contains all 12 requested cells, but 11 cells reached
the 2,000 full-evaluator cap and Family A seed 73 reached the 20,000
allocator-probe cap. The wall-stop field reported `completed`; the corrected
runner now gives work-cap hits precedence.

The matrix also used the wrong A/B inputs. They were old `[50,0]`
source-derived or materialized fixtures, not the requested genuine `[50,50]`
real-save starts. The raw `LOCAL-ONLY` label is superseded and cannot support a
basin or global-topology conclusion. See
[`improve-start-sensitivity-correction.md`](improve-start-sensitivity-correction.md).

Family C is integrated as
`REAL-SOURCE / MINIMALLY-FEASIBILITY-REPAIRED`. Its source had Pierce 77
against the required floor of 80. One Main Hand augment change raises Pierce
to 85. The source and repaired identities remain separate.

The current `improve` basis remains:

```text
feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling
```

EvaluationSession remains blocked until real-start sensitivity is resolved.

### Independent `discover`

The discover portfolio study is **PORTFOLIO-SUFFICIENT** at the tested
objective and archive level. The fixed cohort produced 30/30 feasible
distinct starts across five structural families. The matched matrix completed
60/60 cells, and 54/60 cells improved.

The pooled archive processed 57 entries, accepted 12, and retained 11 final
members after normal Pareto domination. Channel and Devouring Swarm entries
were removed by ordinary cross-family domination. Bloody Pox has a specific
finalization or harness defect with a local-search failure signal. It is not
evidence that the family is absent.

Use a multi-start skeleton portfolio with the proven local improvement engine
under it for `discover`. This decision does not establish globally adequate
LNS. It does not change production discover defaults.

## Integrated implementation and evidence

The integration retains the generic `Archive::replay_diagnosed` helper. It
routes a recorded pool through the existing transactional archive predicate
and reports insertion, duplicate-hash, dominated, and same-cell counts. It
does not change epsilon cells, tie-breaking, or Pareto semantics. Its focused
deterministic test passed.

The study-only tools are:

- `tools/prototypes/discover_portfolio_starts.rs`, for the fixed discover
  cohort, feasibility checks, optional explicit matrix replay, and archive
  accounting;
- `tools/prototypes/m27_prepare_starts.rs`, for improve start materialization
  and source-gate auditing.
- `tools/prototypes/m27_improve_start_sensitivity.rs`, for the matched improve
  study. Its input contract rejects source-derived fixtures when a genuine
  real-save class is requested.

Both tools use the production validation, policy, kernel, evaluator, and
archive boundaries. They do not alter product discover routing. No adaptive
ALNS or UCB comparison harness was added. No GA, macro search, larger MILP
domain, Search Space Compiler, or EvaluationSession was added.

Raw study evidence and provenance remain under `evidence/m27/`. The corrected
discover report supersedes its earlier interpretation without rewriting the
raw matrix. The rejected normalized improve artifacts remain historical
evidence and are not active study fixtures. The raw improve execution remains
unchanged and is superseded by the resource/input correction report.

## Separate data-drift disposition

`evidence/m26d/data-drift-preflight.md` records installed game build `24825149`
and data fingerprint `689b...`. The live-data registry and capture fixtures
remain pinned to older builds. This checkpoint preserves their provenance and
classifies current failures. It does not repin fixtures, refresh captures, or
change evaluator or search semantics.

## Verification

The gates ran in sequence on the final working tree:

| Gate | Result |
|---|---|
| Archive replay test | 1 passed, 307 filtered |
| Discover portfolio harness tests | 6 passed |
| Controller route: requirement trap | 1 passed, 307 filtered |
| Controller route: four-slot package | 1 passed, 307 filtered |
| `cargo fmt --all -- --check` | passed |
| Normal workspace Clippy | passed with existing warnings |
| Strict Clippy (`-D warnings`) | blocked by existing warnings in `gd-model` |
| Release checks for both new study binaries | passed |
| All prototype binaries release check | blocked by pre-existing `layer1_acceptance.rs` missing request fields |
| Fast release nextest | 1,103 passed, 1 failed, 73 skipped, 1,104 run |
| Full release nextest | 1,161 passed, 10 failed, 6 skipped, 1,171 run |
| Release workspace doc tests | 0 tests, all packages passed |

The fast failure is the mutable CrossOver transfer fixture: the current data
has 20 gdx2 entries while the fixture expects 17. The ten full-profile
failures are the same known drift inventory: five identity-pin failures, three
mutable save or transfer mismatches, and two inherited semantic-output gaps.
No fixture was changed.

## Semantic disposition and handoff

The integrated code and reports have impact class `EVIDENCE`, with bounded
`SEARCH_COVERAGE` diagnostics. Identical builds retain their evaluator
semantics. Legality, policy, ranking, search defaults, persistence identity,
and game-data fixtures did not change.

The improve question remains unresolved because this matrix was resource
censored and used protocol-invalid A/B inputs. Do not claim `LOCAL-ONLY` or
`BROAD-ENOUGH`. If authorized later, the next evidence is action-family cost
profiling or a revised realistic raw-work budget with correct inputs. Discovery
remains `PORTFOLIO-SUFFICIENT`. Keep data-drift refresh separate.

Recommendation: **MERGE**.
