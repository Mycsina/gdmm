# E pet-bonus route preflight

Status: read-only source and evidence review. No production edits or test runs.

Root disposition (2026-10-03): the bounded typed payload and shared pet OA
percentage-lane correction are approved for implementation after the B1 model
writer integrates. This refines the earlier preflight: +12 OA modifier means
percentage points, not +12 flat OA. No numerical acceptance is claimed here;
pet progression/count unknowns and fresh evaluator identity remain required.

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

## Minimum typed model and evaluator seam

The evaluator has no `Store` reference; it receives parsed `ClassTree`s and
`ItemDb` (`crates/gd-evaluator/src/build.rs:192-210`). `Skill.links` retains
the MofD `petBonusName` path, but does not carry its rank arrays. Root resolved
that a narrow typed model payload is permitted; this does not add an activation
context, canonical Build/schema field, or pet-only optimizer contract.

Minimal typed representation proposal:

```rust
pub struct PetBonus {
    pub path: String,                    // linked petBonusName record
    pub level_stats: Vec<Vec<SparseStat>>, // [rank - 1], sorted sparse stats
}
// Skill: pub pet_bonuses: Vec<PetBonus>
```

`parse_skill` should resolve only the `petBonusName` link(s) on the existing
skill/buff chain (`skills.rs:897-929,1001-1019`) and build the same rank-bucket
representation as `level_stats` from the linked record's nonzero numeric
arrays (`skills.rs:875-893,1052-1087`). One-element arrays remain
level-independent constants expanded across buckets; the payload should have
at least `source.ultimate` buckets and enough buckets for the longest linked
array. Multi-element arrays use `[rank-1]`, clamped only by the same selected
source-rank bound used by `skill_at`. Retain the linked path for provenance.
For the accepted Master of Death route, the single installed
`petBonusName` target is a direct pet-bonus template record, not the
`SkillSecondary_PetModifier` indirection used by item pet bonuses
(`items.rs:934-980`); do not conflate those two resolution rules. Missing,
unresolved, or unsupported target shapes must remain visible from the retained
link and become unsupported confidence, never an empty successful bonus.

At evaluation, `pet_dps_inner_prepared` is the shared fold used by static
`pet_dps` and rotation `pet_dps_with_cadence` (`build.rs:5953-6000`). Before
building each modeled pet pool, collect invested class skills with a typed
pet-bonus payload using the existing effective source rank
`min(points + skill_bonus, source.ultimate)`, and use the same one-based
rank-to-level slice/clamp convention as `skill_at`. Apply the selected sparse
stats to each eligible modeled pet's `pet_base`, record source skill path,
linked record path, selected rank, and applied sparse values, then continue
through the unchanged shared pet damage calculation. The payload is separate
from player `level_stats`, so these linked stats do not enter the player pool.
The pet class-buff effects that already live on the source skill remain subject
to the ordinary player fold.

Applicability must reuse existing semantics: accept only
`Evaluator::is_permanent_sheet_skill` sources (`build.rs:1430-1435`), skip
`is_timed_record` sources (`build.rs:2230-2235`), skip allocated but inactive
exclusives using `active_exclusive_path` (`build.rs:1437-1459`), and require
invested points. The current assumption is that eligible permanent class
toggles are on; label that assumption. For wrapper links whose terminal buff is
timed, match the existing linked-buff/timed behavior (`build.rs:1595-1625`)
rather than folding it as permanently active. Any linked source family outside
these proved conditions stays omitted and named unsupported. Do not infer
timed uptime, auto-activation, pet-player scaling, or devotion applicability.

The evaluator trace should retain source identity in `PetDps` alongside its
current aggregate `pet_bonus_sources` count (`build.rs:7003-7031`). A compact
class-route `PetBonusApplication` ledger can carry `skill_path`, `bonus_path`,
`rank`, and `stats`. Keep incrementing `pet_bonus_sources` for existing gear,
tree, and relic routes; it is not derivable from the new class-route ledger.
This is diagnostic output, not Build state or a persisted schema.

## Proof needed for this bounded route

Independent expected values are the installed `masterofdeath1_petbonus` row at
rank 12, index 11: exactly `+85 offensiveTotalDamageModifier` and `+12
characterOffensiveAbilityModifier` (raw census paths cited above). These are
modifier points; the OA value is a percentage, not 12 flat OA. Hold the summon
path, attack stats, pet rank/level, gear, target and all other pet sources
constant. A one-pet evaluator fixture should assert exactly one class-route
ledger application for the source skill/link at rank 12. For damage, with a
synthetic 100 fire flat attack, zero typed fire percent, zero target resistance,
and baseline global damage modifier `G`, assert pre-crit damage changes from
`100 * (1 + G/100)` to `100 * (1 + (G+85)/100)`; this isolates the linked
modifier points without claiming an unconditional 1.85 DPS multiplier. For OA,
use a controlled bio-derived base OA `B=1000` and no other OA percentage pool:
the independent expected effective OA is `1000 * (1 + 12/100) = 1120`, and
the crit expectation is `damage::crit_mult(1120, target.da,
existing_pet_crit_bonus)`. A second shared-lane regression with the existing
gear/tree pool set to `P=5` must produce `1000 * (1 + (5+12)/100) = 1170`;
the gear-only control must produce `1050`. This verifies the class source adds
to the same percentage points before one multiplication.
This follows the player sheet's established percent lane
`(base OA + 0.5*cunning) * (1 + oa_mod/100) + 53`
(`gd-model/src/charsheet.rs:423`), while the pet bio supplies its independent
base `A*level+B` (`gd-model/src/skills.rs:224-231`). Current pet gear and tree
bonuses already share the `pet_base` stat pool, including this field, so the
correct lane applies once to the combined additive percentage points regardless
of whether they came from gear, tree, or the new class route. Current pet code
instead adds the percentage value to base OA as flat (`build.rs:6128-6138,
6160-6173`); E should correct that shared lane and test an existing gear-pool
case as well as the class route. No pet-specific cap or alternative order is
established here; do not add one. Hold pet level, count, and every other input
fixed. Check these pool contributions, not aggregate DPS. A separate pool-isolation
assertion must show the linked pet arrays do not change the player pool; if the
actual Master of Death source skill has ordinary player stats, keep and account
for those genuine player effects separately.

Retain the existing player/pet-isolation proof, adding a check that pet-only
source values never enter the player damage pool; account separately for the
real player-side effects of toggled Master of Death itself. A source ledger
must identify source record, rank, and applied stats per pet row; the current
aggregate `pet_bonus_sources` count cannot establish one-time application.
Confidence should name the modeled pet-bonus route while leaving affected
headlines unsupported for unresolved D count/level/progression mechanics.

Minimum implementation files after B1 releases the shared `skills.rs` hot
file: `crates/gd-model/src/skills.rs` (`PetBonus`, `Skill`, `parse_skill`,
parser test); `crates/gd-evaluator/src/build.rs` (`pet_dps_inner_prepared`,
`PetDps` class-route ledger, shared pet OA percent-lane correction, and focused
pool/isolation tests); and
`crates/gd-evaluator/src/confidence.rs` (a named component for the supported
class pet-bonus route and its assume-on toggle boundary). The semantic impact is
`MODEL` plus `EVALUATION`: source fields are parsed into typed rank buckets and
the new bonus changes pet-pool numbers; the OA correction also changes existing
pet gear/tree bonus results from additive flat treatment to the percentage lane
already used by the player sheet. No edits are proposed to `Build`, `BuildSpec`,
`EvaluationContext`, `Store`, cache format, rotation
schedule, item/gear pet-bonus folding, devotion folds, or pet-count logic.

Adding a `Skill` field currently affects 99 direct `Skill { ... }` literal
matches across 22 Rust files, largely synthetic test constructors. The bounded
initializer census is `rg --count '(^|[^[:alnum:]_])Skill \\{' crates --glob
'*.rs'`; current matching files/counts are `gd-cli/src/fuzz.rs` (2),
`gd-evaluator/src/build.rs` (32), `confidence.rs` (1), `delta.rs` (2),
`ledger.rs` (4), `proccredit.rs` (2), `procstream.rs` (4),
`gd-model/src/build_policy.rs` (3), `validation.rs` (2), `skills.rs` (7),
`skeleton.rs` (2), `rollengine.rs` (1), `gd-rotation/src/lib.rs` (5),
`gd-search/src/ablation.rs` (2), `allocator.rs` (3), `archive.rs` (2),
`bench.rs` (3), `constraint_kernel.rs` (2), `delta.rs` (1), `search.rs` (9),
`gd-session/src/lib.rs` (8), and `gd-survival/src/lib.rs` (2). Production parser
construction is at
`skills.rs:1090-1128`; defaults/fallback literals are at `skills.rs:1625` and
the `skill_of` test helper at `skills.rs:2572-...`. Before edits, inspect these
direct literals and add the empty payload in a contained pass. `Skill` and
`ClassTree` derive only `Debug, Clone` (`skills.rs:31,651`), and are not the
on-disk model cache payload. `gd-app::load_model_with_cache` loads/caches raw
`Store`, then freshly rebuilds typed trees with `class_trees` on each load
(`crates/gd-app/src/lib.rs:44-58`). The Store cache persists `Store`, not
`ClassTree`/`Skill` (`crates/gd-model/src/store_cache.rs:1-21,157-203`), so a
typed field requires no Store-cache schema bump. It does change evaluated
numbers for identical builds and must receive a fresh evaluator semantic
identity before trusted results; current identity is v12
(`crates/gd-evaluator/src/hashes.rs:151-159`). Root owns the exact identity.

`PetDps` is not serialized in the Build/checkpoint schema in the inspected
consumer path; it feeds `dps_total`, rotation pet summation, CLI totals and
debug output (`build.rs:6278-6293,7227`; `crates/gd-rotation/src/lib.rs:2202-2213`;
`crates/gd-cli/src/archetypes.rs:198`). The new source ledger is runtime
diagnostic data. If a later UI/CLI output starts persisting it, handle that as
a separate persistence review rather than pre-emptively changing Build or
checkpoint formats.

## Implementation follow-up (2026-10-04)

The accepted bounded route is implemented in the E worktree. `Skill` now holds
typed rank buckets only for direct links resolving to `petbonus.tpl`; missing
or unsupported links retain their path without becoming an empty successful
payload. The evaluator folds eligible active permanent class-source values
into each Pet-class row, records source path, linked path, rank, and applied
stats, and keeps the pet pool separate from player stats. OA uses the shared
percentage-points lane: for the synthetic `B=1000`, gear `P=5`, and class `C=12`
case, the independent expectations are 1050 (gear only), 1120 (class only),
and 1170 (combined). The installed rank-12 raw census supports the +85 global
pet damage and +12 pet OA source values; it does not calibrate total in-game
pet DPS.

Confidence now registers a new Unsupported component for unproved pet bio
level and expected active count on supported Pet rows. The engine evidence in
[`D-rule-ledger.md`](D-rule-ledger.md) proves only a narrow
`Skill_SpawnPet` activation clamp, not the bio-level input or expected active
count. Thus product admission blocks builds with allocated supported Pet rows
pending that evidence; diagnostic evaluation still reports the corrected
numbers and the named unknown. Unresolved class `petBonusName` links are
Headline/Unsupported only when an allocated typed pet spawn or an allocated
unmodeled summon establishes a pet stream. An invested but unused pet aura on
a pure-player build adds no pet-bonus confidence component. This guard uses
allocation/source witnesses rather than requiring nonzero DPS or returned pet
rows, so zero or omitted output cannot hide an affected allocated pet.

Focused checks observed during implementation:

- `cargo test -p gd-model pet_bonus_name_parses_only_direct_petbonus_template_rank_stats -- --nocapture`: 1 passed.
- `cargo test -p gd-evaluator class_pet_bonus_rank_and_oa_percent_share_the_pet_pool_only`: 1 passed.
- `cargo test -p gd-evaluator pet_bonus_stats_never_leak_into_player_and_vice_versa`: 1 passed.
- Final confidence revision: `cargo test -p gd-evaluator confidence_traversal_flags_combo_and_unmodeled_summon -- --nocapture`: 1 passed, including pure-player unused-link and allocated-pet/omitted-row cases.
- Targeted `cargo check` and test-binary compilation across model/evaluator/CLI/rotation/search/session/survival passed before the final confidence-only applicability guard. `cargo clippy -p gd-model -p gd-evaluator --all-targets` completed with warnings; `-D warnings` remains blocked by existing `gd-model/src/build_spec.rs` type-complexity lint. `rustfmt` on the final confidence source and `git diff --check` pass.

The semantic changes affect model parsing, pet evaluation values, and
confidence/product admission. Root owns the v14 evaluator identity update;
this implementation does not change Build/cache schemas or hashes. No game
capture validates pet bio level/count or aggregate damage, and these results
must not be described as combat calibration.
