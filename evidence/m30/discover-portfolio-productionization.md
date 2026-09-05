# M30 discover portfolio productionization

## Status

M30 is complete for bounded productionization and semantic parity.

This report records the reviewed implementation state at integration commit
`8cdab60705c3f66d1cfaedfb9b93d9cca0992b7a`.

The acceptance uses the bounded retry protocol below. It does not claim
global optimality, globally adequate LNS, or a full project gate result.

## Preflight

The production route is `gdmm discover`.

The command loads one `EvaluationRuntime` and one data identity.

The command materializes skeleton starts through the existing typed model,
constraint, legality, policy, requirements, and set-parity gates.

The command runs the existing compatible uniform LNS below each accepted
start.

The discover operation owns local results, checkpoints, Pareto output, and
archive admission.

The session presents discover output. It does not own the discover archive.

No evaluator formula, legality rule, policy rule, ranking rule, or archive
rule changes in M30.

## Production route

```text
load runtime and context
    -> materialize skeleton starts
    -> central start gates
    -> run compatible uniform LNS per accepted start
    -> central candidate gates
    -> ordered pooled archive replay
    -> serialized archive read-back and replay check
    -> compare, explain, and export
```

`gdmm dev funnel` remains a diagnostic command. It is not a compatibility
route for the production discover operation.

`gdmm` is unreleased. The M30 portfolio route is the current discover
product. Old staged discover flags, output paths, and checkpoint records are
incompatible historical artifacts. M30 does not add a fallback or a migration
path for them.

## Fixed budget and reservation

The initial production portfolio has 10 skeletons and 3 variants per
skeleton.

The full requested cohort has 30 accepted starts when all starts pass the
gates.

Each accepted start has local seeds `17` and `41`.

The run reserves these totals before execution:

| Resource | Reservation |
|---|---:|
| Accepted starts | 30 |
| Local runs | 60 |
| Evaluator requests | 120,000 |
| Allocator diagnostic probes | 1,200,000 |

Each local run uses 2,000 evaluator requests, 20,000 allocator diagnostic
probes, one restart, and the existing 128-action uniform schedule.

The allocator value is diagnostic. The current local operation does not
enforce it as a hard stop. A run reports
`LocalAllocatorDiagnosticCeilingObserved` when the observed probe count
reaches the value.

The 60-second wall cap is a safety cap. It does not change archive admission
or budget reservation.

Unused reservation is not redistributed. An early stop leaves its unused
reservation unused.

The bounded retry had 9 available skeletons. The tenth skeleton was missing
because of separate live-data drift. The retry therefore used 27 starts and
54 local runs. It reserved 108,000 evaluator requests and 1,080,000
allocator diagnostic probes. It did not redistribute unused reservation.

The full 10-skeleton contract remains 30 starts, 60 local runs, 120,000
evaluator requests, and 1,200,000 diagnostic probes. The missing skeleton is
evidence debt. M30 does not repin data to restore it.

## Seed and structural provenance

The portfolio seed uses `m30/portfolio/v1`, the ordered skeleton and variant
ids, and the skeleton source hash.

The start seed uses `m30/start/v1`, the portfolio seed, the skeleton id, and
the variant id.

The local seed is exactly `17` or `41`. The operation does not derive a local
seed from another seed.

Each accepted start records its skeleton id, family, source hash, mastery
pair, main skill, variant, portfolio seed, start seed, canonical build hash,
policy identity, and every authoritative gate result.

Each local result records the accepted start identity, local seed, status,
typed classifications, diagnostics, work categories, evaluator count, and
candidate records.

Each pooled archive entry records branch provenance, emission order, and
canonical build hash.

The final archive checks candidate, build, result, and archive identities
after serialization. It then replays entries in skeleton, variant, local
seed, and candidate emission order.

## Checkpoint identity and fail-closed rules

The full identity includes:

- code revision and operation schema;
- game build and data fingerprint;
- evaluator semantic version;
- skeleton, variant, source, start, and seed identities;
- canonical start and candidate build hashes;
- policy, target, execution, roll, confidence, and approximation identities;
- action set, scheduler, restart, and resource reservations; and
- archive schema and archive configuration.

An exact full identity reuses a completed local run.

An incomplete local run starts again from its accepted start. The operation
does not resume inside an LNS action.

Any missing or mismatched identity returns the typed mismatch outcome and
reruns the affected unit.

Malformed records fail closed.

Candidate, build, result, and archive hash mismatches fail closed with their
named typed outcome.

The final serialized archive must pass read-back identity checks and ordered
replay. Otherwise the operation returns `ArchiveReplayMismatch` and does not
report archive success.

## Focused evidence

The following focused tests pass on the reviewed integration state:

| Command | Result |
|---|---|
| `cargo test -p gd-search portfolio --lib` | 14 passed, 0 failed |
| `cargo test -p gd-cli --bin gd-cli portfolio` | 14 passed, 0 failed |
| `cargo test -p gd-cli --bin gd-cli improve_without_only_matches_c1_front_save_and_archive_output -- --nocapture` | 1 passed, 0 failed |

These tests cover seed domains, start gates, uniform LNS routing, allocator
diagnostic handling, local classification, archive replay, structural
provenance, checkpoint reuse, malformed records, and hash mismatch outcomes.

The parity test's persistence digest changed from
`0x757b779ca5bf176b` to `0xf47b44c08f948f4c`. Canonical saved output now
preserves the defaulted `level: 100`; the tiny nominal fixture declares that
level explicitly. Archive entry hashes and points remain unchanged. This is a
`PERSISTENCE` identity disposition only: no evaluator numbers, ranking, or
archive admission semantics changed.

An earlier live smoke test on the pre-retry code failed closed with
`BuildHashMismatch` after 49.97 seconds. The retry below supersedes that
attempt after the persistence fix. The earlier failure remains a recorded
historical observation.

## Bounded retry acceptance

The retry used installed build `24825149`.

It found 9 available skeletons. The tenth skeleton was unavailable because of
separate live-data drift.

All 27 requested starts were feasible and distinct. All 27 starts passed the
central gates.

The retry ran 54 local replicas:

| Local outcome | Count |
|---|---:|
| `LocalCompleted` | 27 |
| `LocalEvaluatorBudgetExhausted` | 27 |
| Total | 54 |

The retry produced 48 unique candidates and 52 pooled entries.

Ordered replay inserted 25 entries, rejected 26 as dominated, and rejected 1
as a same-cell duplicate. The final archive had 17 entries.

The fresh run took 131.88 seconds. The checkpoint reuse run took 79.26
seconds. Local checkpoint modification times and hashes stayed unchanged on
reuse. The replay retained the same semantic local identities and archive
result.

The retry reserved 108,000 evaluator requests and 1,080,000 allocator
diagnostic probes. It did not redistribute unused reservation.

The retry recorded six valid Bloody Pox starts with typed
`LocalFinalizationConstraintInfeasible` outcomes and no finalists.

These observations prove production routing, fixed reservation handling,
checkpoint reuse, provenance, and ordered archive parity for the bounded
27-start cohort. They do not prove global optimality or globally adequate LNS.

## Bloody Pox disposition

Bloody Pox remains a narrow typed evidence debt.

M27 recorded feasible Bloody Pox starts. Its six local cells rejected action
candidates. Finalization then changed the best build and failed resistance
constraints.

M30 records this result as `LocalFinalizationConstraintInfeasible`.

This outcome means a shared portfolio or finalization problem. It does not
mean that Bloody Pox is an absent structural family. It does not mean that a
mechanic is unsupported, that confidence failed, or that data drift caused
the result.

M30 adds no Bloody Pox-specific search logic. A generic finalization fix is a
later evidence task.

## Limits

The retry covers 9 available skeletons, not the requested 10-skeleton cohort.
The missing skeleton is separate live-data drift evidence. M30 does not repin
the installed data or infer the missing skeleton.

The retry is bounded by fixed seeds, local budgets, and one wall cap. It does
not prove global optimality or globally adequate LNS.

This documentation update does not rerun the full workspace gate. The
bounded M30 acceptance is separate from a later full project gate.

The mutable CrossOver transfer fixture remains a separate failure: the current
`transfer.gst` has 19 gdx2 entries while the fixture expects 17. Installed
build-24825149 also differs from the pinned data identity and is a separate
drift lane. Live-sheet capture is incomplete. M30 does not repin either the
mutable fixture or build-24825149 data, and does not infer owner evidence.

M30 does not claim global optimality or globally adequate LNS. Results are
bounded, budgeted, seed-specific, and best-known within the recorded run.

## Impact and invariants

The declared impact classes are `SEARCH_COVERAGE`, `INTERACTION`,
`PERSISTENCE`, and `EVIDENCE`.

The route preserves the M30 task invariants: ordinary canonical `Build`
values cross the evaluator and archive boundary; central gates remain
authoritative; operation ownership remains typed; assumptions and provenance
remain visible; and raw work categories remain separate.

No `EVALUATION`, `LEGALITY`, `POLICY`, `RANKING`, or `CONFIDENCE` change is
claimed.

## Decision

M30 is complete for bounded productionization and semantic parity.

The recommendation is `MERGE` for the M30 productionization scope.
