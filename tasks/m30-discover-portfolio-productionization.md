# M30 — Discover portfolio productionization

Status: COMPLETE

## Purpose

Make the accepted M27 discover portfolio available through the production
workflow. Use multiple feasible skeleton starts. Run the existing compatible
uniform LNS below each start. Pool the results with the existing archive rules.

This task is productization. It is not a new search study or a performance
milestone.

Productionization is complete at reviewed integration commit
`8cdab60705c3f66d1cfaedfb9b93d9cca0992b7a` for the bounded retry cohort.
The retry used 9 available skeletons, 27 feasible distinct starts, and 54
local runs. It proved checkpoint reuse and ordered archive parity. The tenth
skeleton remains separate live-data drift evidence. This task does not claim
global optimality or globally adequate LNS.

## Accepted architecture

Use this operation flow:

```text
load runtime and context
    -> materialize feasible skeleton starts
    -> run existing compatible uniform LNS for each start
    -> apply central candidate gates
    -> pool results in the discover-owned archive
    -> compare, explain, and export
```

`EvaluationRuntime` remains the shared loaded evaluator identity. A user
workflow can use `EvaluationSession` for its build, context, assumptions, and
presentation state. Discover start generation can create builds from
skeletons without inventing a fake session baseline.

`discover` owns its start portfolio, operation results, checkpoints, Pareto
front, and archive admission. `EvaluationSession` can present these results,
but it does not own their collections or redefine their admission rules.

Constrained local improvement remains:

```text
feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling
STOP
```

Do not add a controller or a second search policy.

## Product status and compatibility

`gdmm` is unreleased. The portfolio operation is the current discover
product. Bare `gdmm discover` is replaced by the portfolio operation.

Remove or ignore old staged discover flags, output paths, and checkpoint
records. Treat them as incompatible historical artifacts. Do not add a
legacy fallback or a compatibility migration path.

`gdmm dev funnel` can remain as a diagnostic command when it has current
independent value. It is not a compatibility path for the old discover flow.

## Deterministic initial contract

The first production portfolio is fixed at 10 skeletons and 3 variants per
skeleton. This produces 30 accepted starts when all starts pass the gates.

Run 2 local replicas for each accepted start. In this brief, a budgeted
per-start run means one `(start, local_seed)` pair. The initial contract
therefore reserves:

```text
accepted starts = 10 skeletons x 3 variants = 30
local runs = 30 starts x 2 local replicas = 60
evaluator reservation = 60 runs x 2,000 requests = 120,000 requests
allocator diagnostic ceiling = 60 runs x 20,000 probes = 1,200,000 probes
```

Use one restart and the existing 128-action compatible uniform LNS schedule
for each local run. The evaluator request budget is the per-run budget. The
allocator value is a diagnostic ceiling when the existing operation does not
enforce it. Report this condition as
`LocalAllocatorDiagnosticCeilingObserved`. This status does not stop a run.
Do not claim that an unenforced ceiling is a hard limit.

Reserve the full totals before the run starts. Do not redistribute unused
budget from one run to another. A run that stops early leaves its unused
reservation unused.

Use a 60-second wall cap for safety only. Wall time does not decide archive
admission, change the reservation, or justify budget redistribution.

Keep these seed domains distinct:

- `portfolio_seed` identifies portfolio materialization. Derive it from the
  fixed string `m30/portfolio/v1`, the ordered skeleton and variant ids, and
  the skeleton source hash, using the existing stable 64-bit hash helper.
- `start_seed` identifies a skeleton variant. Derive it from the fixed string
  `m30/start/v1`, `portfolio_seed`, the skeleton id, and the variant id, using
  the same stable hash helper.
- `local_seed` identifies one LNS replica. Use exactly `{17, 41}`.

Record all three seed fields. Do not derive or replace a local seed from a
portfolio or start seed. The derivation inputs and byte order must remain
stable across reruns.

Use this typed outcome taxonomy:

- `StartAccepted`;
- `StartRejected` with a named gate reason;
- `LocalCompleted`;
- `LocalEvaluatorBudgetExhausted`;
- `LocalAllocatorDiagnosticCeilingObserved`;
- `LocalWallStopped`;
- `LocalFinalizationConstraintInfeasible`;
- `LocalFailed` with a typed operation error;
- `MalformedRecord`;
- `CandidateHashMismatch`;
- `BuildHashMismatch`;
- `ResultHashMismatch`;
- `ArchiveHashMismatch`;
- `CheckpointIdentityMismatch`; and
- `ArchiveReplayMismatch`.

These outcomes are evidence and orchestration results. They do not change
evaluator, legality, policy, ranking, or search semantics.

Resume at start and local-replica granularity. A completed local run can be
reused only when its full identity matches. An incomplete run starts again
from its accepted start. Do not resume inside an LNS action.

The portfolio operation defines the current flags, output paths, and
checkpoint paths. Old staged flags, output records, and checkpoint records
are incompatible historical artifacts. Ignore them and rerun the affected
unit. Malformed records and records with any candidate, build, result, or
archive hash mismatch fail closed.

## Impact classes

The declared impact classes are:

- `SEARCH_COVERAGE` — production discover can reach the accepted skeleton
  portfolio and local LNS paths.
- `INTERACTION` — CLI discover uses the shared runtime, session-facing
  context, and visible assumptions.
- `PERSISTENCE` — discover checkpoints and result identities remain explicit,
  readable, and operation-owned.
- `EVIDENCE` — bounded portfolio, provenance, gate, and limitation reports.

Do not add `EVALUATION`, `LEGALITY`, `POLICY`, `RANKING`, or `CONFIDENCE`
changes. If implementation needs another impact class, stop and update this
brief before coding.

## Preflight facts

- M27 produced 30 of 30 feasible distinct starts across five families.
- M27 completed 60 of 60 local-LNS cells.
- Fifty-four cells improved.
- The pooled replay processed 57 entries, accepted 12, and retained 11.
- The accepted decision is `PORTFOLIO-SUFFICIENT` at the tested objective and
  archive level. It does not prove global LNS adequacy.
- M29 completed CLI consolidation around `EvaluationRuntime` and
  `EvaluationSession`. Its parity evidence is in
  `evidence/m29/cli-session-consolidation.md`.
- Discover result and archive ownership remains in the discover operation.
- `IMPROVE-TOPOLOGY-001` remains `OPEN / RESOURCE-LIMITED`. M30 must not use
  discover work to claim stronger improve topology evidence.
- Live-sheet capture and build-24825149 data drift remain separate evidence
  lanes. M30 must preserve their provenance and must not repin fixtures.

M27 study tools and raw artifacts remain evidence. Production code must use
the existing validation, policy, kernel, evaluator, search, and archive
boundaries. Do not copy study-only ownership into the CLI or session.

## Invariants

M30 must preserve these exact invariants:

- `INV-SEM-01`, `INV-SEM-02`, `INV-SEM-03`
- `INV-EVAL-01`, `INV-EVAL-03`, `INV-EVAL-04`, `INV-EVAL-05`
- `INV-SRCH-01`, `INV-SRCH-02`, `INV-SRCH-03`, `INV-SRCH-05`,
  `INV-SRCH-07`, `INV-SRCH-08`, `INV-SRCH-09`, `INV-SRCH-10`
- `INV-INT-01`, `INV-INT-02`, `INV-INT-03`, `INV-INT-04`, `INV-INT-05`
- `INV-EPI-01`, `INV-EPI-02`, `INV-EPI-03`, `INV-EPI-04`
- `INV-ENG-01`, `INV-ENG-02`, `INV-ENG-03`, `INV-ENG-04`, `INV-ENG-05`,
  `INV-ENG-06`

The key boundaries are ordinary canonical `Build` values, central legality
and policy gates, visible assumptions, typed operation ownership, explicit
checkpoint identity, and separate raw work categories.

## Implementation phases

### Phase 1 — Production contract

Define the production discover input and output contract. Record the requested
skeleton cohort, variants, seeds, target, execution profile, policy, roll
mode, confidence, approximation, data fingerprint, and evaluator identity.

Use a stable start identity. Record the canonical build hash and every gate
result. Report duplicate starts instead of hiding them.

### Phase 2 — Start materialization

Materialize each requested skeleton through the existing typed build and
feasibility boundaries. Reject incomplete, illegal, policy-invalid, or
constraint-infeasible starts with typed status and provenance.

Do not add a new feasibility model. Do not treat a study-only repair as a new
product rule.

### Phase 3 — Local improvement

Run the existing compatible uniform LNS below every accepted start. Keep the
existing action compatibility, candidate validation, evaluator, and result
admission rules.

Keep each action and restart tied to its start identity and seed. Preserve
raw work categories. Do not combine them into a performance score.

### Phase 4 — Pool, checkpoint, and present

Pool local results through the existing transactional archive and Pareto
rules. Keep front and archive ownership in the discover operation.

Make checkpoint schema and semantic identity explicit. Do not read or migrate
old funnel checkpoints. Treat them as incompatible historical artifacts and
rerun the affected start or replica.

Use this identity set for every start, local run, candidate, and checkpoint:

- code revision and operation schema;
- game build and data fingerprint;
- evaluator semantic version;
- skeleton id, family, source hash, variant id, and all three seeds;
- canonical start and candidate build hashes;
- policy fingerprint and change limits;
- target and target ensemble;
- execution profile and execution ensemble;
- roll mode and imported-roll identity;
- confidence and approximation status;
- action set, scheduler, restart count, and resource reservations; and
- archive schema and archive configuration.

Apply this fail-closed mismatch matrix:

| Mismatch | Action |
|---|---|
| Exact full identity match | Reuse the completed unit. |
| Historical staged checkpoint or record | Ignore it as an incompatible artifact and rerun. |
| Data, evaluator, policy, target, execution, roll, confidence, or approximation mismatch | Return `CheckpointIdentityMismatch`; rerun. |
| Skeleton, variant, source hash, start hash, or any seed mismatch | Rerun that start or local replica. |
| Action set, budget, scheduler, archive schema, or archive configuration mismatch | Do not reuse the affected result; rerun or replay. |
| Missing identity field | Fail closed. Do not infer identity from output values. |

Replay pooled entries in this fixed order: skeleton declaration order, variant
order, local-seed order, then candidate emission order. Compare the result
with ordered `Archive::replay_diagnosed` output. Compare retained hashes and
duplicate-hash, dominated, and same-cell counts.

After writing the final serialized archive, read it back and verify every
entry hash and build, result, and archive identity. Replay the deserialized
entries with the same ordered `Archive::replay_diagnosed` call. A mismatch
returns `ArchiveReplayMismatch` and the run does not report archive success.

Route CLI presentation through the shared runtime/session-facing assumptions.
Show target, execution, policy, roll, confidence, approximation, provenance,
data fingerprint, and evaluator identity.

### Phase 5 — Evidence and acceptance

Write `evidence/m30/discover-portfolio-productionization.md`. Separate facts,
derived results, decisions, and remaining unknowns.

Record actual test counts, checkpoint results, start counts, local result
counts, archive counts, duplicate counts, and known data-drift failures.

The acceptance must include a bounded fresh rerun and checkpoint reuse run.
The real-cohort protocol must use the accepted 10-by-3 start portfolio, its
local replicas, source provenance, and the fixed reservations above. Old
study-only or source-derived starts do not satisfy this protocol.

## Proof obligations

The implementation must prove the following on bounded deterministic fixtures:

1. Every accepted start is an ordinary complete canonical `Build`.
2. Every accepted start passes centralized legality, policy, requirement,
   constraint, and set-parity gates.
3. Requested start identity is stable across reruns with the same data,
   policy, context, roll, seed, and evaluator identity.
4. Each local LNS result uses the existing compatible uniform schedule.
5. Every candidate promoted to a result or archive entry crosses the central
   candidate gate. Evaluator requests can occur before admission and remain
   raw work telemetry.
6. Pooled archive membership equals ordered `Archive::replay_diagnosed`
   output, including rejection categories and tie-breaking.
7. Checkpoint reload reuses only exact identities and reports a typed mismatch
   for every other case.
8. Start-granularity resume reruns incomplete units and does not resume an
   action inside a local run.
9. Malformed records fail closed. Candidate, build, result, and archive hash
   mismatches fail closed with their named typed outcomes.
10. The serialized final archive passes read-back identity checks and ordered
    `Archive::replay_diagnosed` verification.
11. Existing discover flags, defaults, output paths, and checkpoint paths keep
    their prior meaning and remain readable.
12. Discover CLI output keeps all semantic assumptions and provenance visible.
13. A bounded fresh rerun and checkpoint reuse run have equal semantic
    candidate, build, result, and archive identities.
14. The real-cohort protocol uses 10-by-3 starts, local replicas, distinct
    seed domains, and fixed reservations without redistribution.
15. No discover change alters nominal or imported-roll semantics. Imported
    improve remains the existing typed deferred operation.

Prefer semantic and typed parity tests. Do not snapshot presentation prose.

## Bloody Pox evidence debt and per-start disposition

M27 Bloody Pox starts were feasible and independently evaluated as feasible.
The six local cells rejected all action candidates, but finalization changed
the best build and failed resistance constraints.

Classify this as a generic portfolio orchestration or shared search
finalization defect with a secondary local-search failure signal. Do not call
it a missing structural family, unsupported mechanic, confidence failure, or
data-drift result.

M30 does not change search or finalization semantics to correct this result.
Record the affected local run as
`LocalFinalizationConstraintInfeasible`, with the feasible start identity and
the M27 evidence reference. Keep this as separate evidence debt. Do not use
the typed outcome to call the structural family absent.

Schedule any generic finalization correction as a later evidence task. Do not
add Bloody Pox-specific search logic in M30.

## Explicit non-goals

- Do not change evaluator formulas or mechanic support.
- Do not change legality, policy, requirements, ranking, Pareto, or archive
  semantics.
- Do not reopen `IMPROVE-TOPOLOGY-001`.
- Do not compare ALNS, UCB, or other controllers.
- Do not add macro search, hierarchical search, GA, or Search Space Compiler.
- Do not move Pareto or archive ownership into `EvaluationSession`.
- Do not optimize caches or make a speed claim from M28 action observations.
- Do not repin game data or refresh live-sheet evidence.
- Do not perform a broad mechanics sweep.
- Do not build a UI framework.
- Do not start the next product milestone after M30 acceptance.

## Stop conditions

Stop and report if any condition occurs:

- Identical build, context, roll, data, or evaluator inputs produce different
  semantic results.
- A candidate is promoted or enters the archive without the central candidate
  gate. Evaluator requests can occur before admission.
- Discover needs a second policy, target, execution, roll, confidence, or
  provenance interpretation.
- Session code must own archive state to complete the CLI route.
- A checkpoint change lacks an explicit schema or fingerprint disposition.
- A malformed record or candidate, build, result, or archive hash mismatch
  can pass instead of returning its typed failure.
- Serialized final archive replay does not match the ordered archive result.
- An existing discover flag, output path, or checkpoint path loses its prior
  meaning without an owner-approved deprecation decision.
- A Bloody Pox-like finalization result has no typed per-start outcome or
  evidence reference. Stop the affected production path and report it.
- Work requires a new impact class.
- A full gate fails only because of known live-data, fixture, or mutable-data
  drift. Record the failure and stop. Do not repin the fixture.

## Final gates

Run expensive gates serially. Record actual counts and known failures.

Focused gates must cover start materialization, local uniform LNS, candidate
gates, archive pooling, ordered replay, checkpoint reload and mismatch cases,
start-granularity resume, session-facing CLI assumptions, semantic parity,
fixed reservations, and the Bloody Pox typed per-start outcome.

Then run:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features
cargo nextest run --release --profile fast
cargo nextest run --release --profile full --no-fail-fast
cargo test --doc --workspace
```

Known build-24825149 drift, mutable local-data failures, and live-sheet gaps
remain evidence lanes. They do not justify fixture changes during M30.

## Handoff

M30 completion disposition: `MERGE` for bounded productionization and semantic
parity. The retry used 9 available skeletons, 27 starts, and 54 local runs.
It retained 17 archive entries after ordered replay. The tenth skeleton is
separate live-data drift evidence. M30 does not repin data or claim global
optimality.

The final persistence review changed only the parity digest from
`0x757b779ca5bf176b` to `0xf47b44c08f948f4c`: canonical saved output now
includes the defaulted `level: 100`, and the nominal fixture declares that
level explicitly. Evaluator numbers, ranking, archive entry hashes, points,
and archive admission are unchanged.

Focused closeout gates passed: `gd-search` portfolio 14/14, `gd-cli`
portfolio 14/14, the digest test 1/1, `cargo fmt --all -- --check`,
workspace check, and `git diff --check`. The mutable CrossOver transfer
fixture and installed build-24825149 drift remain separate known failures;
neither was repinned.

Report:

- final commit SHA;
- impact classes and invariants;
- production command paths and files changed;
- start, local-result, and archive counts;
- checkpoint schema and fingerprint disposition;
- focused and final gate counts;
- Bloody Pox disposition;
- known data-drift and live-sheet limitations;
- recommendation: `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`.

Stop after M30 acceptance. Do not begin another optimization study.
