# M23 Wave 2 — BuildPolicy (owner directive, 2026-08-15)

## Primary goal

Implement one first-class BuildPolicy abstraction describing exactly what
an existing-build optimization is allowed to change.

Workflows it must serve:

- improve this build, skills only
- improve this build, devotions only
- keep all gear but optimize skills + devotions
- allow at most one item replacement
- keep Grenado at >= 16 hard points
- require a particular devotion
- freeze this gear slot
- optimize components and augments without replacing the base items

Design rule:

```
Build
+ BuildPolicy
+ EvaluationProfile
+ Search
```

Do NOT create separate optimization engines for skills-only,
devotions-only, gear-only, etc.

Reuse: the exact skill allocator, the devotion final-layout search, the
exact attribute allocator, the gear locks, ALNS, warm-start support, the
joint attr/gear oracle, the archive/frontier repair machinery, and the
BuildDelta/evaluator infrastructure.

Do not add another general optimizer algorithm during this wave.

## Current status at `23bb60b`

P0-D is complete as an investigation, and P0-D2 defined the audit contract.
Explicitly unsupported fields are reported debt; unclassified fields still
fail the strict development audit. P0-E is complete. B1 is complete and
preserves unrestricted search behavior. P0-E2 is complete at `34306e7`. B2 is
complete at `405a959`. B3 is complete at `5fc54f2` and merged at `23bb60b`.
The Wave 2 branch gate is complete.

Gate results: fast tests passed 733 with 63 skipped. The full branch run
passed 792, with 14 slow and 4 skipped. Workspace doc tests passed 0 and
failed 0. Clippy reported the same eight known warning locations. The strict
audit remains red by contract. It reports 30,062 unclassified record-field
pairs across 335 fields, plus one explicitly unsupported debt field on 102
records. The audit did not hide or mass relabel this debt.

This brief is retained as historical task context. The later optimizer stages
are complete. Do not use this old sequence as the current work order. The
next milestone is the interactive `EvaluationSession` after owner review.

## P0-D — pre-wave hygiene

Branch m23/p0d-dev-audit. The dev-mode strict audit reports unclassified fields
across the player-build data surface. The original diagnosis named two fields:

- armorClassification
- characterEnergyAbsorptionPercent

Release gates are green. Investigate, do not silence. Determine the field
dispositions and the real player-item boundary.

If it cannot: explicitly classify that record family as outside the
strict player-build evaluation surface, preserve strict auditing for
player-relevant records, add a test proving the exclusion boundary.

If it can: classify each new field as consumed, deliberately ignored, or
explicitly unsupported; model semantically relevant fields or leave them as
explicitly unsupported debt.

DO NOT: weaken the project to release-only audit gating; blanket-ignore
unknown game fields; add fake reads.

Acceptance: the investigation must identify the field dispositions and leave
unclassified player-relevant fields visible. A later owner-scoped campaign must
make the strict audit green. Release behavior must remain unchanged.

The P0-D investigation corrected its original premise. The named fields were
not an NPC-only update. `armorClassification` is deliberately ignored as
display metadata. `characterEnergyAbsorptionPercent` is explicitly
`Unsupported` debt and remains visible in the report without failing the audit.
Other fields remain `Unclassified` and keep the strict audit red. This is an
owner-scoped follow-up, not permission to weaken the audit.

## P0-E — player-item eligibility boundary

P0-E is complete before B2. The item database now computes one
`ItemDb::is_player_usable` predicate. It keeps the item namespace and
loot-referenced records, and removes NPC-only and actor-only records from
search slot pools. The current installed-data result removes 199 records and
keeps 16 legitimate `npcgear` drops.

The predicate is also the B2 boundary. Required items, legacy locks,
force-equip, set repair, gear beams, ALNS repairs, the attributes-and-gear
oracle, and target reseeds must use it. Imported non-player gear stays
resolvable for diagnosis, but validation rejects it with `NonPlayerItem`.

Do not exclude the complete `npcgear` family. Do not build recursive loot
resolution for this correction. Do not weaken strict auditing or add fake
field reads.

Evidence: `evidence/m23/p0d-dev-audit.md` and
`evidence/m23/p0e-item-eligibility.md`.

## B1 — BuildPolicy representation (m23/b1-build-policy)

Preflight report before code: existing relevant types/functions, existing
lock/constraint semantics, existing tests, proposed representation,
duplicate implementations to remove/absorb, files expected to change.

Representation only. B1 must NOT intentionally change search behavior.

Typed BuildPolicy with domains: masteries, skills, devotions, gear,
components, augments, attributes, rotation. Common concepts: Free,
FrozenToBaseline, Constrained. Do not force every subsystem into one
overly generic enum. FrozenToBaseline without a baseline must fail
closed.

Skills: pins refer to HARD INVESTED POINTS, not effective level. Support
exact hard rank, minimum, maximum, required (>0), forbidden (=0), free,
frozen to baseline. Resolve user-facing names/fragments to canonical IDs
at compile time. Ambiguous and unknown fragments fail. No fuzzy/string
matching inside the optimizer hot path.

Devotions: policy applies to the FINAL layout. Support free, frozen
final layout, required constellation, forbidden constellation. Do not mix
final-layout policy with respec path generation.

Gear: absorb/generalize the existing gear-lock semantics. One system
only. Legacy CLI lock arguments may remain but compile into BuildPolicy.
Support whole-slot frozen, base frozen with addons free, required base
item, free, component frozen/free, augment frozen/free.

Attributes: free, frozen to baseline. Reuse existing item requirement
legality. No second attribute requirement mechanism.

Masteries: frozen for existing-build optimization. No mastery mutation in
Wave 2. The type may represent an exact required pair for future
discovery.

Rotation: freeze/free the currently represented rotation/button state
only. No DSL.

Compilation: user/spec representation -> validation + canonical ID
resolution -> CompiledBuildPolicy -> search. Reject contradictions: skill
min > max, same devotion required and forbidden, FrozenToBaseline with no
baseline, frozen gear slot plus incompatible required base, ambiguous
names, unknown IDs, negative budgets later in B3.

Acceptance: default/unrestricted policy preserves existing behavior.
Bounded known-optimum regressions prove SearchConfig without meaningful
BuildPolicy == pre-Wave-2 semantics. No benchmark optimum changes because
B1 exists. If representation changes a winner, investigate before
merging.

## B2 — universal policy enforcement (complete at `405a959`)

Policy respected by EVERY search path that can change a build. Audit at
least: coordinate/random initialization, warm-start legalization, exact
skill allocator, devotion layout search, exact attribute allocator, gear
beam, set repair, affix selection, component selection, augment
selection, ALNS destroys, ALNS repairs, attrs+gear joint oracle,
target/frontier reseeding, candidate acceptance, final result validation,
archive insertion.

Two defense levels:
1. Operators avoid obviously forbidden proposals.
2. Centralized fail-closed policy validation rejects anything that slips.

Policy violations must be distinguishable from game-legality violations.
Introduce a PolicyReport or equivalent.

Critical invariants:
- For every accepted/reported/archived candidate:
  compiled_policy.validate(candidate) == OK
- Under a completely frozen policy, the baseline is the only legal
  structural build.

Legacy lock migration: --lock-item compiles into BuildPolicy.
Representative previous gear-lock tests must pass. One semantic
implementation of gear restrictions by the end of B2.

Fuzz/property testing: generate valid baselines, random compatible
policies, search/mutation sequences. No accepted candidate violates its
policy. Include adversarial mixed examples (Grenado >= 16, one devotion
required, one forbidden, head frozen, base boots free but component
frozen, attributes frozen). Run actual ALNS paths, not only
policy.validate unit tests.

Evidence: `evidence/m23/b2-policy-enforcement.md`. B2 passed its branch gate.
B3 follows B2 and is complete at `5fc54f2`.

## B3 — baseline-relative change budgets (complete at `5fc54f2`; merged at `23bb60b`)

Distance is ALWAYS candidate vs ORIGINAL BASELINE. Not accumulated
mutation cost, not candidate vs previous incumbent, not operation count.

Definitions:
- gear_base_changes = slots where candidate.base_item != baseline.base_item
  (affix changes do not count)
- component_changes = slots where candidate.component != baseline.component
- augment_changes = slots where candidate.augment != baseline.augment
- skill_points_moved = 0.5 * sum |candidate_hard[i] - baseline_hard[i]|,
  with the unspent pool as another bucket if unspent can differ.
  move one point A->B = 1; refund to unspent = 1; spend unspent = 1.
  Test explicitly.
- attribute_points_moved = 0.5 * L1(candidate, baseline distributions)
- devotion_stars_different = symmetric_difference(final star sets).len()
- constellations_different = symmetric_difference(completed sets).len()
- added_buttons = max(0, candidate_button_count - baseline_button_count)

Examples: max gear base changes 0/1, max skill points moved 10, max
devotion stars different 5, max components 3, max augments 3, max
attribute points moved 10, max added buttons 0. Mixed budgets compose.

Adversarial tests:
1. baseline -> A -> B where A is far and B returns close: B judged only by
   distance(B, baseline).
2. An out-of-budget ALNS proposal is rejected and does not permanently
   consume budget.
3. max gear changes = 1: no accepted candidate differs in two base slots,
   including via joint repair, target-cell reseeding, set repair,
   warm-start legalization.
4. max skill movement = 1: one transfer legal, two independent transfers
   not.
5. Frozen subsystem + nonzero budget: frozen wins.

B3 stores an immutable structural baseline. It enforces all eight budget
domains across search, repair, archive, reseed, and result paths. Detailed
evidence is in `evidence/m23/b3-change-budgets.md`.

## Wave 2D — integration gate

After B3 merges, do not begin Wave 3 in this task. Run: fmt, clippy
--workspace --all-targets --all-features, nextest fast, nextest full,
doc tests, and the strict dev audit. Report actual counts. No hardcoded
comparison counts.

Mandatory acceptance cases:
1. Unrestricted parity: no-policy searches preserve known-optimum bounded
   benchmarks; report changed canonical winners even at equal objective.
2. Freeze everything: only baseline structural state is legal.
3. Skills only: exact skill allocator result on a bounded fixture with a
   known optimum; everything else identical.
4. Devotions only: final layout legal/self-supporting; all else
   identical.
5. One-item upgrade: gear free, max gear base changes = 1; every
   reported/archived candidate changes <= 1 base slot.
6. Mixed policy: mastery pair frozen, main skill frozen, Grenado >= 16,
   one devotion required, another forbidden, one gear slot frozen,
   attributes frozen, rest free. Enough ALNS iterations. No violation.
7. Legacy lock compatibility: representative --lock-item cases compile
   into BuildPolicy and preserve semantics.
8. Fuzz: no accepted violating candidate.
9. Owner-build smoke: owner's imported Sorcerer, policy = masteries
   frozen, gear frozen, components frozen, augments frozen, attributes
   frozen, skills free, devotions free. Search runs, policy respected,
   output legal. No improvement required yet.

## Out of scope for Wave 2

gdmm improve final UX, change-cost Pareto dimension, ExecutionProfile,
50/75% DPS utilization, practical DPS presets, target x execution
ensembles, global discovery, semantic pins ("must remain fire-primary"),
playstyle DSL, HP as mandatory 9th dimension, new CP-SAT/general solver,
save writer, UI, exact item seed inversion, new survival simulation work,
>4D hypervolume work. Do not expand the task because an adjacent feature
appears convenient.

## Owner-evidence queue

Outstanding live captures are NONBLOCKING. Do not infer their results.
The confidence framework marks unresolved mechanics. New questions
requiring live evidence: write a precise capture request, mark
WAITING_FOR_OWNER_EVIDENCE, continue independent work.

## P0-E2 — legality before result insertion (complete at `34306e7`)

P0-E2 makes `BuildValidator` reject an invalid candidate before coordinate or
ALNS archive insertion. Optimize mode rejects imported non-player gear instead
of returning it as feasible.
Acceptance tests include `archive_gate_rejects_non_player_candidate_before_insertion`
and `optimize_rejects_imported_non_player_gear`.

## Merge / conflict rules

Order: P0-D -> P0-D2 -> P0-E -> B1 -> P0-E2 -> B2 -> B3 -> Wave 2
integration gate. Do not run B1/B2/B3 concurrently. Sequential semantic changes preferred over
merge-conflict speedups. Agents may run research/preflight concurrently
if they do not edit overlapping implementation state.

After each merge: fmt, clippy, fast tests, relevant focused semantic
tests. At the Wave 2 boundary: full tests, strict audit, fuzz acceptance,
bounded benchmark parity, real-build smoke.

## Reporting

Produce exactly one final report: evidence/m23/wave2-report.md with:
1. Final commit SHA.
2. Actual test/gate counts.
3. P0-D verdict and rationale.
4. BuildPolicy data model.
5. Policy compilation rules.
6. Legacy gear-lock absorption.
7. Every search/operator path audited for enforcement.
8. Change-budget definitions with formulas.
9. Bounded benchmark unrestricted-parity results.
10. Freeze-all result.
11. Skills-only result.
12. Devotions-only result.
13. One-item-budget result.
14. Mixed-policy ALNS result.
15. Fuzz/property-test result.
16. Owner-build policy smoke result.
17. Every bug found during the wave.
18. Evaluator/search semantic version or fingerprint changes and
    justification.
19. Outstanding owner evidence.
20. Anything deliberately deferred to Wave 3.

Update OPTIMIZER_PROGRESS.md for all semantic changes, the KB/state
documents, and architecture docs if stale. Clean all Wave 2 worktrees and
merged branches. Leave m23/integration clean. STOP. Do not dispatch
Wave 3 automatically. Report to the owner and wait.
