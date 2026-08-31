# M24-E0: Work Accounting

## Scope

This change adds one shared raw meter to each evaluator cache. Search enables
the meter when it creates a `SearchEngine`. Other evaluator users can enable it
for a measurement. The meter does not change scores, legality, ranking, or
search decisions.

The meter counts requests. It does not combine categories into a weighted unit.
Wall time stays separate.

## Preflight and baseline

The static full path starts at `Evaluator::evaluate_targets` in
`crates/gd-evaluator/src/build.rs`. Its fold cache is in
`crates/gd-evaluator/src/cache.rs`. Fast score paths use
`score_target`, `score_target_with_sets`, and `score_targets_with_sets`.
Rotation evaluation starts at `evaluate_rotation_targets` in
`crates/gd-rotation/src/lib.rs`.

The skill and attribute allocators, and the gear/addon/affix/relic scanners,
keep local proposal counters. Those counters do not update
`SearchEngine::evals_used()`. The existing cache counters report fold, score,
and ledger requests only when the cache is enabled. No shared counter covered
allocator probes, static requests, or rotation requests.

Baseline commands on commit `73752db`:

```text
/usr/bin/time -p cargo test -p gd-evaluator cache::tests -- --nocapture
/usr/bin/time -p cargo test -p gd-search allocator::tests::allocator_is_deterministic_given_seed -- --nocapture
```

The baseline passed 9 cache tests and 1 allocator test. The baseline had no
WorkMeter output. Wall time was 10.00 seconds for the cache command and 8.09
seconds for the allocator command on the shared host.

## Counter model

| Counter | Counts | Relation |
|---|---|---|
| `constraint_checks` | Calls to the search constraint report or allocator rank constraint check | A cached report request still counts. |
| `validation_checks` | Calls through the search structural-validator helper, plus compiled-policy validation paths | Policy cache hits still count as validation requests. |
| `allocator_probes` | Each candidate that increments a local proposal counter in skill, attribute, gear, addon, affix, relic, or gear-swap scanning | One logical candidate is one probe. Re-scanning the same candidate in a later pass is a new probe; the counter is not incremented both at the local aggregate and per candidate. |
| `fast_evaluator_requests` | Calls to a public fast score API | It includes cache-served requests. |
| `full_evaluator_requests` | Calls to the static full evaluator API | A static request normally contains one fold-cache request. |
| `rotation_evaluations` | Calls to the rotation evaluator API | A rotation request can also count as a full request because it performs a full fold and score pipeline. |
| `fold_requests` | Fold-cache lookups | It is zero for a disabled cache. |
| `score_requests` | Fast score-cache lookups | It is zero for a disabled cache. |
| `ledger_requests` | Damage-ledger cache lookups | It is zero for a disabled cache. |
| `imported_roll_requests` | Imported-roll reconstruction cache lookups | It is zero when imported-roll preservation is not active, or when the cache is disabled. This follows the cache-enabled semantics of fold, score, and ledger requests. |
| `*_cache_hits` | Requests served by the matching cache tier | Hits are a subset of the matching cache requests. |

The cache-hit fields include fold, score, ledger, imported-roll, constraint
report, and compiled-policy hits. Constraint-report and policy hits are
separate from evaluator cache hits because they are search-side memo tables.

The categories are intentionally not additive. For example, one static full
request can contain one fold request, and one fold-cache hit.

## Final reconciliation

The cache test enabled the meter after reset and issued two fold requests. It
reported 2 fold requests and 1 fold hit. It also issued two imported-roll
lookups and got one imported-roll hit. The existing cache counters reported
the same fold values.

The allocator test used the real skill allocator path. Each deterministic run
reported:

```text
local allocator evals       102
WorkMeter allocator probes 102
WorkMeter constraint checks 102
WorkMeter fast requests    102
WorkMeter score requests   102
```

The score-cache hit count was 42 on the first run and 102 on later runs because
the evaluator cache remains shared between repeated seed checks. This does not
change the reconciliation: score requests and fast requests remained 102.

The bounded ALNS search test reported this representative static path:

```text
legacy engine evaluations 31
full evaluator requests   31
fold-cache requests       31
allocator probes          19452
fast evaluator requests   19452
score-cache requests      19452
constraint checks         19497
validation checks         2
rotation evaluations      0
fold-cache hits           23
score-cache hits          13155
imported-roll requests    0
imported-roll hits        0
constraint-report hits    37
policy-cache hits         0
```

The test asserts that the legacy engine count equals static full requests and
that each static full request has one fold-cache request. The allocator probe
count is the aggregate of the local candidate counters for this path; it is
not added to the evaluator request counts. This run has no policy cache hit
because the synthetic case has no compiled policy.

`SearchOutcome::work` is an additive workspace-internal result field. Existing
outcome fields and search decisions are unchanged. Callers that construct an
outcome by field literal must add the field; this is documented API churn for
the diagnostic result, not a semantic change.

## Identity proof

The same fixed synthetic search evaluation ran with the meter disabled and
enabled. DPS, life, and the legacy engine evaluation count were identical. The
disabled snapshot stayed at zero. The enabled snapshot recorded one full
request. The meter only adds relaxed atomic counter increments behind an
enabled branch.

## Caveats

`SearchEngine::evals_used()` remains the legacy static full-evaluation counter.
Deterministic budgets still use that counter and remain partial for fast
allocator work. This change does not repin or alter a budget gate.

The meter records raw requests, not CPU cost. Cache hits, folds, scores, and
rotation work overlap by design. No weighted work unit is defined.

Meter reset is a pre-run operation. A search acquires a run guard for its full
`run` call; reset is rejected while one or more run guards are live. Independent
searches may share the meter concurrently. This prevents a concurrent reset
from producing a mixed snapshot. Callers should reset, then start one or more
runs, then read the snapshot.

No M24-E1 constraint extraction or solver prototype was started.

## Verification

```text
cargo fmt --all
cargo test -p gd-evaluator cache::tests -- --nocapture
cargo test -p gd-search allocator::tests::allocator_is_deterministic_given_seed -- --nocapture
cargo test -p gd-search search::tests::budget_evals_stops_the_search_early -- --nocapture
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

The format check, focused tests, and workspace check passed. Strict workspace
Clippy remains blocked by existing `gd-model` `type_complexity` diagnostics in
`build_spec.rs:81` and `rollcorpus.rs:1855`; no new warning was reached in the
changed crates.
