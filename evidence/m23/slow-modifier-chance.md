# Offensive slow modifier chance

Date: 2026-08-27

## Verdict

- Direct damage `offensive{Type}ModifierChance`: **Supported** for the
  deterministic evaluator's expected-value path. A non-zero chance weights
  its paired direct modifier by `chance / 100`. The live combat path remains
  a full-value chance roll; the evaluator does not model that variance.
- Damage over time `offensiveSlow{Type}ModifierChance`:
  **Unsupported**. The model does not apply a guessed rule to these fields.

The overall task result is therefore **Unsupported for DoT chance semantics**.
No evaluator rule was changed.

## Question and hypotheses

Question: Does `offensiveSlow{Type}ModifierChance` weight the DoT damage
modifier, the DoT application, the duration, or a different duration-damage
stage?

The candidate rules were:

1. expected-value damage: `modifier * chance / 100`;
2. Bernoulli full modifier on each DoT application;
3. chance gates application or duration instead of damage;
4. a separate duration-damage accumulator rule.

The existing evidence distinguishes direct modifier accumulation from DoT
processing, but does not select one of these DoT rules.

## Evidence

### Existing repository evidence

`evidence/m23/modsum.md` explicitly limits the M23 expected-value change to
direct `offensive{Type}Modifier` fields. It states that the installed data
contains the slow modifier chance families, but that the engine verdict does
not establish their DoT semantics.

`crates/gd-evaluator/src/build.rs` maps direct chance fields into
`ChanceRoute` and `SkillInputs::bonus`. It does not map
`offensiveSlow{Type}ModifierChance`. `compute_dot` consumes a DoT source's
`offensiveSlow{Type}Modifier` as a percentage and has no chance input. This
means that applying `chance / 100` there would be an unsupported extrapolation.

`crates/gd-data/src/coverage.rs` lists all six common elemental/physical/poison
DoT modifier chance fields as explicit unsupported debt. The focused audit test
now protects that classification.

### Exact game binary

The local x64 binary identifies itself as Steam build `24619876`:

- `Game.dll` SHA-256:
  `d91c184b65ace035672403a00eb7ba4f67dc506e635b6090d77c1d54b91e48d7`
- `database.arz` SHA-256:
  `2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd`

Read-only symbol and control-flow triage found:

- `SkillAttribute::GetModifierChance` returns the chance field at object
  offset `0x54`.
- `SkillAttribute::GetChance(index)` reads a separate per-level chance array
  and clamps the index to the array length.
- The binary has separate direct and duration-damage families:
  `CombatAttributeAbsDamageMod` and `CombatAttributeDurDamageMod`.
- `CombatAttributeDurDamageMod` stores and exposes separate damage and total
  duration values. The inspected duration methods do not establish how
  `GetModifierChance` is joined to either value.
- `CombatDisplayAccumulator::GetChanceMultiplier` provides an
  expected-value-style display multiplier, while
  `CombatAttributeAccumulator::EvaluateChance` provides a runtime random
  chance path.

These symbols support the direct-versus-duration separation and the existence
of both display and runtime chance paths. They do not prove the DoT pairing or
application timing for `offensiveSlow{Type}ModifierChance`.

## Discriminating experiment still required

Use a clean skill with one DoT source and a controlled pair of states:

- same DoT min/max and duration;
- same `offensiveSlow{Type}Modifier` value;
- only `offensiveSlow{Type}ModifierChance` changes, for example 0% to 50%;
- capture both the DoT tooltip and enough repeated ticks or applications to
  separate damage weighting from application/duration gating.

The capture must use the exact binary and database fingerprints above. Until
that capture or equivalent producer/consumer trace exists, the field remains
explicitly Unsupported.

## Validation

Focused test:

```text
cargo test -p gd-model audit::tests::classify_field_returns_each_contract_state
```

The test confirms that the six common DoT modifier chance fields remain
`FieldSupport::Unsupported`. No fixtures or evaluator outputs were changed.
