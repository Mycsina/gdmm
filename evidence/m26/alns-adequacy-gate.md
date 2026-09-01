# ALNS adequacy gate — repair-limited stop

Status: `REPAIR-LIMITED`.

## Scope

This checkpoint tested whether the Layer-1 restricted repair boundary can serve
the next ALNS study. It did not judge ALNS as a controller. No evaluator
semantics, ranking, default search path, ALNS operator configuration, or
production cap changed.

The implementation base was `8dfcdd9`. The disposable experiment was based on
`517de54` and is evidence only. Production changes in this checkpoint are
limited to the generic repair request minimum, policy-baseline anchoring for
maximum change budgets, focused regression tests, and documentation.

## Results

| Case | Result |
| --- | --- |
| Synthetic two-slot transition | Passed; exact two base changes |
| Synthetic four-slot set/package transition | Passed; exact four base changes |
| Requirement trap | `REPAIR-LIMITED` |
| Specialized +skill reallocation | Passed independently; no kernel base candidate |
| Grenado Main Hand + Off Hand | Passed; 2,433 / 2,506 candidates; 2 slots |
| Grenado Head + Shoulders + Chest + Hands | Passed; 744 / 712 / 681 / 215 candidates; 4 slots |

The two Grenado assignments passed completeness, central validator, policy,
requirements, constraint-report, and set-parity gates. The two-slot model had
5,453 variables, 7,574 rows, and 7,550,906 nonzeros. Its recorded total/backend
times were 6,622.476/5,909 ms. The four-slot model had 3,031 variables, 370
rows, and 12,624 nonzeros. Its recorded total/backend times were 197.651/133
ms.

## Blocking finding

The requirement-trap witness replaces Head with an item requiring 100 strength.
Existing attribute repair can make the candidate legal when it receives that
candidate. The kernel requirements gate runs first, so it returns
`AuthoritativeRejection` and never emits the candidate to attribute repair.
This is a repair ordering/representation limit. It is not a HiGHS failure and
does not show that ALNS is ineffective.

The specialized +skill test passed, but it starts from an addon-only fixture.
It does not prove that a kernel-produced base candidate can reach skill
reallocation.

## Decision and next smallest fix

`REPAIR-LIMITED`. Do not report `PASS`, `LOCAL-ONLY`, or `CONTROLLER-FAIL` for
ALNS. Make requirement and attribute repair composable with solver-backed gear
repair, or define a narrower study whose transitions the current kernel can
represent. Do not start ALNS tuning, macro-search, or a general mechanics
campaign from this evidence.

## Semantic and fingerprint disposition

The repair request gained an optional minimum change count. `None` preserves
the previous one-change behavior. The effective maximum remains the
intersection of request and policy limits. The policy maximum now uses the
immutable compiled-policy baseline when the incumbent has already moved.
These changes affect only restricted-repair feasibility and invalid-request
diagnostics. They do not change evaluator values, default search behavior,
persisted formats, evaluator fingerprints, or semantic version identity.

No fixture was repinned. Owner evidence remains unchanged and outstanding.
