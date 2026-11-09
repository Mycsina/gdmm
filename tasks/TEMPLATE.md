# TASK-ID — short task name

Status: PLANNED | ACTIVE | WAITING_FOR_EVIDENCE | BLOCKED | COMPLETE | REFUTED

## Why now

State the measured problem or user workflow that makes this task current.

Do not use “would be nice” as a milestone justification.

## Decision/question

Write one sentence that this task must answer.

## Impact classes

Choose from:

`DATA MODEL LEGALITY POLICY EVALUATION CONFIDENCE RANKING SEARCH_COVERAGE SEARCH_PERF PERSISTENCE INTERACTION EVIDENCE`

Any newly required impact class is a stop/replan event.

## Invariants

List exact IDs from `docs/INVARIANTS.md`.

## Read set

Only the minimum required:

- source entrypoints;
- relevant claim sections in the existing GD wiki (`../../knowledge/`);
- architecture section;
- relevant tests.

## Write set

Expected files/modules.

If implementation discovers a materially wider write set, report it.

## Inputs/evidence

List current evidence and owner dependencies.

Mark owner evidence as non-blocking when unrelated work can continue.

## Scope

Exact implementation/research actions.

## Non-goals

Be explicit.

## Acceptance

Prefer observable contracts.

For search:

- deterministic fixtures;
- fixed seeds/evaluation budgets;
- first-feasible timing/evaluation count;
- legal/accepted proposal rate;
- front/result comparison.

For evaluator:

- controlled delta/ledger;
- current evidence;
- confidence;
- semantic-version disposition.

## Stop conditions

Examples:

- premise disproved;
- required mechanic lacks evidence;
- implementation needs an undeclared impact class;
- benchmark shows intervention does not affect the measured bottleneck;
- owner evidence is the only remaining discriminator.

A negative result is a valid task result.

## Gates

Focused gates first.

Full accepted project gate only at integration/checkpoint boundary unless the task explicitly requires otherwise.

## Knowledge output

Update the relevant existing topic chapter in `../../knowledge/`. Link its
section from the active task and `STATE.md`. Do not create an evidence file,
replacement report archive, or another wiki.

Must separate:

- observation;
- interpretation;
- decision;
- remaining unknown.

## Handoff

- SHA
- impact classes
- invariants
- before/after
- tests
- version/fingerprint disposition
- evidence
- limitations
- MERGE / DO_NOT_MERGE / WAITING_FOR_EVIDENCE
