# E pet-bonus route preflight

Status: read-only source and evidence review. No production edits or test runs.

## Confirmed M48 route

The installed-record census shows `records/skills/playerclass08/masterofdeath1.dbr`
is `Skill_BuffSelfToggled` and its `petBonusName` points to
`records/skills/playerclass08/masterofdeath1_petbonus.dbr`
([`pet-and-gt-map-map.json:11006-11018, 12174-12176`](../m48-product-audit/cli/raw/pet-and-gt-map-map.json)).
The linked record has rank-indexed pet stats. Rank 12 (array index 11) is
`+85 offensiveTotalDamageModifier` and `+12
characterOffensiveAbilityModifier` ([same census: 12995-13018,
14111-14134](../m48-product-audit/cli/raw/pet-and-gt-map-map.json)). The
M48 report's controlled pair removes the whole rank-12 allocation, 12 points;
all four modeled pet rows and their source counts remain unchanged
([`REPORT.md:163-173`](../m48-product-audit/REPORT.md),
[`pet-masterdeath-metrics.tsv:2-7`](../m48-product-audit/cli/pet-masterdeath-metrics.tsv)).
This confirms the missing route in that observed evaluator path. It does not
calibrate total in-game pet DPS.

## Current activation and target boundaries

The `Skill` parser preserves `.dbr` links, including `petBonusName`, but parses
only the selected skill implementation's numeric arrays into its per-rank
`level_stats` ([`skills.rs:896-929, 1001-1019, 1052-1087`](../../crates/gd-model/src/skills.rs)).
It does not resolve `petBonusName` into typed skill payload data. The separate
item parser resolves the link to stats for gear `Item.pet_bonus`
([`items.rs:914-960`](../../crates/gd-model/src/items.rs)).

The current assumption folds allocated permanent sheet toggles/passives into
the player pools. Exclusive toggles use `active_exclusive_path`, which picks
the allocated exclusive with the most hard points; other invested exclusives
are omitted ([`build.rs:1437-1459, 1693-1718`](../../crates/gd-evaluator/src/build.rs)).
M48's output contains an explicit `toggle on ... masterofdeath1.dbr` action in
its rotation logs, but no separate user activation input is part of this build
model. Reuse that existing toggle/exclusive assumption and label it; do not
infer a new activation choice or context field.

Pet evaluation builds a distinct `pet_base` for each allocated `Pet` summon
from innate stats, that pet's modifier nodes, and gear/affix/addon/relic pet
bonuses ([`build.rs:6003-6069, 6070-6125`](../../crates/gd-evaluator/src/build.rs)).
The MofD skill's shared `petBonusName` source is not included in this path.
The pool remains separated from player stats, as covered by the current
one-pet isolation test ([`build.rs:11984-12085`](../../crates/gd-evaluator/src/build.rs)).
`PetDps.pet_bonus_sources` reports only a count and does not retain source
identity ([`build.rs:7023-7031`](../../crates/gd-evaluator/src/build.rs));
the confidence code names pet summon, pet attack speed/crit/uptime, and pet
modifier terms, but has no component for active class `petBonusName` sources
([`confidence.rs:977-1090`](../../crates/gd-evaluator/src/confidence.rs)).
Devotion stars and proc payloads are folded through their own player/skill
paths, not the pet pool ([`build.rs:1491-1500, 1531-1545`](../../crates/gd-evaluator/src/build.rs));
avoid routing those records through the new class-buff source fold and counting
them twice.

## Minimum implementation seam and conflict

The evaluator has no `Store` reference; it receives parsed `ClassTree`s and
`ItemDb` ([`build.rs:192-210`](../../crates/gd-evaluator/src/build.rs)).
`Skill.links` carries the MofD pet-bonus path but cannot supply rank values to
the evaluator. Therefore the route cannot be completed with the current typed
fields alone. The minimum honest seam is to preserve the linked pet-bonus
rank arrays in parsed model data at `parse_skill`, then have
`pet_dps_inner_prepared` fold eligible allocated source skills into every
modeled pet's shared pool. This appears to require a typed model payload
(naturally on `Skill`) in addition to the evaluator fold. It does not require
an activation field or new `EvaluationContext`; eligibility should use the
existing permanent-toggle and exclusive selection logic.

This conflicts with a literal reading of “no new context or field.” If that
prohibits adding any parsed model field, stop for owner resolution before
implementation: the existing evaluator boundary has neither the raw `Store`
nor a typed rank-indexed payload. No alternate scratch field or misuse of
`PetSpawn.modifier_nodes` is semantically safe.

## Proof needed for this bounded route

The minimal independent source oracle is the installed `masterofdeath1_petbonus`
record at rank 12: select index 11 of its two arrays and assert the resulting
typed values are exactly `+85` total-damage modifier and `+12` OA modifier.
Keep the build's summon path and effective summon level fixed. A controlled
single-`PetDps` fixture then proves local application: exactly one source entry
for the MofD record, +12 pet OA, and direct per-hit damage equal to the same
baseline pool with +85 points of total-damage modifier. Do not infer a summon
count or additional pet level progression from the one-row fixture.

Retain the existing player/pet-isolation proof, adding a check that pet-only
source values never enter the player damage pool; account separately for the
real player-side effects of toggled Master of Death itself. A source ledger
must identify source record, rank, and applied stats per pet row; the current
aggregate `pet_bonus_sources` count cannot establish one-time application.
Confidence should name the modeled pet-bonus route while leaving affected
headlines unsupported for unresolved D count/level/progression mechanics.

Minimum likely write files/functions after owner resolves the model-payload
point: `crates/gd-model/src/skills.rs::Skill` and `parse_skill` for ranked link
data; `crates/gd-evaluator/src/build.rs::pet_dps_inner_prepared` and `PetDps`
for shared folding and source attribution; `crates/gd-evaluator/src/confidence.rs::build_confidence_components_prepared`
for an explicit confidence component; focused tests beside parser tests in
`skills.rs` and pet-pool tests in `build.rs`. This preflight does not release
those edits.
