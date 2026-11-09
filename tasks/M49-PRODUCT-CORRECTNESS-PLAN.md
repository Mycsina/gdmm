# M49 — repair product correctness and prove the player workflow

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: ACTIVE (2026-10-04). Implementation is authorized. A/C1, B1, C2, and E
are integrated. F has partial release-runtime acceptance. B2, D, G, H, and I
remain open; do not claim full workflow completion or calibrated pet damage.

Current checkpoint: the copied CCarlos owned-improve CLI run used evaluator
identity v14 and found no alternatives (107 candidate evaluations, 325 full
requests). F passed 59 GUI tests before the M50 GUI cuts; the post-cut suite
passed 49/49. Release packaging and real baseline inspection passed, but
alternative inspection, smaller viewports, and missing/corrupt-save recovery
remain open.
The owner prefers game-behavior investigation and measurement before a decision
on linked-modifier conversion numbers or their confidence claim. M50 has
integrated 83 test removals; the final post-trim workspace gate is running with
results pending. See current evidence in
[the GD wiki](../../knowledge/09-gdmm-architecture.md#import-ownership-and-source-faithful-conversion-limits), [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08), and
[the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## Purpose and release claim

Make improving an imported character dependable under explicit encounter,
ownership, roll, lock, and change-budget constraints. Preserve the existing
damage–selected-encounter-survival tradeoff and shared evaluator/search boundary.
The player must see understandable alternatives and their actual costs.

Fix input fidelity and missing streams before interpreting search quality.
Improve the existing native GUI; do not replace its technology. A polished
screen cannot compensate for incorrect character levels or omitted pet bonuses.

Evidence baseline: source `24b1e18`, M48 runtime source `cf66fb9`, evaluator
`gd-evaluator-semantics-2026-09-20-v12`, installed Steam build 24825149.
[M48 report](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) is immutable prior evidence.
New observations go under [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08) and explicitly supersede claims.

Completion means the supported workflows below pass independently justified
checks and current end-to-end use. It does not mean every mechanic, every
mastery pair, or a global optimum is supported. Remaining unknowns must be
named in confidence, player messages, STATE, and the coverage matrix.

## Decisions already made

1. Keep one canonical Build, evaluator, legality/policy boundary, and archive.
2. Preserve exact physical provenance in owned mode; hypothetical nominal
   evaluation remains a separate, explicitly selected mode.
3. Keep two player optimization axes: damage and selected-encounter survival.
   Individual scenarios, burst, recovery, and pets are inspectable evidence.
4. Use existing eframe/egui, session actions, typed locks, and record assets.
5. Keep only algorithm, game-data, and integrity tests with defensible oracles.
   Actual GUI inspection and CLI runs are required; presentation assertions and
   historical output pins are not substitutes.

## Coordinator and worker contract

The root is the integration owner and product-result interpreter. Dispatch
GPT-6 Luna with reasoning effort High. Every worker prompt includes:

> You are a subagent. Don't run memo. Read AGENTS.md, STATE.md, this plan's
> assigned package, its named invariants, and the minimum source/evidence set.
> Report observations, proof, and unknowns; do not declare general product
> readiness. Do not edit another package's files or change game saves.

Before edits, the worker records current behavior, relevant types/modules,
invariant IDs, evidence inputs, exact gap, planned files, impact classes,
independent proof, non-goals, and stop conditions. Search every caller before
changing a shared helper. A materially wider write set or impact class requires
root review before continuing.

One implementation responsibility per worktree, one writer per shared hot
file. Do not create a worktree until its package is released. Preserve the
owner's four untracked files and existing M39 worktrees. Remove a worker's
integrated worktree/branch only after ancestry, clean status, and ownership
checks under the existing cleanup authorization.

Compilation, long tests, and searches share one compute slot. The root may run
at most three workers concurrently; other workers can inspect source or prepare
small inputs while the compute owner runs. One worker owns GUI interaction.
Do not let CLI loaders compete with a genuine GUI load/search.

### Common stop conditions

- The observed source contradicts the package premise: report it, do not force
  the proposed fix.
- A game rule is unknown: investigate a primary source or named independent
  observation; do not guess, fit constants, or use community DPS as truth.
- A change needs new policy, schema, objective, or broader mechanics: stop for
  root disposition. Root asks the owner if a product decision is necessary.
- Only owner evidence can distinguish models: return WAITING_FOR_EVIDENCE and
  specify the smallest observation needed. Continue unrelated authorized work.
- Never remove allocations, unknown rows, effects, or locks to make admission
  pass. Diagnostic variants stay separate from faithful input cases.
- Never disable confidence, legality, provenance, budget, or freshness checks.
- No live-save writes, GD Stash crafting/character edits, or guessed remapping
  of anomalous equipment. Read copied inputs only.

### Common handoff and identity disposition

Return SHA, actual files/classes/invariants touched, before/after observations,
commands and actual gate counts, independent expected result, fingerprints,
limitations, and the next blocked evidence. State which plausible wrong
implementation each new core check rejects. Root owns merge/product decisions.
Separate observed facts from recommendations; finish with MERGE,
DO_NOT_MERGE, or WAITING_FOR_EVIDENCE. A planning or investigation handoff has
no implementation SHA unless it actually committed an authorized artifact.

Answer separately: did identical resolved Build/context numbers change; did
legality/policy, ranking, reachable candidates, serialized schema, or benchmark
identity change? Root assigns a fresh semantic identity when required before
accepted evaluation artifacts are produced. Do not reserve one version across
several independently integrated numerical changes or blindly repin fixtures.
Changed Build identity alone is not automatically a changed evaluator formula.

## Package map and dependencies

| Package | Deliverable | Release condition |
|---|---|---|
| 0 | Reconciled contracts and oracle ledger | First; read-only except control-plane clarification |
| A | Faithful character level and import census | 0; does not depend on all anomaly investigations closing |
| A2 | Disposition single/no-mastery imports and rejected-save anomalies | 0 + A census; separate model/legality review before changes |
| B1 | Shared selected-action admission and GUI choices | 0; serialize parser/skills/GUI writes with A |
| B2 | Correct charged-replacer practical stream | A + B1; source/cadence oracle established |
| C1 | Typed inventory classification and diagnostics | 0 census; serialize shared parser/model files |
| C2 | Proven exact-owned candidate route | A + C1 + candidate-provenance proof/contract disposition |
| D | Pet level, variants, and count semantics | A + authoritative per-mechanic oracle; after B model writes |
| E | Pet bonus source/scope/activation and confidence | A for independent pool proof; D's applicable rules before trusted numeric acceptance; serialize with D |
| F | Coherent GUI and recoverable errors | Independent visual work; B/C/D/E integrated before workflow claim |
| G | Faithful attributed public-build intake | Source research early; A/B/schema stable for conversion; D/E before supported pet evaluation |
| H | Search diagnosis against known feasible improvements | Correct baselines/streams + C2 where owned; no premature tuning |
| I | Integrated current behavior and live player acceptance | Applicable packages integrated and full checkpoint gate green |

Suggested schedule: first 0; then A with C1 census and G source research;
then B1/B2 while C1/C2 implement in disjoint released files; then D/E with G
adapter work; then F and H; finally I. These are dependency gates, not promises
of dates. Root adjusts concurrency to actual write sets. In particular,
`gd-app/parser.rs`, `gd-model/skills.rs`, `gd-evaluator/build.rs`,
`gd-app/product.rs`, and `gd-gui/main.rs` are serialized hot files.

## 0 — reconcile contracts and establish the oracle ledger

**Question:** what is proved now, and which exact change is authorized by each
current contract? Impact: EVIDENCE; control-plane text only.

Read STATE, SYSTEM, TESTING, relevant INVARIANTS, M48 report and manifests;
`CandidateBuild`/candidate evaluation/replay; importer, physical-pool resolver,
and skill role/template classifiers. Invariants: INV-EPI-01/02/03/04,
INV-SEM-05, INV-INT-05, INV-SRCH-01.

Resolve stale imported-improve wording before changing admission.
INV-INT-05 defers imported improvement until candidate-local rolls survive.
Current code has exact-owned primitives, but M48 never passed intake. Root must
record whether the proven exact-owned exception satisfies that condition;
generic imported/hypothetical improvement must not silently inherit support.
Do not rewrite the invariant merely because an operation exists.

Create a small ledger: claim, current evidence, independent oracle, unknown,
blocked package. Include level/config propagation; selected-action roles;
charged action/rate; inventory categories; pet level/attack-rank roles, limits,
variants, bonus target/activation; source-version mapping; confidence relevance.
Classify facts versus investigation leads explicitly.

Include a supported-change matrix for source mode × roll mode × layer/domain.
Every exposed cell states supported, deferred, or rejected, with its boundary,
reason, and result provenance. Separate complete owned-row selection, owned-stock
attachment changes, hypothetical craftable attachments, affix/Ascended rerolls,
and non-equipment mutations; support in one cell does not imply another.
Existing user-selected locks and legal hypothetical
pool searches must remain composable. If exact candidate provenance cannot
represent an unlocked operation, explain that capability gap; do not silently
freeze it or assume a source-mode switch. List every M48 unsupported headline
component by record/mechanic/family so recurring blockers (including Thermite,
Raven/player-scaled summons and missing trigger streams) receive a named scope
or explicit deferred task rather than disappearing behind a blanket claim.

Acceptance: every package has an applicable oracle or a named blocked rule;
all contract contradictions have a root disposition. No blanket “pet supported”
or “owned supported” conclusion. This package does not require a whole-repo audit.

## A — preserve character level and audit import conservation

**Goal:** the same decoded character reaches canonical Build and evaluation
configuration with its actual level, equipment, allocations, and roll identity.

Read/write boundary: `gd-app/src/import.rs::character_spec`,
`parser.rs::parse_build_spec`/`parse_attributes`, CharConfig construction and
level-derived skill/attribute budgets, canonical serialization, GUI import
inspection and relevant callers. Expected classes: MODEL, LEGALITY, EVALUATION,
INTERACTION; PERSISTENCE where canonical serialization changes. DATA requires
a separately proved decoder defect; do not expand the level repair into decoding.
Invariants: INV-SEM-01/02/03/05, INV-EVAL-01, INV-INT-02/03/04.

1. Trace save level → spec → Build → CharConfig → requirements/budgets → output.
   Current parser hardcodes both Build and CharConfig at 100; attribute
   validation also uses the level-100 budget. Fix the shared seam, not a GUI label.
2. Root disposition: new imports emit integer top-level canonical `level` in
   the current supported range 1–100, matching source-level provenance. Reject
   malformed/out-of-range values without clamping. Source-neutral legacy specs
   lacking level keep the documented level-100 assumption, visible in output.
   Save-derived legacy specs with only source.level require reimport or an
   explicit canonical level; no silent metadata fallback or migration layer.
   An explicit level on a manually edited hypothetical build is authoritative;
   retain original source level and label the changed build, rather than claiming
   it faithfully reproduces the save or forbidding manual tinkering.
3. Verify one authoritative level across CLI, session, GUI, serialization,
   cache identity, legality, search point budgets, and evaluator context.
   CharConfig is returned separately from Build: enumerate every parser caller
   and prove propagation into loaded runtime/session/search, not just equality
   inside the parser.
4. Produce an import conservation table for the seven M48 decoded saves:
   each slot/layer, skill/mastery/attribute allocation, level, physical UID/seed,
   warnings, and any unknown/loss. Resolve every omission or keep it explicit.
   Investigate `Equipped/Head = records/storyelements/signs/signh.dbr` separately
   against copied bytes, record class, slot mapping, and an independent decoder
   or visible game observation. Do not substitute a plausible helmet.

Proof: establish decoded sub-100 level with an independent decoder or visible
game field, not gdmm's own metadata. Separately test canonical mapping and caller
propagation, explicit/missing/malformed/out-of-range levels and edited-source
labels. Use directly constructed Builds for independently calculated budgets
and item-level boundaries; conserve fields and canonical round-trip; verify
same canonical level-100 input parity. Existing helpers assume all permanent
quest rewards: expose that assumption and do not claim actual save-owned point
budgets without quest evidence. Re-run Eric 33, CCarlos 42, Messi 24
without changing allocations/gear. M48 DPS values are reproduction data, not
expected correct numbers. If a save is genuinely invalid/ambiguous, record it
as such without blocking unrelated level repairs.

Non-goals: guessing level from spent points, rewriting save bytes, changing
game formulas to compensate, repairing arbitrary affix legality, or declaring
all nine imports faithful because seven decode.
Stop: unknown decoded level/gear origin, ambiguous point/quest reward rule, or
unreviewed schema/default compatibility. Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#import-ownership-and-source-faithful-conversion-limits).

## A2 — import shapes and rejected-save discrepancies

**Goal:** distinguish supported early-character states, malformed data, decoder
loss, and actual illegality. A successful parser is not proof of faithful import;
a rejected save is not proof of editing. Start EVIDENCE; declare DATA/MODEL/
LEGALITY/PERSISTENCE/INTERACTION impacts before a specific repair is released.
Invariants: INV-SEM-01/03/05, INV-EVAL-04/05, INV-SRCH-01, INV-EPI-03.

Read save class decoding, importer class/skill/equipment mapping, canonical
class representation and validator, installed record templates, and M48 raw
import/build failures. The two import failures specifically concern classInfo
`tagSkillClassName04` and an empty classInfo: inspect whether these are legitimate
single-mastery/no-mastery characters, rather than labeling them corrupt bytes.
Establish the meaning from copied save fields and an independent source/decoder.
Distinguish two stored class IDs with zero invested mastery bars, one stored ID,
and an absent/empty classInfo; an error alone proves none is valid. If valid,
stop with a bounded representation proposal before migration: current Build's
two-ID assumption affects editor, serialization, legality, budgets and search.
Do not invent a
second mastery, duplicate the first, or force a full-build search before the
player has selected an evaluation anchor. Early/blank editing and search readiness
are different states. A representation migration requires root review.
Use hashed read-only copies of authorized originals; M48 scratch was removed.
If originals are unavailable, retain historical evidence and specify the minimum
missing source. Do not recreate save bytes from exported JSON or count gdmm
export/reimport as an independent decoder comparison.

Independently investigate DamWin's `totem2_petmodifier` rank 12/cap 0, asd's two
suffix applicability failures, and Sabrina's two-handed/offhand failure. Compare
the original encoded allocations/active weapon set and complete item layers with
the decoded Build, installed record fields, and the applicable game rule. Trace
the story-record equipped anomaly from A without guessing its origin. Each case
ends in confirmed valid import/fix, actual illegality, unsupported rule, or named
unresolved evidence; none is silently excluded from the final matrix.

Proof: field conservation and independent decoder/source comparison; two stored
class IDs with zero, one, or two invested mastery bars, separately from single-ID
and empty-classInfo shapes. Test the latter as valid only after independent
evidence establishes that status. Use small validator boundary cases derived
from proved skill/affix/weapon rules. Confirm existing legal dual-masteries are
unchanged. Current save bytes are evidence, not by themselves a general legal
affix-pool or weapon-exception rule.

Non-goals: accepting every suffix, removing skill caps, ignoring offhand errors,
inventing a transformed weapon exception, or coercing classInfo to two IDs.
Stop when source history/game behavior is the only discriminator; request one
small specific observation. Block only the affected case/family, not A or other
supported workflows. Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## B1/B2 — selected actions and charged-replacer damage streams

**Goal:** CLI, import, GUI, and search agree on an eligible evaluation anchor;
supported invested attacks are selectable and their intended stream is real.

Read/write: `gd-model/skills.rs::button_class`/`is_active_skill`,
`audit.rs::skill_template_support`, `validation.rs::validate_main_skill`,
`gd-app/parser.rs`, GUI `allocated_main_skills`, evaluator main DPS/attack mix,
rotation `rotation_castables`/isolated/filler paths. Classes: INTERACTION,
MODEL, EVALUATION, CONFIDENCE as applicable; source-action validation is not a
new game-legality rule. Invariants: INV-SEM-01/05, INV-EVAL-01/02/04/05,
INV-INT-02, INV-SRCH-01.

**B1 admission:** name the shared boundary and its data inputs in preflight;
reuse existing role/template information. BuildValidator stays Store-independent:
do not move GUI raw-record damage-chain inspection into it. Use a proved typed
role or the loaded application's shared admission gate, routing all callers.
Retain unresolved/class-membership checks. Do not maintain independent type
allowlists in CLI and GUI. Reject passive/modifier records, movement-only
commands (`Skill_Move`, `Skill_Evade`), and pet attack commands as direct-damage
anchors with an actionable reason. A damaging charge/leap/blink attack must not
be excluded solely because its button class is Movement; prove its actual damage
role and evaluator support. Preserve legitimate default attacks, granted item skills,
and pet summon anchors according to their actual evaluation role. A pet build
must not need an unrelated player weapon attack merely to import. If the existing
main-skill representation cannot express that role, stop for a bounded model/UX
decision rather than pretending every anchor is a direct hit. Import completion,
static pet diagnostics, and improve-search readiness are separate capabilities;
do not silently introduce a pet-only search anchor contract in B1.

Invested Savagery/Righteous Fervor (`Skill_WeaponPool_ChargedScaling`) must not
be excluded by the GUI's `Skill_Attack*`/BasicAttack filter when their supported
role is established. Locked/uninvested/unknown skills retain honest availability
states. B1 does not claim B2's mechanics complete merely by making a row visible.

**B2 stream:** reproduce zero practical main rates after A, then trace selected
role → castables → schedule → rates/mix → direct/DoT/proc/pet ledger → headline
and confidence. Distinguish legitimate zero achieved actions under contention
from an omitted stream. Establish rank, charge progression, base APS, weapon
compatibility, cooldown/time occupancy, and supported WPS interactions from
authored/engine evidence. Savagery/Righteous Fervor are the initial scope;
Cadence/other partial families are investigated, not automatically generalized.

Proof: independent action-role cases (normal attack, default/replacer, item
grant, pet anchor, passive, modifier, command); current installed record census;
hand-derived schedule/cadence on a small controlled case whose underlying rule
has independent engine/source or controlled game evidence. Record census alone
does not prove charged progression. If competing models remain, return a
diagnosis and WAITING_FOR_EVIDENCE, with honest unsupported confidence.
For a controlled weapon case prove expected actions, rate and direct ledger
contribution; include deliberate zero-action contention. Reconcile selected
record, static rate, rotation count, direct/DoT streams and confidence separately.
Use the M48 passive replay and Eric/Messi as current reproduction targets.
Do not assert “rate > 0” for every combat profile or compare to historical DPS.

Non-goals: widening all Skill_Attack templates, inventing charged mechanics,
adding filler solely to improve a number, unsupported→approximate relabeling
to admit a baseline, or changing search preferences.
Stop: unknown charge/cadence/anchor semantics, evidence distinguishing models
requires a game observation, or broader mechanics emerge. Evidence:
[the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08), B1 and B2 results separated.

## C1/C2 — inventory classification and exact-owned search

**Goal:** a complete inventory can contain gear and non-gear without becoming
silently incomplete; each owned candidate retains exact physical identity.

Read/write: `gd-model/inventory.rs`, `build_spec.rs::CandidateBuild`,
`gd-search/item_pool.rs::resolve_physical_pool`, candidate evaluation/identity,
`gd-app` inventory construction/product, CLI inventory/error reporting, relevant
session/archive/replay callers. Classes: DATA, MODEL, POLICY, PERSISTENCE,
INTERACTION; SEARCH_COVERAGE only if admission/reachability changes explicitly.
Invariants: INV-SEM-03/05, INV-EVAL-01, INV-SRCH-01/07,
INV-INT-03/04/05, INV-EPI-03.

**C1 census and classification:** reclassify all 210 shared-source and 44
save-only M48 rows against the installed Store and ItemDb. The raw collector's
zero unresolved count is not a gear-resolution proof. Separate eligible gear,
known non-candidate inventory (components, augments, crafting, consumables,
quest/story entries), known gear incompatible with a requested slot/layer, and
missing/stale/unclassifiable records. Only proved non-candidates are intentional
gear exclusions; other failures retain relevant diagnostics/admission gates. Classes/linkage
must justify categories; path prefix heuristics alone are not an oracle.

Preserve every source row, duplicate, source ID, fingerprint, seed and counter.
Known non-gear may be excluded from gear candidates with explicit typed reasons;
component/augment rows remain preserved and classified. Existing unrestricted
attachment pools do not prove stock quantity/identity consumption: mark owned
stock changes deferred until that contract exists, or explicitly hypothetical.
Do not convert missing gear into benign ignored inventory. Equipped anomalies
must be investigated, not treated as harmless bag consumables. Reconcile counts
exactly; define schema/backward compatibility before serializing new categories.
Both CLI and GUI need item/source names and recovery guidance, with raw paths
in technical detail. True unresolved relevant rows remain named and fail closed.

**C2 provenance proof:** only release exact-owned improvement after package 0's
contract decision. Every equipped candidate slot has one matching physical row
with all layers/seeds; IDs are distinct and copies are not fabricated. Prove a
compatible row moved between slots with its old slot cleared and its ID used
exactly once, a newly filled slot with a distinct instance, unchanged slots, duplicate same-base
items with different rolls, source freshness, and archive/session replay identity.
`with_mutated_build` drops changed-slot provenance: reattach the correct physical
row before candidate evaluation/archive admission. Policy/legality still gate
the ordinary complete Build. Generic imported plus
hypothetical mode remains a distinct unsupported/deferred combination unless
separately designed; never silently switch rolls to nominal.

Proof: independent row-by-row census and count conservation; small exact
physical-copy assignment enumeration; all-layer/seed equality before/after
moves; source-fingerprint and replay round-trip; real copied player+transfer
workflow through inventory-build → owned improve → selected result/replay.
Include a genuine missing record and changed source as negative cases.

The exact-row proof does not automatically authorize attachment changes on that
row. Components/augments/recraft operations need the mode-specific consumption,
seed and result-provenance contract from package 0. Preserve already proved
unchanged layers; keep unsupported mutation paths explicit. Do not make the
GUI's unlocked controls promise operations the backend cannot represent.

Non-goals: dropping all 143 rows, deleting duplicate physical copies, mutating
owned affixes/Ascended/rolls to create candidates, or treating collector success
as search support. Ascended reroll/recraft ownership is a separate policy
decision: preserve current exact rows until the authorized mutation semantics
are explicit. Stop on unknown relevance/class or candidate-local identity gap.
Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#import-ownership-and-source-faithful-conversion-limits) with census, C1 and C2 separately.

## D — pet progression, spawn variants, counts, and uptime

**Goal:** model each supported pet contribution using the correct level/rank,
spawn variant, active count, and execution assumptions; unknown rules stay named.

Read/write: `gd-model/skills.rs::pet_spawn_chain`/PetSpawn, linked monster/bio
records and modifier nodes, evaluator `pet_dps_inner_prepared`/PetDps/
`dps_total`, rotation summon cadence, pet confidence and output projections.
Classes: DATA, MODEL, EVALUATION, CONFIDENCE; PERSISTENCE if types are serialized.
Invariants: INV-SEM-01/04/05, INV-EVAL-01/02/04/05, INV-INT-03.

First establish an oracle for each separate rule. Distinguish player level,
effective summon rank, spawned monster level, linked attack/innate skill rank,
and per-rank spawn-object selection. Current OA input uses summon rank in a
`charLevel` bio equation; authored spawn-level expressions and an independent
engine/decoder/game observation must establish the correct environment.
Do not replace every stat-array index with character level.

Trace base limits, modifiers, extra-pet gear, multiple spawn objects and their
selection/distribution, TTL, resummon cadence, and active-count rules. Skeleton
variants and Reap Spirit rank-dependent limits require explicit treatment.
Maximum summon limit, number produced per cast, and expected alive count are
different quantities. Permanent/temporary pets and player-scaled summons have
different semantics. Do not implement a blanket `DPS × petLimit` patch.

Once proved, retain per-copy/variant diagnostics and explicit aggregate counts,
with a ledger that reconciles the headline. Audit flat OA versus percent OA
fields and their stacking separately. Pet damage must not heal the player.
Unmodeled variants/counts/level/scaling must receive relevant confidence before
trusted recommendations, not disappear behind a generic approximate label.

Proof: independent source/engine rule worksheet; hand arithmetic for level/OA
and modifier ordering; rank-v-character-level paired inputs; single-copy and
multi-copy controlled cases; rank-boundary/extra-pet/TTL cadence cases; target
DA 0 versus 3000; ledger aggregation and pet/player isolation. A community
calculator total is only a comparator, not a tuning target or live capture.

Stop per unresolved rule; independently proved OA or one-pet semantics may
proceed while other families remain unsupported. Do not make all pets wait for
one unknown, or mark unknown armies supported. Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## E — pet bonus sources, target scope, activation, and confidence

**Goal:** apply each supported pet bonus once to its correct recipients while
preserving player/pet separation and honest active/buff assumptions.

Read/write: model linked `petBonusName`/rank arrays, allocated class abilities,
pet modifier nodes, item/layer/relic pet bonuses, devotion star/proc links,
evaluator pet-pool construction and ledger, activation/timed-buff rules,
confidence. Classes: DATA, MODEL, EVALUATION, CONFIDENCE; other classes require
review. Invariants: INV-SEM-01/04/05, INV-EVAL-01/02/04/05, INV-INT-03.

The confirmed M48 control removed the entire rank-12 Master of Death allocation,
not one rank. It is a toggled class buff with a linked pet-bonus record; source
linkage does not prove engine activation. It is not fixed by handling only summon
skills. Census eligible
allocated passives, auras, buffs, summon links, modifiers, gear and devotions.
For each record state rank, target scope, activation/exclusivity, stacking,
source identity, and whether it is already folded elsewhere.

Start with the controlled Master of Death route; follow proven typed links to
the shared pet fold. Active versus inactive and timed/exclusive effects need
existing execution semantics or a named unsupported gap. Reuse the documented
toggle assumption and label it; introducing a new active/inactive context input
requires a separately released contract. Do not treat every
allocated buff as always active, fold all player bonuses into pets, or duplicate
pet modifier/gear sources. Devotion stats/procs and player-scaled summon effects
need their own source proof; 55 external skill rows are not 55 spent stars.

Proof: independently derived source rank values (+85 total damage modifier,
+12 OA modifier at the captured rank), pool isolation and one-time application;
baseline/entire-allocation-removal and represented rank/activation cases;
unchanged player pool except genuine player effects; source contribution ledger.
Hold current per-summon count/level inputs constant to prove the local pool delta
once, labeling it implementation arithmetic rather than calibrated DPS; recheck
with D's applicable corrected outputs before trusted numerical acceptance.
Practical total DPS may change via the player schedule, so test
the pet contribution itself before attributing totals. Extend coverage by proved
source family, not by guessing a global multiplier.

Independent rank/scope/pool-delta proof may close a bonus route before every D
rule closes. Keep affected headline confidence unsupported until the applicable
progression/count rules are proved; do not block a proved local correction on an
unrelated pet family, or use a correct pool delta to claim correct aggregate DPS.

Stop on unknown target/activation/stacking; confidence must name omitted material
effects. Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## F — coherent native GUI and player-facing recovery

**Goal:** the paper-doll build editor and result inspector remain usable and
understandable at supported window sizes. Classes: INTERACTION; confidence or
numeric changes are outside this package. Invariants: INV-INT-01/02/03/04,
INV-SEM-05. Read/write primarily existing `gd-gui/main.rs` draw/editor/picker/
plot/error helpers and presentation adapters; reuse game assets and styles.

Separate layout from search scope controls so lower equipment and Apply/Discard
controls do not overlap. All 14 slots must be reachable at 1280×852, 1225×768,
960×768 and 960×640 using intentional scrolling/layout, without hidden/clipped
controls. Record actual client/window dimensions and scale; do not label a
zoomed capture as an exact narrow-window test.

Preserve slot context (Ring2 stays Ring2), affix compatibility explanations,
empty prefix/suffix affordances, independent layer/whole-slot locks, Lock all/
Unlock all, and global skills/devotions/attributes locks. Use actual layer icons
or clear layer cues; remove game color markup and raw stat keys from primary
player text. Selection/preview names and images must refer to the correct base,
affix, component, augment, Ascended and relic layers. Do not invent nominal
rolled numeric tooltips for exact items.

Search shows main role, encounter, aggregation help, floors, allowed changes,
source/roll assumptions and budgets. Preserve autocomplete for selectors and
item requirements; normal users need names/icons rather than DBR fragments.
Error copy states what failed and how to recover. Missing/corrupt save or game
data, invalid draft, unresolved inventory, stale source and unsupported mechanic
need distinct recovery guidance; paths/OS/parser internals live in Technical
details. Clear/dismiss stale errors when the relevant operation recovers.

Results synchronize plot/list/inspection and show baseline deltas, burst,
recovery, confidence, required changes, and actual old/new item hover previews.
Avoid tick/title overlap. Mark a 300-second capped score as capped/≥ horizon,
explain it, and avoid implying literal unbounded time-to-death. Empty fronts,
cancellation, errors, and stale results must be honest states with clear next
actions. Do not fake an alternative to satisfy a screenshot.

Proof: capture layout at all four exact sizes. Run the complete action/error
workflow at 1280×852; repeat visibility, picker context, locks and Results
inspection at 960×640. Record actions checked at each size rather than running
every error at every viewport. Include pointer hover, selection changes,
keyboard access, missing/truncated inputs and recovery, cancellation/stale-results,
and settings restart persistence in isolated storage.
Use a supported real alternative after backend gates close. If automation cannot
hover/resize, use a genuine manual pointer-capable session or mark it untested.
Hover both old and selected layers; verify identity/source. Record-only values
retain that label and caveats; exact-roll deltas require retained physical
identity and computed roll values, not synthesized nominal tooltip numbers.
No presentation wording assertions or GUI technology replacement. Evidence:
[the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08); visual acceptance and full workflow acceptance separated.

## G — faithful public build conversion

**Goal:** admit attributable full builds without silently losing source fields.
Read/write `scripts/gt-builds-convert.py`, existing tag/source adapters, canonical
BuildSpec serialization only as needed. Classes: DATA, INTERACTION, EVIDENCE;
MODEL/PERSISTENCE if schema changes, declared before edits. Invariants:
INV-SEM-01/05, INV-EPI-01/02/03, INV-INT-03.

Start with current Cabalist, ice/physical Conjurer and Ghol Ritualist sources
listed in M48. Preserve URL, source/game version, raw payload hash and lookup
asset version/hash. Opaque GT IDs are version-scoped: an unversioned current
lookup cannot prove an older quickbar mapping. Resolve lineage or reject it.
If the original lookup/version is unavailable, mark that case lineage-blocked;
today's mapping cannot validate an older payload's opaque IDs.

Conserve mastery/level, every equipped layer including Ascended, skill ranks,
devotion stars versus generated proc/skill rows, bindings and supported metadata.
Move/PetAttack button commands are not damaging heads; expose a valid role-based
choice rather than guessing from quickbar left-click. Source allocations need
not be identical to older partial fixture selections. Emit a field conservation
report: preserved, explicitly non-semantic, or rejected with reason. Never
strip devotions/Ascended and call the result faithful.

Proof: independent source-to-canonical field comparison and round-trip;
unambiguous tag/record maps; central validation; version mismatch and unknown
ID failures. Nominal roll assumptions remain explicit. GD Stash primary source
can help validate decoded fields; it is not a combat oracle. No save crafting,
general downloader framework, broad ecosystem adapter, or community-DPS fitting.
Evidence: [the GD wiki](../../knowledge/09-gdmm-architecture.md#import-ownership-and-source-faithful-conversion-limits) with approved full inputs and loss reports.

## H — explain no-improvement outcomes before tuning search

**Goal:** establish candidate reachability/admission and useful search behavior
on corrected inputs, then address only a proved search defect. Initially EVIDENCE;
SEARCH_COVERAGE/SEARCH_PERF changes require a separately reviewed intervention.
Invariants: INV-SRCH-01/03/04/05/06/07/08/09/10, INV-ENG-01/02/06.

Read current portfolio/kernel/operator/candidate gate/archive telemetry. M48's
420/321/322 candidate evaluations and zero alternatives are bounded observations,
not proof that no better builds exist. Their level and stream issues must not
be used as optimization baselines.

Build a small independently enumerated improvement witness with allowed domains
and legal source rows. Show at least one genuinely better feasible candidate
under the same corrected evaluator/policy and trace seed → proposal → repair →
validation → confidence → archive → selected front. Distinguish initialization,
unsupported, legal/policy rejection, genuine dominance, and budget exhaustion.
For a small finite case use exhaustive feasible/archive truth; for full builds
report best-known outcomes, not known optima.

If an eligible witness is unreachable or lost, isolate the boundary before
changing algorithms. Keep strategy replaceable and the constraint kernel
feasibility-only. Do not add a production injection of the witness, seed from
the answer, relax locks, alter objectives, inflate budgets until a front appears,
or switch to a new optimizer speculatively.

Proof: fixed seeds/inputs; independently enumerated feasible set/front;
candidate-gate retention; actual candidate and full evaluator-request counters;
serial matched real-build runs at 60s/512 complete-candidate budget and smaller
deterministic checks. Record raw argv, termination, front hashes and useful
retained options. Stop if the cause is input/semantics, not search. Evidence:
[the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).

## I — checkpoint gates and current end-to-end diversity acceptance

Impact: EVIDENCE and INTERACTION acceptance only. Invariants: INV-EVAL-04/05,
INV-SRCH-01/04/05, INV-INT-03, INV-EPI-02/03, INV-ENG-01.

After integration run formatting, Clippy, doc checks, and the accepted default
and full nextest gates from TESTING.md serially. Required game-data branches
fail closed if data is missing; optional owner branches are recorded as actual
run or not run. Counts are inventory, not correctness scores. Do not rerun full
gates after every small edit; focused independent checks precede each handoff.

Use a compact manifest with exact source/canonical/binary/data/evaluator/roll
identities, level, real mastery pair, main role, mechanic streams, target,
execution assumptions, source mode, locks/budgets, exact argv and actual outcome.
Do not use names such as Warder/Dervish to infer mastery coverage.

Required cohorts, subject to explicit support/oracle gates:

| Cohort | Purpose | Required observation |
|---|---|---|
| Level-100 Grenado/Sorcerer and Commando references | Familiar owner workflow | Faithful field import; supported effects or specific fail-closed reason |
| Eric/Savagery and Messi/Righteous Fervor | Sub-100 level + replacers | True levels; role selectable; independently justified scheduled stream |
| CCarlos, the three rejected builds, and two classInfo import failures | Import/rule discrepancies | Conservation and named legality/data disposition; no forced admission |
| Cabalist, Conjurer, Ritualist | Pet diversity | Faithful full conversion; proved pet sources/counts or named unsupported rules |
| One controlled finite known-better build | Search/archive correctness | Feasible witness reachable/retained with exact constrained source |
| Genuine exact-owned player + stash/GDIA source | Physical ownership | Complete classification; candidate/replay seeds and IDs preserved |

Run corrected scopes: components+augments; components+augments+devotions;
Ascended-only legal-pool optimization in its authorized source mode; weapon-only;
general mixed domains; a mixed per-layer/per-slot lock case; Lock all/no changes.
Each scope must prove changed domains, frozen-field equality, legality, budgets,
confidence and exact source rules. Owned Ascended reroll ambiguity blocks that
mode, not a hypothetical legal-pool case. Match seeds/context/budget for paired
comparisons; do not interpret different rolls as a matched improvement.

Finite enumeration proves feasibility/ranking/admission for the declared modeled
instance; it does not calibrate game damage/survival or external combat numbers.

At least one supported genuine case must retain an alternative for live GUI
inspection of damage/survival, burst, recovery, changes, hover previews and
confidence. A no-alternative run is an honest valid outcome but cannot pass
alternative-inspection acceptance. If no genuine case retains an alternative,
that part of I remains WAITING_FOR_EVIDENCE; H's synthetic witness or a constructed
front cannot substitute. Genuine unsupported cases must still withhold
recommendations and explain the omitted effect. Exercise cancel/source freshness
and settings persistence. No hand-built fake front presented as an E2E success.

Maintain a 45-pair matrix with no source / source present / faithfully imported / validated /
supported evaluation / searched / useful alternative / GUI inspected. Do not
claim all 45 are tested; extend future coverage by distinct mechanic families
and explicit uncertainty. Game calibration is a separate column with actual
captures, not implied by green build/search results.
Only artifact-backed rows count as attempted. The denominator 45 is not a
completion quota; absent pairs remain untested rather than inferred from names.

Checkpoint output: [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08) plus compact inputs, command manifest,
raw evidence and current screenshots. Root states accepted capabilities,
remaining named gaps, and next decision. Update STATE/ROADMAP/knowledge indexes
after accepted semantic changes; preserve M48 and supersede it explicitly.
Verify owner saves unchanged; remove only generated audit scratch and integrated
worker branches/worktrees after central verification. Do not leave orphan apps,
copied save trees, repeated caches, or uncited experimental evidence.
