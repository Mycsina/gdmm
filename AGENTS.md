# gdmm agent operating contract

This is the first file every coding or research agent reads.

The repository is designed so an agent can answer five questions quickly:

1. What is true now?
2. What is the active decision or task?
3. Which contracts must not change?
4. What evidence supports the relevant behavior?
5. What is the smallest verification that proves the requested change?

Do not reconstruct current state from milestone history.

## 1. Truth hierarchy

Use sources in this order.

1. **Current code and generated diagnostics** — authoritative for implementation facts.
2. **`STATE.md`** — current human-maintained project intent, active checkpoint, blockers, and latest accepted evidence.
3. **`SYSTEM.md`** — stable architecture and abstraction contracts.
4. **`docs/INVARIANTS.md`** — cross-cutting semantic contracts.
5. **Active task brief in `tasks/`** — scope, proof obligations, stop conditions.
6. **Existing GD wiki (`../knowledge/`)** — empirical findings, applicability,
   known modeling limits, and unresolved questions referenced by the above.
7. **Accepted ADRs / architecture decisions** — why the current design exists.
8. **`OPTIMIZER_PROGRESS.md`** — append-only historical semantic-change log.
9. Historical milestone briefs and superseded evidence.

A newer document is not automatically more authoritative. Current code plus explicit supersession wins.

## 2. Fast orientation protocol

Before editing:

1. Read this file.
2. Read `STATE.md`.
3. Read the active task brief.
4. Read only the invariant IDs and evidence IDs referenced by that task.
5. Inspect the implementation entrypoints named by the task.
6. Produce a preflight before changing code.

Do not begin by reading all of `OPTIMIZER_PROGRESS.md`, every evidence file, or old milestone plans.

### Required preflight

Every implementation agent writes:

- current behavior;
- relevant types/modules;
- invariant IDs affected;
- evidence inputs;
- exact gap;
- planned files;
- semantic impact class;
- tests/benchmarks required;
- explicit non-goals;
- stop conditions.

If the observed repository state contradicts the task brief, STOP and report the contradiction. Do not silently reinterpret the task.

## 3. The five planes

Think about gdmm as five connected planes.

### Semantic plane

Defines what game data and a build mean.

`DataSnapshot -> typed GameModel -> Build -> legality -> BuildPolicy -> EvaluationContext -> EvaluationResult`

Search and CLI code may consume these semantics. They must not redefine them.

### Optimization plane

Finds builds using the semantic plane.

`FeasibleInitializer -> solver/operator portfolio -> search strategy -> candidate gate -> Pareto/front`

ALNS is one replaceable strategy. It is not a semantic dependency.

### Interaction plane

Owns user workflows.

`EvaluationSession -> actions/deltas -> compare -> improve/discover/swap -> CLI/UI`

Interaction code must compose existing semantics rather than create alternate evaluators.

### Epistemic plane

Tracks why results should be trusted.

`claim -> evidence -> confidence -> provenance -> supersession`

The repository's own knowledge follows the same honesty rule as evaluator confidence: unknowns remain named unknowns.

### Control plane

Tells agents what work is current and what proof is required.

`STATE -> ROADMAP -> active task -> impact class -> gates -> evidence -> handoff`

Control-plane files are never imported by production crates.

## 4. Change impact classes

Every task declares one or more impact classes.

- `DATA`: parser, normalization, game-data identity.
- `MODEL`: canonical typed representation, no numerical semantics by itself.
- `LEGALITY`: game-feasible universe.
- `POLICY`: user-permitted subset of the legal universe.
- `EVALUATION`: numbers for an identical resolved build/context.
- `CONFIDENCE`: trust/provenance metadata.
- `RANKING`: ordering/objective with evaluator numbers unchanged.
- `SEARCH_COVERAGE`: which candidates can be reached; evaluator/ranking unchanged.
- `SEARCH_PERF`: implementation performance only; candidate semantics unchanged.
- `PERSISTENCE`: serialized formats or cache/checkpoint identity.
- `INTERACTION`: CLI/session/UI behavior only.
- `EVIDENCE`: diagnostics/docs only.

A task may not expand into an undeclared impact class without owner/orchestrator review.

## 5. Gate economy

Do not run every expensive gate after every edit.

Use the smallest proof that matches the impact class.

Examples:

- pure `EVIDENCE`: focused diagnostics/docs checks;
- `INTERACTION`: focused CLI tests + format/lint;
- `SEARCH_PERF`: deterministic parity test + targeted benchmark;
- `SEARCH_COVERAGE`: known-optimum retention + affected search tests;
- `LEGALITY/POLICY`: centralized validator/policy invariants + affected search paths;
- `EVALUATION`: focused semantic fixture, ledger/differential test, semantic-version disposition;
- `PERSISTENCE`: round-trip/backward-compatibility tests.

Run the full accepted project gate at integration/checkpoint boundaries.

Never change production semantics to satisfy a wall-clock test under CPU contention.

## 6. Semantic-change discipline

For every semantic change, answer explicitly:

- Did identical inputs produce different evaluation numbers?
- Did the legal or policy-feasible universe change?
- Did ranking change?
- Did reachable search coverage change?
- Did persisted identity/schema change?
- Does evaluator semantic identity change?
- Does benchmark identity change?
- Which fixture moved, and why?

No unexplained repins.

No fitted residual constants.

No owner/live evidence may be invented.

## 7. Worktree and concurrency rules

- One implementation responsibility per worktree.
- One integration owner.
- Shared hot files are serialized, not concurrently edited.
- Long benchmarks/test gates run without competing compilation/search workloads.
- Never nest uncontrolled Rayon/process parallelism.
- Remove merged agent worktrees/branches at checkpoint close.
- Preserve unrelated owner/untracked evidence.

## 8. Agent handoff contract

Every subtask ends with a compact handoff:

- commit SHA;
- impact classes;
- files changed;
- invariants touched;
- evidence produced;
- focused gates and actual counts;
- semantic/fingerprint disposition;
- known limitations;
- remaining owner evidence;
- recommendation: `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`.

A handoff must distinguish facts from recommendations.

## 9. Search-specific rule

Do not assume ALNS is the global solution.

The optimization contract is:

`feasible seed(s) -> strategy -> ordinary candidate Build -> centralized validation/policy -> evaluation -> archive`

Initializers, ALNS, macro-neighborhood search, exact subsystem solvers, or a future strategy may be replaced independently if they preserve the contract.

A search algorithm may temporarily use private partial states internally, but evaluator and archive boundaries consume ordinary complete builds.

## 10. Evidence-specific rule

The owner's 2026-11-08 instruction replaces evidence-file retention. Important
findings belong in the existing GD wiki at `../knowledge/`. Remove the evidence
collection after its important information is preserved there. Do not create a
replacement archive, report tree, or second wiki.

Record observations, identities, methods, limits, and unresolved questions in
the relevant existing wiki chapter. Date corrections and explain superseded
claims. A documented approximation is not a missing game rule. Test inputs that
remain necessary for a business rule belong in `fixtures/`, without historical
log collections. Keep production semantics independent of wiki/control files.

See `docs/EPISTEMIC_PROTOCOL.md`.

## 11. Where to look

The existing GD wiki is `/Volumes/Projects/gd/knowledge`. The relative
`../knowledge/` path assumes the main checkout; resolve the absolute wiki path
when working from another worktree.

- Current truth and checkpoint: `STATE.md`
- Stable architecture: `SYSTEM.md`
- Cross-cutting contracts: `docs/INVARIANTS.md`
- Near-future decisions: `ROADMAP.md`
- Evidence rules: `docs/EPISTEMIC_PROTOCOL.md`
- Active task protocol: `tasks/TEMPLATE.md`
- Historical semantic changes: `OPTIMIZER_PROGRESS.md`
- Parked research: `RESEARCH_BACKLOG.md`

If a task cannot be located through this chain, the control plane is broken. Fix the index before adding another parallel source of truth.
