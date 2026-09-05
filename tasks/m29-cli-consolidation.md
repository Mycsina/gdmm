# M29 — CLI consolidation around EvaluationSession

Status: COMPLETE

## Why now

M28 accepted the semantic EvaluationSession foundation. The CLI still has
command-local loading, policy, context, roll, comparison, and assumption
handling. This can make commands interpret the same user input in different
ways.

M29 makes the CLI a thin presentation and orchestration layer. It does not
change evaluator, legality, policy, ranking, or search semantics. It is not a
performance milestone.

## Decision/question

Can the build-workflow CLI commands use one session and the existing semantic
operations while keeping their current user-facing command compatibility?

## Preflight

### Current behavior

- `gdmm build` loads a build spec and evaluates static, rotation, or scenario
  output through command-local setup.
- `gdmm rerank`, `gdmm why`, and `gdmm explain` load related build state and
  construct their own evaluation or comparison inputs.
- `gdmm improve`, `gdmm swap`, and `gdmm optimize` load and configure an
  existing build before calling their operation-specific paths.
- `gdmm discover` and `gdmm search` run search operations with their own CLI
  configuration. Discover result and archive ownership remains in the
  operation.
- M28 provides `EvaluationRuntime` and `EvaluationSession` with persistent
  build/context state, typed mutation, named comparison, and delegated
  improve/discover operations.
- Imported static evaluation and comparison are supported. Imported-roll
  improve must return the typed deferred/unsupported error. It must not use a
  nominal-roll fallback.

### Relevant types and modules

- `EvaluationRuntime`, `EvaluationSession`, typed mutations, comparisons, and
  operation delegates in `crates/gd-session`.
- Command definitions and dispatch in `crates/gd-cli/src/main.rs`.
- CLI operation modules: `mutate.rs`, `gearswap.rs`, `discover.rs`, and
  `campaign.rs`.
- Existing evaluator, `BuildDelta`, policy, target, execution, roll, search,
  archive, confidence, and provenance contracts.

### Invariants affected

`INV-SEM-01`, `INV-SEM-02`, `INV-SEM-03`, `INV-EVAL-01`, `INV-EVAL-03`,
`INV-EVAL-04`, `INV-EVAL-05`, `INV-SRCH-01`, `INV-INT-01`, `INV-INT-02`,
`INV-INT-03`, `INV-INT-04`, `INV-INT-05`, `INV-EPI-01`, `INV-EPI-02`,
`INV-EPI-03`, and `INV-EPI-04`.

### Evidence inputs

- [`evidence/m28/evaluation-session-foundation.md`](../evidence/m28/evaluation-session-foundation.md)
  — accepted M28 identity and imported-roll boundary.
- [`STATE.md`](../STATE.md), [`ROADMAP.md`](../ROADMAP.md), and
  [`SYSTEM.md`](../SYSTEM.md) — current architecture and ownership rules.
- [`docs/INVARIANTS.md`](../docs/INVARIANTS.md) — semantic and interaction
  contracts.
- [`docs/EPISTEMIC_PROTOCOL.md`](../docs/EPISTEMIC_PROTOCOL.md) — evidence and
  supersession rules.
- Existing command-level tests under `crates/gd-cli/tests/` and focused
  session tests under `crates/gd-session/`.

### Exact gap

The session contract exists, but command dispatch can still rebuild equivalent
policy/context and output assumptions independently. There is no command-level
parity proof that the session-backed paths preserve the old standalone
results for the supported workflow commands.

### Planned files

- `crates/gd-cli/src/main.rs` and only the operation modules needed to route
  commands through the session contract.
- `crates/gd-cli/tests/` and/or `crates/gd-session/` focused semantic-parity
  tests.
- `STATE.md`, `ROADMAP.md`, and this task brief.

If implementation needs a wider production write set, stop and report it
before expanding scope.

### Semantic impact class

Primary: `INTERACTION`.

Supporting: `EVIDENCE`. Existing `EVALUATION`, `POLICY`, `CONFIDENCE`, and
`SEARCH_COVERAGE` behavior must remain unchanged. `PERSISTENCE` may be touched
only for existing session/output identity, not as a new file format.

## Required command migrations

Use the same runtime/session setup for commands that represent an existing
build workflow:

| Command path | M29 contract |
|---|---|
| `build` static and rotation | Session evaluation with explicit target, execution, roll, confidence, approximation, and provenance assumptions. |
| `rerank` | Session context/roll change and evaluation, with the existing result semantics. |
| `why` and `explain` | Session-loaded build and shared evaluation/comparison inputs; keep ledger and explanation ownership in their existing operations. |
| `improve` | Session policy/context and constrained improve delegate. Keep fronts and archives operation-owned. |
| `swap` | Session baseline/current mutation and named comparison where the existing swap workflow evaluates a build. Keep owned/general inventory rules in the swap operation. |
| `optimize` | Session-loaded build/context and typed mutation boundary around the existing addon operation. |
| `discover` | Shared runtime/session-facing context and assumptions where applicable; delegate discovery and retain result/archive ownership in the discover operation. |

`search` may remain a direct search operation when it creates builds rather
than manipulating a loaded user build. If it accepts a session build or
session context, it must use those shared contracts rather than parse a second
interpretation.

Consolidate duplicated loading, policy compilation, target and execution
configuration, roll-mode handling, comparison setup, and assumption reporting.
Add only the smallest presentation helper needed to render a session result.

## Shared semantic contract

Every migrated workflow must compose these existing operations:

```text
load -> inspect/evaluate -> typed mutation -> named comparison
     -> constrained improve or discover -> explain/export
```

CLI output must keep these assumptions named and visible:

- target and target ensemble;
- execution profile or ensemble;
- compiled policy and change limits;
- roll mode and imported-roll identity;
- confidence and approximation status;
- data/evaluator provenance and relevant fingerprints.

The constrained improve basis remains:

```text
feasible incumbent -> compatible LNS neighborhoods -> uniform scheduling
STOP
```

Do not move Pareto or archive ownership into the session for convenience.

## Compatibility policy

- Preserve existing command names, flags, defaults, output meaning, and file
  formats where practical.
- Prefer aliases or deprecation notices over gratuitous breakage.
- Treat changed defaults or output fields as an explicit compatibility
  decision with a focused test.
- Keep legacy standalone entry points when they are useful as parity or
  maintenance paths, but remove duplicated semantic setup from workflow
  dispatch.
- Preserve imported-roll behavior: static evaluation and comparison work;
  imported-roll improve returns the existing typed unsupported/deferred error;
  nominal rolls are never substituted silently.

## Acceptance

For representative command-level fixtures, prove semantic parity:

```text
old standalone command result == new session-backed command result
```

At minimum cover:

- static evaluation;
- rotation evaluation;
- target and execution profile configuration;
- nominal-roll improve;
- discover;
- named comparison or equivalent before/after output;
- imported-roll static evaluation;
- imported-roll improve typed failure.

Prefer semantic fields and typed results over snapshots of presentation trivia.
The tests must also show that repeated command plumbing does not produce
different policy, target, execution, roll, confidence, or provenance meaning.

Run focused CLI/session parity tests, formatting, and normal Clippy first.
Run the full accepted project gate only at the integration/checkpoint boundary.
Record known data-drift failures without repinning fixtures.

## Commands intentionally outside the session

The following may remain direct because they inspect files, extract data,
render stored results, or run maintenance/diagnostic harnesses rather than
representing a loaded build workflow:

- `import-save` and `inventory-build` — data extraction and envelope creation;
- `resolve` and `map-tags` — record/name lookup;
- `respec` — devotion path construction diagnostic;
- `tooltip` — isolated mechanic diagnostic without a user build session;
- `front` — read-only rendering of an existing archive file;
- `ledger`, `compare-capture`, `capture-rolls`, and related evidence
  diagnostics — source attribution, capture reconciliation, and evidence
  extraction rather than mutable build workflows;
- `completions`, `guide` — help and documentation output;
- `dev` and `study` subcommands — maintenance, corpus, benchmark, and
  evidence harnesses.

These commands must not gain a second build evaluator by accident. If a
diagnostic later becomes a build workflow, promote it to the session contract
with its own parity proof.

## Explicit non-goals

- No evaluator formula changes.
- No legality, policy, ranking, Pareto, archive, or search semantic changes.
- No ALNS/UCB/controller research or rerun of `IMPROVE-TOPOLOGY-001`.
- No macro or hierarchical improve, GA, or Search Space Compiler.
- No discover productionization in M29; it remains a separate lane.
- No performance target, cache redesign, or optimization based on the single
  M28 action observation.
- No UI framework.
- No fixture repin, data refresh, or live-sheet claim.

## Stop conditions

- Identical build/context/roll/data/evaluator inputs produce different
  evaluation or comparison values.
- A command needs a second policy, target, execution, roll, or confidence
  interpretation.
- Imported-roll improve could only be made to work by silently using nominal
  rolls.
- A result or archive would need to move from its existing operation owner
  into the session.
- Implementation requires an undeclared impact class or changes semantic
  formulas, legality, policy, ranking, or search coverage.
- Compatibility cannot be preserved without an owner decision.
- Data drift or live-sheet capture is the only remaining issue; record it as a
  separate evidence lane and stop M29 work.

## Evidence output

Write an M29 evidence report that separates:

- command paths migrated;
- duplicated plumbing removed;
- compatibility and deprecation decisions;
- semantic parity observations and test counts;
- assumptions and provenance shown to users;
- commands intentionally left outside the session and why;
- remaining unknowns and evidence lanes.

Do not mark M29 complete until the acceptance tests and documentation update
are recorded on the final tree.

## Handoff

- SHA
- impact classes and invariants
- command paths and files changed
- focused parity gates and actual counts
- compatibility decisions
- semantic/fingerprint disposition
- known limitations and separate evidence debt
- `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`
