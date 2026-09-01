# M26-B repair composition boundary preflight

## Current behavior

The production Layer-1 repair service solves base gear and then runs the
complete authoritative gates. It rejects item requirements before the search
attribute repair can receive the candidate. Existing local gear repair can
carry an illegal working build through addon and attribute stages, then run
the skill allocator when effective skill levels change.

## Relevant implementation

- `crates/gd-search/src/constraint_kernel.rs` owns Layer-1 solve and repair.
- `crates/gd-search/src/search.rs` owns addon, attribute, skill, and final
  repair helpers.
- `crates/gd-constraints` owns the solver-independent model and HiGHS adapter.
- `BuildValidator`, `CompiledBuildPolicy`, folded requirements, and the
  constraint report are the authoritative final checks.

## Invariants and evidence

- `INV-SRCH-01`, `INV-SRCH-07`, `INV-SRCH-08`, and `INV-SRCH-09` apply.
- `evidence/m25/constraint-kernel-repair.md` proves strict Layer-1 repair.
- `evidence/m26/alns-repair-preflight.md` records the requirement-trap gap.
- `evidence/m26/alns-adequacy-gate.md` records the blocked ALNS study.

## Exact gap

The strict repair API treats the complete requirements gate as an immediate
post-kernel gate. A composition-aware caller needs a separate typed path that
allows only an attribute requirement deficit to reach the existing attribute
allocator. Level requirements and structural errors remain immediate kernel
failures. Addon, attribute, and skill stages must be explicitly requested and
allowed by the compiled policy.

## Planned changes

- Add typed composition request, stage permissions, and stage failure outcomes.
- Add a separate composition-aware repair method at the search boundary.
- Reuse the existing working staged build and allocators.
- Run all authoritative gates after the permitted stages complete.
- Add focused requirement, policy, level, skill, and unchanged-candidate tests.
- Add the M26-B invariant and evidence report.

## Impact and non-goals

Impact classes: `LEGALITY`, `POLICY`, `SEARCH_COVERAGE`, and `EVIDENCE`.

This change does not alter HiGHS variables, evaluator formulas, ranking,
default search, ALNS, or persisted identities. It does not add attributes,
skills, addons, or DPS to the mathematical model.

## Stop conditions

Stop if final authoritative gates must be weakened, if a new solver domain is
required, or if the implementation needs a second allocator or evaluator
path.
