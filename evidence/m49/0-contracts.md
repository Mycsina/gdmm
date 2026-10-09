# M49 package 0 — contracts and oracle ledger

Status: source inspection complete; this records implementation facts and
evidence limits. Root dispositions below release the bounded package work. Impact:
EVIDENCE only. No production files, saves, or historical evidence changed.

## Scope and contract reconciliation

Package 0 asks what is proved and what each current contract permits. The
active brief requires the CandidateBuild/replay boundaries, inventory resolver,
skill role classifiers, exact-owned exception analysis, mode matrix, and named
M48 headline blockers (tasks/M49-PRODUCT-CORRECTNESS-PLAN.md:125–161).

INV-INT-05 says imported static evaluation and comparison are supported and
imported-roll improve is typed unsupported/deferred until candidate-local roll
identity survives the search/evaluator boundary (docs/INVARIANTS.md:141–145).
Current code implements an exact-owned identity path: CandidateBuild binds a
canonical Build to destination-slot physical rows and source fingerprints;
rows validate unique physical IDs and layer agreement, while
from_owned_complete requires a physical row for every equipped base
(crates/gd-model/src/build_spec.rs:75–80,127–185,235–244). roll_seeds projects
selected row seeds into evaluation and provenance_identity includes the
sidecar (build_spec.rs:247–282). Candidate evaluation includes that identity
in its key; archive replay requires owned provenance and checks current source
fingerprints (crates/gd-search/src/search.rs:2041–2054,
crates/gd-search/src/archive.rs:1716–1759). Search mutation drops provenance
for changed gear layers, then owned admission must attach a matching distinct
physical row for every equipped slot (build_spec.rs:316–368,
search.rs:3177–3276).

The product API enforces the split directly: an owned source requires
RollMode::Imported; without an owned source it rejects imported rolls with
“roll_mode=Imported requires exact owned candidate provenance”
(crates/gd-app/src/product.rs:535–558). This establishes a plausible
exact-owned exception at the provenance boundary; it does not establish a
general imported-roll exception. M48 never passed owned inventory intake: its
210-row mixed source reduced to 67 searchable base records and was rejected;
the save-only pool reduced 44 to 39 and was also rejected
(evidence/m48-product-audit/REPORT.md:176–195). There is no M48 end-to-end
owned candidate, improvement, and replay acceptance. The root must decide
whether the implemented identity path satisfies the invariant's release
condition after C1/C2 prove intake and conservation. No invariant rewrite or
generic imported-mode support follows from code existence.

Facts below are read from current source or recorded M48 observations. Leads
need the named independent oracle. Product choices remain for the root.

## Supported-change matrix

“Supported” means current source exposes the path and its admission boundary;
it does not claim M48 runtime acceptance or game accuracy. Owned rows that
change must pass centralized legality, user policy, constraints, confidence,
and archive admission (INV-SRCH-01; docs/INVARIANTS.md:67–71).

| Source × roll | Operation/layer | Status | Boundary and result provenance |
|---|---|---|---|
| Hypothetical × Nominal | Legal base gear, modeled affix/Ascended choices, hypothetical addon optimization, and non-equipment skill/attribute/devotion/action changes | Supported in code | Search uses the hypothetical pool and ordinary canonical Build; source sidecar is empty. Policy and central validation remain gates. Not a global-optimum claim. |
| Hypothetical × Imported | Any gear or non-gear mutation | Rejected | Product request fails before search because imported mode requires exact owned candidate provenance (product.rs:543–548). |
| Owned × Nominal | Any operation using supplied physical source | Rejected | Product request requires Imported rolls for an owned source (product.rs:543–545). |
| Owned × Imported | Select or move a complete existing physical row, including base, affixes, component, augment, relic bonus, Ascended record, and seeds | Supported in representation; product acceptance deferred | Candidate requires one distinct exact row per equipped base and layer/source identity agreement. Search can choose an existing row for a changed slot and archive the sidecar. No M48 owned run passed intake; C1/C2 proof is pending. |
| Owned × Imported | Change attached component/augment by consuming separate owned stock | Deferred / not represented | OwnedItemInstance stores the item’s attached component/augment, seeds, and stack_count, but no attachment-consumption ledger or result identity distinct from a physical item row (crates/gd-model/src/inventory.rs:122–142). A changed layer loses the old row and must match a replacement physical row (build_spec.rs:316–368). |
| Owned × Imported | Recraft/reroll an affix or Ascended layer | Deferred / not represented | Exact-row search may select another already-owned row with its exact layer and seeds. Candidate identity has no crafting transaction/result identity; a changed layer invalidates old row provenance (build_spec.rs:127–185,316–368). |
| Owned × Imported | Hypothetical craftable attachment on an owned base | Deferred / not represented | This combines an owned row with a hypothetical result. Candidate rows must match the complete represented layer; no mixed source/result mode is encoded (build_spec.rs:127–185; product.rs:543–548). |
| Owned × Imported | Non-equipment mutation while equipped gear is preserved | Supported in representation; product acceptance deferred | with_mutated_build retains selected rows for non-gear changes. Candidate identity/archive provenance remain attached; normal search gates still apply (build_spec.rs:316–355). |
| Any source × any mode | Unknown, unresolved, stale, duplicate-identity, or unrepresentable source row | Rejected / fails closed | Snapshots retain unresolved rows; product resolution rejects them. Exact candidates reject malformed IDs, duplicate physical copies, source fingerprint mismatch, and unsupported modifier/transmute/second-Ascended metadata (inventory.rs:198–215; build_spec.rs:165–205; product.rs:95–145). |

Inventory rows distinguish equipped, player stash, player inventory, shared
transfer, GDIA, and legacy path-only identities (inventory.rs:19–49).
stack_count is preserved as row data. Candidate validation enforces distinct
equipped instance IDs; it does not decrement stack counts. M48's pool included
components, crafting/consumable and story rows; the search resolver looked up
each base_record in gear ItemDb.by_path, and aggregate rejection counts did not
identify row-level categories (REPORT.md:176–195). C1 needs an independent
row-by-row census before the root decides which non-gear categories are
retained, ignored, or accepted as attachment stock.

## Contract and oracle ledger

| Claim / current fact | Current evidence | Independent oracle required | Unknown / blocked package |
|---|---|---|---|
| Save level survives in source metadata, but canonical parser creates level-100 Build/CharConfig. | M48 report gives levels 33, 42, 24 and the finding (REPORT.md:74–92); M49 names parser seam (tasks/M49-PRODUCT-CORRECTNESS-PLAN.md:163–184). | Independently decoded copied-save level or visible game sheet; direct budget arithmetic; canonical round-trip and caller propagation. | A. Actual save-level fidelity remains unverified until independent source exists. M48 DPS is not a correct-number oracle. |
| BuildSpec stores one main_skill. Model ButtonClass separates HeldMain, Rotation, Debuff, Movement, Reactive, Transformation, Toggle, Proc, Potion and NotButton by type/payload; GUI has an additional Skill_Attack*/BasicAttack filter (skills.rs:129–160,307–365; gd-gui/src/main.rs:4905–4925). | M48 GUI omitted Eric's invested Savagery while CLI resolved it (REPORT.md:56–62). Model classifier calls ChargedScaling HeldMain (skills.rs:313–333). | Compare installed template/payload and actual action role; prove each intended allocated action appears in the picker and has an evaluator stream. | B1. Classifier coverage does not imply picker coverage. |
| Charged replacers can have zero practical main rate. | M48 Eric/Savagery: 7 DPS; Messi/Righteous Fervor: 70 DPS; each printed main rate 0 (REPORT.md:99–113). Both are HeldMain families (skills.rs:325). | Installed fields and independent charged-stack cadence derivation or controlled game observation; stream-level check. | B2. M48 output does not identify the missing charge rule or stream term. |
| Owned identity is physical row plus source fingerprint, not base path. Candidate sidecars preserve duplicate copies, full layers, and seeds. | inventory.rs:19–49,122–194; build_spec.rs:75–115,127–185,247–282; failed M48 intake (REPORT.md:176–195). | Row-by-row copied source census; exhaustive small assignment; real copied player+transfer improve/replay. | C1/C2. M48 proved neither intake nor full workflow. |
| Pet model stores attack, innate growth, TTL, and a parsed OA equation; pet_spawn_chain reads first spawnObjects and accepts only monster type Pet (skills.rs:201–231,1228–1310). M48 reports one DPS row per allocated summon, no explicit multiplicity, rank-dependent limits/multiple Skeleton chains, and an OA role issue (REPORT.md:144–160). | Source trace and M48 current-data diagnostics, not calibrated aggregate game comparison. | Authoritative installed rank-specific spawn records plus engine/game evidence for player level, summon rank, spawned level, attack rank, variants, count/limit, and uptime. | D; version and per-mechanic applicability remain open. |
| Removing rank-12 Master of Death leaves four modeled pet rows unchanged despite its linked +85 total damage and +12 OA modifiers (REPORT.md:162–174). | Controlled current-data pair; both outputs remain unsupported headline. | Trace modifier target/activation; isolated expected pool arithmetic plus active-game tooltip/observation. | E; do not generalize one modifier to every pet bonus. |
| Unsupported headline confidence blocks improve; absolute unsupported baseline effects return a typed error (product.rs:742–756; evaluator confidence.rs:166–226; INV-EVAL-04/05). | M48 result and confidence tables (REPORT.md:99–113,144–174). | Source-linked mechanic coverage and confidence registration oracle; demonstrate removed registration is detected. | B2/D/E/H. Confidence does not validate represented DPS. |
| Public-build mappings are source/version sensitive. M48 found opaque quickbar ID/fixture conflicts and lookup assets without version labels alongside fixtures (evidence/m48-product-audit/corpus/pet-and-public-builds.md:23–47). | Original payload hashes and URL/version rows in that report. | Versioned original payload, lookup/schema identity, raw hash, and field-level comparison. | G; intake is not faithful conversion or combat validation. |
| Three bounded hypothetical searches retained no alternative; budget does not prove no better feasible build (REPORT.md:197–217). | Recorded runs/configuration and explicit limit. | Independent feasible improvement or exhaustive small-instance optimum; preserve seed/budget and “best known” scope. | H. Repair baselines, streams, and owned intake first. |

### M48 unsupported headline entries

These are the 40 distinct record/mechanic and family pairs marked headline and
unsupported in evidence/m48-product-audit/cli/confidence-components.tsv. This
is not a full-game unsupported-effect inventory. Repeated case/mode rows are
collapsed; the TSV remains the exact reasons.

| Family | M48 records/mechanics |
|---|---|
| Missing pet damage | records/skills/playerclass02/thermitemines1.dbr (Thermite Mines); playerclass03/summon_raven1.dbr (Raven); playerclass04/summon_bladespirit.dbr (Blade Spirit); playerclass07/arcaneseal1.dbr (Arcane Seal); playerclass09/summon_celestialguardian1.dbr (Celestial Guardian). |
| Missing pet uptime | pets (pet summon uptime aggregate). |
| Auto-cast proc trigger stream | records/skills/itemskills/componentskills/compb_kilrianflame.dbr, compb_staticcharge.dbr; itemskills/item_doombolt.dbr, item_elementalseal.dbr, item_fireball1.dbr, item_fireball3.dbr, item_poisondotnova_01.dbr, item_ringoficefire.dbr; itemskills/legendary/item_alkamos_rimefire.dbr, item_elementalseal.dbr, item_eternalhaunt.dbr, item_ice_nova_01.dbr, item_icespikenova.dbr, item_lightningbolt.dbr, item_shadowbolt.dbr, item_sigilofconsumption.dbr; itemskillsgdx1/componentskills/compb_annihilation.dbr, firerain_set.dbr, legendary/howlingwind.dbr; itemskillsgdx2/legendary/icespread.dbr; itemskillsgdx3/legendary/markofstonethane.dbr, obsidianfaultline.dbr. |
| Weapon-pool trigger | records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr, item_barrelsmithsalvo.dbr, item_duelist.dbr. |
| Duration-buff uptime | records/skills/itemskills/relics/relic_elementalimbalance.dbr, relic_zeal.dbr; itemskillsgdx1/legendary/whispersofthevoid.dbr; timed buff folds aggregate. |
| Proc payload uptime folds | proc payload folds aggregate at one, two, or three terms; case-specific records and reasons are in the M48 TSV. |
| Idle-window filler | default-attack filler aggregate. |

M48 separately names charged-replacer streams and missing pet-passive
contribution. They need distinct mechanic and confidence scopes. This list
does not imply a shared repair or trustworthy rate from adding damage alone.
The report's original scope and limits remain immutable
(evidence/m48-product-audit/REPORT.md:1–20,138–174).

## Smallest useful package oracles

| Package | Independent oracle or explicit blocker |
|---|---|
| A | Copied-save level from independent decoder/visible sheet; independent level budget arithmetic; field conservation and parser-to-session/search propagation. |
| A2 | Copied class allocation plus independent save decoder/game field and installed templates. If one/zero mastery is not established, stop at a bounded representation proposal. |
| B1 | Installed class-tree role/type and payload plus actual allocated-action selection; model classifier tests do not prove GUI coverage. |
| B2 | Independent charged-replacer cadence/stack rule from installed records and a controlled observation or hand derivation. Do not pin M48 DPS. |
| C1 | Per-row classification against copied bytes and installed record class; exact counts including unresolved rows and stack quantities. |
| C2 | Exhaustive assignment on a small pool and copied player+transfer workflow; preserve layers/seeds/IDs through candidate evaluation and archive replay; stale-source negative. |
| D | Per-summon authoritative spawn variant, count/limit, level, and uptime rule. If unavailable, leave that scope unsupported. |
| E | Per-bonus target/activation trace and independent isolated pool arithmetic or controlled observation; register unsupported material effects in confidence. |
| F | Live GUI at required viewports on integrated faithful inputs; test recovery path and ensure unlocked controls do not promise rejected backend work. |
| G | Versioned original public payload and source schema/lookup identity with raw hash; field-by-field conversion census. Public scores are not combat oracles. |
| H | Independent known improvement or exhaustive toy optimum on a repaired trustworthy baseline, with seed/budget stated. Else inconclusive. |
| I | Current installed build, accepted packages, current import/level/source identities, CLI and GUI use, confidence, and result replay. M48 output is not an expected-value oracle. |

## Root disposition points

### Accepted disposition — 2026-10-03

- A is released at the importer/parser seam under the plan's explicit level
  policy. Mapping, integrity and caller propagation may be proved independently
  of combat calibration; save-level fidelity needs the separate decoder check.
- C1 classification may proceed after its preflight. C2 must prove complete
  candidate-local row identity, source freshness and replay before an exact-owned
  workflow is accepted under INV-INT-05. Do not widen generic Imported admission.
- Owned-stock attachment consumption and mixed owned/hypothetical result
  identity remain deferred this iteration. Preserve/classify stock rows and
  expose the capability limit; no invisible source switch or unlocked-control
  promise. Complete exact-row selection and supported hypothetical mutations
  remain separate capabilities.
- The named confidence families remain unsupported until their own applicable
  rule is proved. A missing contribution is not repaired by changing its label.

The following points remain conditions for later release, not permission to
invent a transaction model or broaden the product claim.

1. Decide the scope where exact-owned candidate-local sidecars satisfy
   INV-INT-05 after C2 proves source intake and replay. Until then,
   generic Imported/hypothetical improve remains rejected.
2. Define whether stack_count is reusable stock and specify consumption and
   result provenance before exposing owned-stock attachment operations.
3. Keep nominal hypothetical attachment search distinct from exact physical
   owned-row choice. A mixed owned-base/hypothetical-addon operation needs an
   explicit result identity and policy decision; current code does not encode it.
4. Treat M48 confidence rows as named leads. Each record family remains blocked
   until its own rate/activation/uptime contract and confidence registration are
   proved.

### Conversion source-scope audit — 2026-10-04

The current conversion confidence reason overstated its evidence by claiming
owner-build verification. No owner conversion capture or ledger was found;
`docs/capture-protocol.md` still marks both `+conv-local` and `+conv-global`
states pending. The indexed mechanics matrix is narrowed to its actual fixture
scope, and the confidence reason now cites the official rule source while
leaving linked-modifier percentage routing and owner capture explicitly open.

The official [Crate Combat Guide, Conversion section](https://www.grimdawn.com/guide/gameplay/combat/)
defines local skill conversion before global gear/buff conversion and later
equipment/aura/passive percentage bonuses. It also says a percentage on a skill
modifier changes to the converted damage type. The existing evaluator fixtures
instead place percentages on the main skill record itself; neither
`skill_pool_terms_do_not_follow_conversions` nor
`converted_damage_gets_only_the_new_types_percentage_bonuses` constructs an
allocated `Skill.modifiers` node or an equipped `ItemSkillModifier`. Thus those
fixtures do not arbitrate the linked-modifier case. Community-posted tooltip
comparisons support additive ordinary percent bonuses, but they are not treated
as authoritative numeric game evidence here. This note does not accept a 500
or 800 damage oracle, change evaluator behavior, or establish a current owner
capture. Any numerical fix or confidence-level change needs a separate scoped
disposition and evaluator-identity review.

### Conversion capture preparation — 2026-10-09

This is preparation and source evidence only. No live tooltip was captured, no
damage formula was selected, and no evaluator change is authorized by this
entry.

The current raw Store query was run with `target/release/gd-cli map-tags` against
Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, cache
`b51a687127457d06d19e71761eacf664330fc8195889e68a7cdc1285078b5f96.bin`, and
root `database.arz` SHA-256
`68761caed0f5c6b1fc14e7eb990d41c9b67e681830e4e2e29a8cf0a8266459a6`. The
current `Game.dll` SHA-256 is
`07775a297050e84a846af1182731700614fb8b7bb41cca46b37fd24c90529387`.
The
request and response hashes are
`9b161e813efd9553f2fd28478545ac6e8034a6d33c45383e189fdb6c17f4ed76` and
`8a3c3f614ae3ed201777aa42d4e2a06163acb24261e4c60bd82bced726875603`.
The four exact rows were:

| Record | Current raw values relevant to the test | Normalized row SHA-256 |
|---|---|---|
| `records/skills/playerclass02/grenado1.dbr` | `Skill_AttackProjectile`; rank 12 physical min 1083, max 1330; max rank 16, ultimate 26 | `ec2847d0a49d8d6e935cf456d1c9c7ca390a6383a15366dd9bcfa92bd27ef88` |
| `records/skills/playerclass02/grenado1b.dbr` | `Skill_ProjectileTransmuter`; max/ultimate rank 1; queried generic `offensiveConvert*` fields are zero and do not expose the authored conversion percentage | `6b653b45ca893944ebe347ba4ce3f5c4fdd74b56878a6f7fac32280c89ac5efe` |
| `records/skills/playerclass02/grenado2.dbr` | `Skill_ProjectileModifier`; rank 12 `offensivePhysicalModifier=250`, `offensiveFireMin=535`; max rank 12, ultimate 22 | `499f4a0db8ff2e1da811eef86c25645a215d811e7e3be43e184596924b685bd0` |
| `records/skills/playerclass02/grenado3.dbr` | `Skill_ProjectileModifier`; rank 12 `offensiveFireModifier=98`; max rank 12, ultimate 22 | `a5fbf9bbd80b1f6ddf1eb489799dcf59bd40b93ee683f18f87774e39eb0e5c5c` |

These are raw record values, not the test character's effective ranks or
tooltip values. Capture the actual effective ranks for Grenado, Skyfire,
High Impact, and Shattering, plus the character sheet's global Lightning
percentage (`L`) and the complete per-type tooltip min/max. Keep all gear,
devotions, toggles, buffs, and other ranks fixed; use the Spirit Guide in the
test character to capture Skyfire off, then on, while recording the sheet and
skill tooltip in each state. First confirm the off state agrees with the
measured unconverted baseline. A nonzero observed `L` is needed to distinguish
additive from multiplicative percentage stacking. Conditional on a verified
rank-12 `S=98%`, the competing Lightning percentage factors are `1+S+L`
(additive), `(1+S)(1+L)` (multiplicative), and `1+L` if the linked source
percentage contributes nothing. Do not apply these predictions until actual
ranks, source terms, and a nonzero `L` have been recorded; no numeric outcome is
accepted here.

An isolated CrossOver bottle named `M49 Conversion Test` is prepared at
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/M49 Conversion Test`.
Its game directory is
`.../drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn`; its local
Documents mapping is the ordinary directory
`.../drive_c/users/crossover/Documents`, not a symlink. The tracked fixture
`fixtures/import/sorcerer_fixture.gdc` (SHA-256
`6e117a2f705ba6c030ece87dbf7e57c97d6e970f80a70210779586aa0a19493d`) was
copied to
`.../drive_c/users/crossover/Documents/My Games/Grim Dawn/save/main/_Test Sorcerer/player.gdc`;
the separate `measurement-baseline/player.gdc` reset copy has the same hash.
The test-local
`.../Documents/My Games/Grim Dawn/Settings/options.txt` has
`cloudSaving = false` and SHA-256
`10eb07ff3b90dc9c07424620d0f52fea7f7f35bb6bab9231a3eb25edc669c9ed`. The
fixture is v2 / expansion 3 / archive v8, 9,983 bytes, level 100 Sorcerer;
the read-only dump does not establish its location, currency, allocated skill
ranks, or Spirit Guide readiness. No source Steam `userdata`, `config`,
`loginusers.vdf`, localconfig, or authentication data was copied. The standalone
`steam.exe` was copied to the test bottle to bootstrap the official client; its
source and test SHA-256 are both
`48ea0576865d2dfda26001b7b210c3f7559d46e647424cd11704eb1ea842fe5a`.

Original saves were re-hashed after preparation. All nine Steam Cloud save
files and eight host Documents save files match their preflight hashes:

| Original save | SHA-256 |
|---|---|
| Steam `_CCarlos/player.gdc` | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` |
| Steam `_bate em mim/player.gdc` | `dd7980dc7d3fd3012a1d60d3a01857099cecf549dab9d7b2487df332c08995cf` |
| Steam `_sabrina carpenter/player.gdc` | `f004efdafb4f1b084e899521f95a2ef5575647388f4ba8c0a688d26c5042be34` |
| Steam `_ggg/player.gdc` | `30bae4250906ba0f0ff8a18bdde81dea275b84b02ec9eff2e800fbd92dc920a3` |
| Steam `_eric cantona/player.gdc` | `9fbd9da795d4502d8f31f28ef75134542f73574d9df8eca717a53e81db034750` |
| Steam `_messi/player.gdc` | `41bb93793f8d61d9e0f98eb6bf318eacca023f610ce408501775a15d8019b70a` |
| Steam `__asd/player.gdc` | `1bc373b6c4bb691bd51e78032cf32053556c6574fdb82133763b539a804aacb3` |
| Steam `_DamWin/player.gdc` | `8f883b63031544916f9e60dc8cb714e7736c489958ca901ef7212c7ee11534b` |
| Steam `_asd/player.gdc` | `49ca0db96a1e3f6ad3b9b3d14b5caadcb9593a18691df8baf816ec10d71debc1` |
| Documents `_Omen/player.gdc` | `bf95f74102039ef743a763ee9a7bd099eec5006c7ddb957481efc71e4dff3fc2` |
| Documents `_bate em mim/player.gdc` | `0d517b4944a70da76c061aa25c2904533bcceaa26f294d1b13bbbec8d934f095` |
| Documents `__bate em mim/player.gdc` | `f1b0ff9025a7c12640f68cda7ccddf214b601217032910b925f5bb77b82453ac` |
| Documents `_Tomas/player.gdc` | `9bbf49fc787b85a31b4bb0902c3b7bd78ff1f2bfbcc85e7d0a46d160797b903a` |
| Documents `_messi/player.gdc` | `8da5493b5436a080be5d1c1234d3248502e439f88ada1952a086762670b0b774` |
| Documents `_Controla/player.gdc` | `cc39e80a688cba956edb5aa7f50dd233c44bb961f31f48e21afd599030b59859` |
| Documents `_DamWin/player.gdc` | `79af409db3a6a9b6cf0bb95dd51a492f0626261270195aa7499638096445e1b3` |
| Documents `_asd/player.gdc` | `49ca0db96a1e3f6ad3b9b3d14b5caadcb9593a18691df8baf816ec10d71debc1` |

Before the test Steam client was bootstrapped, this supported CrossOver runner
attempt exited 53:

```sh
/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine \
  --bottle 'M49 Conversion Test' --no-update --wait --verbose \
  --debugmsg +loaddll,+module \
  --cx-log /tmp/m49-conversion-loader.cxlog \
  --cx-app 'C:\Program Files (x86)\Steam\steamapps\common\Grim Dawn\x64\Grim Dawn.exe'
```

Its Wine module log records
`SteamAPI_IsSteamRunning() did not locate a running instance of Steam` and
`Could not determine Steam client install directory`; `Game.dll` and `Engine.dll`
loaded. This establishes that the test bottle lacked a discoverable Steam
client at that attempt, not a licensing or game-mechanics result. The standalone
Steam bootstrap is now running only in the test bottle (`steamwebhelper` reports
`steamid=0`); no credentials were entered and no game launch was retried. CUA
could not attach to the CrossOver UI (timeout), so visible login state has not
been independently observed. Test-bottle folder for the user if the shortcut
is absent:
`/Users/mycsina/Library/Application Support/CrossOver/Bottles/M49 Conversion Test/drive_c/Program Files (x86)/Steam`
(`steam.exe` is in that folder). The next required action is manual sign-in to
this isolated Steam client; stop if it offers to enable Cloud or if it points
to any original save path. Capture remains pending until authentication, a
verified character state, and the paired in-game screenshots/save exports are
available.

### Isolated Steam authentication and Cloud preflight — 2026-10-09

This updates the test-bottle sign-in state above. The isolated Steam client
logs now provide positive authentication evidence: `logs/connection_log.txt`
contains two earlier failed attempts followed by a `logged on` event at
22:16:30; `logs/steamui_login.txt` contains a success phrase at 22:16:34
(local client log time). Their file mtimes are 22:16:34 and 22:16:40. This
supports that the user completed sign-in in the test bottle. The helper process
command-line `steamid=0` is not used to contradict those later log events.
`config/loginusers.vdf` has `RememberPassword=1`, `WantsOfflineMode=0`, and no
`MostRecent` key. No account name, password, token, or credential content was
emitted or recorded here.

The CUA inventory also exposes a separate native macOS Steam process:
`/Users/mycsina/Library/Application Support/Steam/Steam.AppBundle/Steam/Contents/MacOS/steam_osx`
(PID 62970 at inspection). This is distinct from Steam in the M49 CrossOver
bottle and was not opened or changed. The CrossOver UI was selected on
`M49 Conversion Test`; its app list reported no registered applications, and
the only CrossOver windows were its main window and the Run Command window
running `C:\Program Files (x86)\Steam\steam.exe`. While that command was
running, bottle task-manager controls were disabled. CUA did not expose a
separate Wine Steam window, so the authenticated test client could not yet be
used to inspect or change Steam's Cloud controls.

The test-local Grim Dawn `options.txt` remains `cloudSaving = false`, SHA-256
`10eb07ff3b90dc9c07424620d0f52fea7f7f35bb6bab9231a3eb25edc669c9ed`. This is
not proof that Steam Cloud is off. Inspected test Steam config files exposed
no Cloud boolean; `cloud_log.txt` includes client sync activity but no Grim
Dawn AppID `219990` or test-character reference, and the test bottle has no
`userdata/.../219990/remote/save` directory. Steam's official control paths
are client **Settings > Cloud** for all games and Grim Dawn **Library >
Properties > General** for its per-game setting ([Steam Cloud support](https://help.steampowered.com/en/faqs/view/68D2-35AB-09A9-7678)).
CrossOver documents creating an app launcher from the selected bottle's Run
Command window ([Creating a Launcher for a Windows Application](https://support.codeweavers.com/en_US/common-actions/creating-a-launcher-for-a-windows-application));
the active runner window was still executing, so no launcher was created during
this inspection.

The nine source Steam saves and eight host Documents saves were re-hashed after
sign-in and remain identical to the 17 preflight SHA-256 values above. No game
was launched after sign-in. The user's requested follow-up to bring the
`M49 Conversion Test` Steam window into view and verify/turn off both Cloud
controls remains pending. Do not launch Grim Dawn until those two settings are
visibly off in the isolated client; the damage capture and all conclusions
remain pending.
