# Grenado damage-stage engine trace

Status: static evidence report. No production code changed.

## Scope

This report tests only the competing causes named in
`evidence/m23/residual-ledger-owner.md`:

- skill-side percentage routing;
- chance-gated modifier routing;
- exclusion of a skill or modifier from the damage sheet; and
- an unnamed flat-damage composition alternative.

The trace stops at the earliest known Grenado sheet divergence. It does not
attempt a general `Game.dll` survey, live capture, process attachment, code
patch, injection, or execution of an unknown binary.

## Exact artifacts

The static trace used the installed 64-bit game library and its data file:

| artifact | size | SHA-256 |
|---|---:|---|
| `x64/Game.dll` | 11,175,936 | `d91c184b65ace035672403a00eb7ba4f67dc506e635b6090d77c1d54b91e48d7` |
| `database/database.arz` | 58,543,495 | `2ad6d379285cfb745462316949e8d59e9450cb58a13f9ffa2fdeb70193183bfd` |

The executable hash recorded by the save ledger is
`219e5506875e49d00f3879bc8cd53bc87a65a0b6ecd81edaea42eebc465d641d`.
That is the x64 `Grim Dawn.exe` hash, not the `Game.dll` hash above. The
data fingerprint recorded by the ledger is
`d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d`.

The addresses below are image addresses in this exact `Game.dll`, linked at
`0x180000000`. Symbols were read with `rabin2`; code was disassembled with
read-only `r2` commands.

## Findings

### 1. Ordinary values, chance values, ordinary modifiers, and chance modifiers use separate channels

**Observation.** `SkillAttributeAccumulator` exports four distinct methods:

- `AddValue` at `0x1805089e0`, writing the array at `this + 0x08`;
- `AddChanceValue` at `0x1805089f0`, writing `this + 0x1c`;
- `AddModifier` at `0x180508a00`, writing `this + 0x30`; and
- `AddChanceModifier` at `0x180508a10`, writing `this + 0x44`.

`SkillAttributeVal::AddToAccumulator` at `0x1805083e0` calls the first two
virtual slots (`+0x08` and `+0x10`) for its ordinary and chance outputs.
`SkillAttributeMod::AddToAccumulator` at `0x1805084f0` calls the next two
slots (`+0x18` and `+0x20`) for its ordinary and chance outputs.

**Interpretation.** The engine does not put a chance-gated modifier into the
ordinary modifier bucket at collection time. This directly supports a
separate skill-side chance-routing stage.

**Confidence:** confirmed for accumulator routing.

### 2. A triggered chance attribute supplies its authored value, not a fitted expected value

**Observation.** `SkillAttribute::GetTotalValue` at `0x180507c00` reads a
chance field, compares it with `0` and `100`, performs a random test for an
intermediate chance, and places the attribute's full level value in the
chance output when the test succeeds. `SkillAttribute::GetValue` at
`0x180507b00` independently selects and clamps the level-indexed value.

The producer functions then route the normal result to `AddValue` or
`AddModifier`, and the triggered result to `AddChanceValue` or
`AddChanceModifier` (`SkillAttributeVal::AddToAccumulator` at `0x1805083e0`;
`SkillAttributeMod::AddToAccumulator` at `0x1805084f0`).

**Interpretation.** Runtime combat collection is full-value and chance-gated.
This trace does not prove that every damage-sheet path uses the same random
operation. A separate display path exists: `CombatDisplayAccumulator` sets
its chance state in the constructor at `0x180108540`, and
`GetChanceMultiplier` at `0x1801085d0` can convert a 0--100 value to a
0--1 multiplier. Those are two anchors for display chance handling, but they
do not identify which Grenado field is paired with that display state.

**Confidence:** confirmed for runtime attribute routing; supported but not
field-specific for display weighting.

### 3. Skill-side modifiers flow through the skill chain before accumulation

**Observation.** `Skill::AddModifierSkillAttributes` at `0x18047d9c0`
iterates its modifier lists, checks the object type as `Skill_Modifier`, and
invokes the modifier's skill-attribute collection slot. The named
`Skill_Modifier::CollectModifierSkillAttributes` entry is at `0x1804e4d80`.

`SkillAttributeStore::AddToAccumulator` at `0x180508cb0` iterates the stored
attributes and invokes each attribute's virtual `AddToAccumulator` method.
`SkillProfile::GetSkillAttributes` at `0x180531a80` forwards the profile's
skill-attribute store with a scale of `1.0`.

**Interpretation.** A modifier attached to the Grenado skill chain has a
distinct producer path from a generic character pool. This is consistent
with the residual ledger's boundary at the skill-side percentage stage. It
does not establish that a particular Grenado record is omitted from the
sheet.

**Confidence:** confirmed for the producer path; supported for the ledger
stage attribution.

### 4. The accumulator consumer has an explicit chance inclusion switch

**Observation.** `SkillAttributeAccumulator::GetValue(type, bool)` at
`0x180508a20` reads the ordinary value and modifier arrays. When its boolean
argument is true, it also adds the chance-value and chance-modifier arrays.
It then applies the modifier as:

```text
base + abs(base) * modifier / 100
```

The ordinary and chance arrays are independently loaded at offsets `+0x08`,
`+0x1c`, `+0x30`, and `+0x44`; the scaling constant is `0.01` at
`0x180775050`. `SkillAttributeStore::AddToAccumulator` at `0x180508cb0`
is the producer-side loop that supplies these accumulator channels.

**Interpretation.** The engine has a concrete boundary at which chance
channels are either included or excluded. Therefore a model rule that folds
chance-gated skill modifiers into ordinary percentage totals before this
boundary can produce the wrong sheet result. The boolean's caller-specific
meaning is not resolved by this narrow trace.

**Confidence:** confirmed for the consumer operation; unknown for the
Grenado caller's boolean choice.

## Hypothesis assessment

### Skill-side percentage or chance routing

This is the best-supported explanation for the earliest known model
boundary. The ledger places the residual after flat damage and conversion and
before the final tooltip multiplier. The exact binary path above confirms
that skill attributes and chance modifiers have separate collection and
consumption channels.

What remains unknown is the current owner's game-derived magnitude. The old
fixture's historical per-type comparison had lightning `2607` in game versus
`2858` in the model, a difference of about `251`, but that capture is not a
current owner acceptance target.

**Assessment:** supported; no constant fitted.

### Sheet exclusion

The static trace confirms that `SkillManager::GetSkillAttributes` at
`0x1805192e0` collects eligible skill lists and that
`SkillProfile::GetSkillAttributes` at `0x180531a80` forwards a profile store.
It does not contain a Tempest-specific exclusion proof. The generic collector
has eligibility checks, but this pass did not map them to the `tier2_13e.dbr`
Tempest record or to the current Grenado sheet call.

The old `2607` versus `2858` lightning difference is compatible with the
ledger's +250 Tempest lightning hypothesis, but it is not unique evidence for
exclusion. Flat composition, sheet-only skill mix, and saved/live toggle
differences remain alternatives.

**Assessment:** plausible, not established.

### Flat-damage composition alternative

This pass found no named producer or consumer that identifies the remaining
flat term. The accumulator trace shows where ordinary and chance values enter
the skill-side calculation, but it does not show which flat records the
damage sheet selects for Grenado. No flat constant was inferred or fitted.

**Assessment:** unresolved alternative.

## Falsifying tests

1. Capture the current fixed-owner Grenado sheet and full tooltip. Record
   game build, difficulty, forms, active toggles, temporary effects, and
   exact save provenance.
2. Remove gear and temporary effects, then capture naked Grenado. This tests
   the skill-side producer path separately from equipped character pools.
3. Attempt to remove only the Tempest star when that is a legal one-star
   change under the current devotion affinities. If it is not legal, record
   the affinity blocker and do not replace it with a multi-star respec; that
   would not be controlled evidence. If the legal one-star removal leaves the
   lightning row unchanged, that supports sheet exclusion. If it falls by
   about 250, that supports sheet inclusion. The old capture is only a
   historical test of this prediction.
4. Use a controlled 0%, intermediate, and 100% chance modifier. Compare
   repeated combat output with the damage sheet. This separates runtime
   full-value routing from display expected-value treatment.
5. Add one known flat-damage source at a time. A residual that moves with
   that source identifies flat composition; a residual that does not move
   points back to routing or sheet selection.

## Exact limits

This report does not establish:

- the current owner's live tooltip or sheet values;
- the exact Grenado caller and boolean passed to `GetValue(type, bool)`;
- whether Tempest is included in the current sheet;
- the exact flat-damage composition used by the sheet; or
- an implementation rule for unsupported DoT slow-modifier chances.

The report therefore recommends no production-code change from this trace
alone. Keep skill-side chance routing explicit, keep Tempest treatment
unresolved until a controlled capture or stronger call-site evidence exists,
and retain the old fixture only as semantic regression evidence.
