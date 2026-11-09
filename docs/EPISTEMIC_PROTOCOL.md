# gdmm epistemic and evidence protocol

## Current storage rule — owner instruction, 2026-11-08

The existing GD wiki at `../../knowledge/` is the sole home for durable research
findings. Consolidate important facts, applicability identities, methods,
uncertainty, and unresolved questions into its existing topic chapters before
removing the evidence-file collection. Do not create another archive or wiki.
Necessary business-test inputs remain fixtures, without historical log bundles.

The artifact-retention and new-evidence-file procedures below are superseded.
Their rules for claim honesty still apply: distinguish observation from
inference and product decisions; label approximations; identify code, game,
and context where relevant; explain dated corrections; never invent live proof.
Control files index the active work and link to the wiki. Production code must
not depend on these knowledge files.

## Historical protocol (artifact storage superseded)

gdmm already treats model confidence and provenance as first-class product concepts.

The repository should treat its own engineering knowledge the same way.

The purpose of this protocol is to make knowledge **accretive**: new evidence adds or supersedes claims without forcing future agents to reconstruct history.

## 1. Four kinds of project knowledge

Do not mix these in one undifferentiated roadmap.

### Derived facts

Facts that code/tools can regenerate:

- CLI surfaces;
- test counts;
- field coverage counts;
- fingerprints;
- evaluator semantic version;
- current benchmark telemetry.

Prefer generated diagnostics over manually copying these into long-lived architecture documents.

### Normative contracts

Stable rules we intentionally preserve:

- architecture;
- invariants;
- fail-closed behavior;
- ownership boundaries.

These live in `SYSTEM.md` and `docs/INVARIANTS.md`.

### Decisions

Choices among valid alternatives:

- survival does not model CC;
- product fronts stay 2-4D;
- ALNS remains provisional pending adequacy evidence;
- owner evidence is non-blocking.

Decisions should have explicit rationale and evidence references.

### Historical evidence

Captures, benchmark reports, reverse-engineering notes, acceptance runs, and postmortems.

These are immutable artifacts.

## 2. Evidence status

Every important evidence artifact should be indexable as one of:

- `CURRENT` — best accepted evidence for the claim.
- `PARTIAL` — useful but incomplete.
- `WAITING_FOR_OWNER_EVIDENCE`.
- `SUPERSEDED` — retained history, no longer current.
- `REFUTED` — preserved because the negative result matters.
- `HISTORICAL` — no longer an active claim but still provenance.

Do not delete negative experiments merely because they failed.

M24-B is an example of valuable `REFUTED/NEGATIVE` evidence.

## 3. Claim identity

Important claims should have short stable IDs in reports/indexes.

Examples:

```text
SRCH-INIT-001  full-scale initialization starves adaptive search
SRCH-ALNS-001  ALNS global basin adequacy
MECH-ONS-001   Onslaught generator semantics
MECH-ONS-002   Onslaught consumer semantics
EVAL-SHEET-001 current owner sheet reconciliation
GEAR-PAIR-001  bounded owned pair advice
```

A claim record should state:

- claim;
- status;
- scope;
- evidence file(s);
- code/data identities where relevant;
- confidence/strength;
- supersedes/superseded-by;
- open falsifier or missing observation.

Do not create a graph database. Markdown front matter or a compact index is sufficient.

## 4. Applicability identity

For numerical/semantic claims, record the subset that matters:

- git commit;
- dirty/clean state when relevant;
- Cargo.lock/binary identity for benchmark lineage where relevant;
- game-data fingerprint;
- evaluator semantic version;
- benchmark/search configuration fingerprint;
- target/execution profile;
- seed/budget/threading for heuristic search;
- owner capture identity for empirical claims.

Not every prose note needs every field. Use the minimum that prevents accidental reuse across incompatible states.

## 5. Supersession

When new evidence changes a claim:

1. write a new evidence artifact;
2. update the current claim/index;
3. mark the previous artifact `SUPERSEDED` or `REFUTED`;
4. link both directions;
5. explain the causal reason for the changed conclusion.

Do not silently edit the old report's numbers.

## 6. Architecture decisions

A durable architecture decision should answer:

- Context — what measured problem exists?
- Decision — what boundary/approach is chosen?
- Alternatives considered.
- Why rejected.
- Evidence.
- Consequences.
- Revisit trigger.

A decision without a revisit trigger tends to become dogma.

Example:

```text
Decision:
ALNS remains the default local/portfolio controller.

Revisit when:
multi-seed feasible-start studies show persistent non-overlapping basins,
accepted-move starvation, or topology fixtures that existing repair
operators cannot cross.
```

## 7. Research backlog

Backlog entries are not tasks.

Each entry states:

- why it is not currently product-blocking;
- trigger that would promote it;
- required evidence.

This prevents “interesting” work from becoming accidental milestone scope.

## 8. Owner evidence

Owner evidence is an external dependency, not an excuse to fabricate closure.

Task state may become:

`WAITING_FOR_OWNER_EVIDENCE`

Unrelated autonomous work continues.

The capture request must be the smallest discriminating experiment and must state what each possible outcome means.

## 9. Evidence-to-code loop

For semantic changes:

```text
observation / rule evidence
 -> named claim
 -> implementation
 -> focused regression
 -> provenance/confidence disposition
 -> semantic identity disposition
 -> current claim/index update
```

For search changes:

```text
measured bottleneck
 -> hypothesis
 -> bounded intervention
 -> deterministic/seeded comparison
 -> accept/refute
 -> next decision
```

Do not implement a broad architecture merely because it could plausibly help.

## 10. Agent context rule

An agent should load current evidence by claim ID, not by searching historical prose.

Long term, add a lightweight `scripts/agent-context <task>` command that emits:

- current branch/commit/tree status;
- active task;
- invariant IDs;
- current claim/evidence links;
- relevant semantic versions/fingerprints;
- required focused gates.

The tool should read existing manifests/doc front matter. It must not create a second source of truth.
