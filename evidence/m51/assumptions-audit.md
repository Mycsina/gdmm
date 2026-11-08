# M51 assumptions audit: constrained Grim Dawn improvement

Source baseline: `8c2400f`. Source line references below describe that
baseline before the M51 module extraction. The integration owner checked the
persistence corrections against the archive implementation. These findings do
not claim live-game validation.


Read-only source and evidence audit for M51. No repository files were changed; no build, tests, game run, or external research was performed. The M51 request is an organizational/API refactor only: preserve game mechanics, confidence, progression, defaults, policy, and serialized meanings. This report distinguishes coded assumptions from explicit approximations, unresolved game facts, and persisted facts. It does not authorize semantic changes.

## Corrections to the initial audit

1. **Target persistence was overstated as absent.** `ImprovementFile::from_front_with_deltas` receives the DPS target and stores it in top-level `ImprovementFile.target` (`crates/gd-app/src/product.rs:1070-1081`; `crates/gd-search/src/archive.rs:1766-1775,1902-1919`). `TargetJson` stores resistances, DA, armor, absorption, and freeze eligibility (`archive.rs:1673-1691`). Per-build specs store resistances, DA, armor, and absorption (`archive.rs:2641-2696`). Therefore the archive persists most DPS target inputs. **Remaining gap:** `TargetJson` omits `pack_size` and `pack_radius`, even though product search config uses both (`product.rs:1471-1477`); the target conversion restores defaults for omitted fields (`archive.rs:1695-1704`). Non-default pack geometry is not self-contained in the archive. Freeze eligibility is top-level but absent from per-build specs.
2. **`ProductAssumptions` is not the complete archive.** It records survival encounter/scenarios/floors/aggregation/difficulty, roll mode, and source fingerprints (`product.rs:365-390`), but not the `SessionContext.target`. Its omission alone does not mean the artifact omits the target: the separate top-level `ImprovementFile.target` is populated. This is a record-shape/UI inspection issue; the actual artifact has partial target persistence as described above. Do not state that all target inputs are absent.
3. **Candidate source mode is persisted per archive row.** `ArchiveBuildJson.source_mode` is `Owned` or `Hypothetical`, is derived from candidate provenance during improvement-file construction, and is checked against the presence of provenance (`archive.rs:1638-1650,1711-1728,1731-1748,1880-1900`). Thus the archived candidate's source mode is explicit. At request entry, mode is still inferred from `owned: Option<OwnedSources>` and checked against `roll_mode` (`product.rs:214-237,535-558`); that is an API representation choice, not lost archive state.

## Findings, prioritized for constrained improvement

### P1 — User constraints default to all-free at the product API

**Classification:** deliberate default, high-impact interaction assumption. `ProductImproveRequest::default()` selects `UserPolicy::default()` (`product.rs:240-263`); `UserPolicy` documents every domain as Free (`gd-model/src/build_policy.rs:64-90`). The search-level `policy: None` contract is also unrestricted (`gd-search/src/search.rs:497-501`). The GUI can construct explicit slot/layer and domain policy, but API callers can accept the broad default. Product goal is improvement under explicit user constraints. Results do serialize policy metadata (`product.rs:1075-1080,1110`), so the executed scope is recoverable when supplied.

**Preserve during refactor:** policy compilation remains baseline-anchored and fail-closed; `only`/subsystem presets and inline policy compose exactly as before (`product.rs:559-564`; `compile_product_policy` begins at 1208). Do not silently broaden a request by replacing absent policy with unrestricted policy. Any new required-policy API/default is a product/interaction change needing separate authorization.

### P1 — Quest-derived skill and attribute budgets are maximum-budget assumptions

**Classification:** documented assumption; individual save progression unknown. `charsheet.rs:38-40,64-79` adds 13 skill and 10 attribute quest points to every level. `Build` stores level and point allocations but no quest completion or earned-point count (`gd-model/src/build_spec.rs:59-73`); central validation uses those level-derived totals. M49 A evidence explicitly says this is a maximum assumption and does not claim individual save-owned budgets (`evidence/m49/A-import.md`, “The skill and attribute point helpers…” and “Still unproved here”).

**Risk:** imported or edited builds can pass legality with points that the character may not have earned. No independent per-save quest oracle was established here. **Preserve during M51:** retain current numbers and behavior; do not guess progress. Keep any UI or evidence wording at maximum-budget/assumption level. A future semantic fix needs a typed progression source and its own impact review.

### P1 — Fixed devotion ceiling is not per-character devotion progress

**Classification:** documented maximum, character-specific attainment unknown. Validator and devotion model use a fixed 55-point budget (`gd-model/src/validation.rs:72-73`; `gd-model/src/devotions.rs:9-10,36-49`). Build has selected stars/constellations and points spent, but no quest progress (`build_spec.rs:15-25`). M49's contract separately warns that a 55-row count does not prove 55 point-spending stars (`evidence/m49/G-source-preflight.md:11`).

**Risk:** the maximum can be confused with an imported character's earned budget. **Preserve during M51:** do not add guessed level-to-devotion rules or silently alter the 55 cap. Keep per-character attainment unresolved unless source/save evidence supports it.

### P1 — Confidence cancellation can report `capture-validated` without a capture

**Classification:** code-level confidence semantics; needs owner disposition, no calibration inferred. A no-remaining-components relative result returns `Confidence::CaptureValidated` (`gd-evaluator/src/confidence.rs:297-307,1523-1541`). Component matching uses only record, mechanic, relevance, and confidence (`confidence.rs:1547-1596`); it does not compare rank, value, reason, activation, or the `cancels_in_relative` flag. The code comment treats same classification as “shared verbatim.”

**Risk:** if an effect changes while that key remains the same, it can be counted as canceled; the resulting capture label also describes evidence that may not exist. This audit did not run a counterexample and does not claim which production candidates trigger it. **Preserve during M51:** no confidence changes. Keep this as a semantic issue for separate review; a future fix should distinguish algebraic cancellation from actual external capture and prove which component state is invariant.

### P1 — Allocated permanent buffs have no explicit toggle state in Build/context

**Classification:** implicit evaluator assumption; some effect activation rules remain unknown. `Build` holds skill point allocations without a toggle-state field (`build_spec.rs:59-73`). `is_permanent_sheet_skill` includes passive, buff, disguise, and on-hit skill families (`gd-evaluator/src/build.rs:1595-1608`); allocated non-timed permanent skills and linked buff payloads are folded (`build.rs:1230-1246,1768-1799`). `ExecutionProfile::StartingState` covers charges and temporary pressed buffs, not persistent toggle choices (`gd-model/src/execution.rs:8-33`). M49 E specifically states that source linkage does not establish Master of Death activation (`tasks/M49-PRODUCT-CORRECTNESS-PLAN.md:449-493`).

**Risk:** points invested can imply activation for a toggle without an explicit request choice. No independent in-game activation evidence was checked in this audit. **Preserve during M51:** keep current folding and confidence unchanged; do not convert this assumption into a confirmed rule. A future contract needs explicit activation or a named, visible default with effect-specific confidence.

### P2 — Proc and timed-buff uptime has explicit approximate fallback rates

**Classification:** deliberate, documented approximation—not an unacknowledged game-rule claim. Static path describes uptime as default rates based on isolated main-skill rate/default encounter (`gd-evaluator/src/delta.rs:521-526`). Timed-buff confidence says uptime is `min(1, duration/(cooldown+cast time))`, ignoring cooldown reduction and cast speed, and marks it Approximate (`gd-evaluator/src/confidence.rs:1351-1385`). The product persists execution profile/rotation details but `ProductAssumptions` has no structured field naming this uptime basis (`gd-app/src/product.rs:365-390,1123-1131`).

**Preserve during M51:** preserve formulas, approximation levels, and their component reasons. Do not upgrade confidence or fit cadence. Keep the distinction between explicit practical execution and fallback static uptime visible if result organization changes.

### P2 — Target artifact is mostly self-contained but drops pack geometry

**Classification:** confirmed serialization omission; not a claim that the entire DPS target is missing. `TargetProfile` includes pack size/radius (`gd-model/src/damage.rs:71-93`) and product passes them to search (`product.rs:1471-1477`). `TargetJson` stores only resists, DA, armor, absorption, freeze eligibility (`archive.rs:1673-1704`); build-spec target metadata also omits freeze and pack geometry (`archive.rs:2680-2696`).

**Risk:** results evaluated with non-default pack geometry cannot be replayed from the archived target alone. Product `ProductAssumptions` also omits the DPS target, but archive-level `target` carries most of it. **Preserve during M51:** do not change target semantics/schema implicitly. Treat pack geometry retention as a separately authorized persistence correction if required.

### P2 — Source mode is implicit at request construction, explicit at archive row

**Classification:** known representation split; no archived candidate ambiguity. `ProductImproveRequest.owned` plus `roll_mode` determines source path; Owned requires Imported and Imported requires owned candidate provenance (`product.rs:214-237,535-558`). Search source is selected from whether source resolution returned a snapshot (`product.rs:647-653`). Archive rows serialize explicit mode and provenance (`archive.rs:1711-1728,1880-1900`).

**Preserve during M51:** source-resolution module must preserve envelope/path mutual exclusion, read-once-per-operation behavior, fresh source resolution on later operations, source fingerprints, and fail-closed unresolved-row checks (`product.rs:80-99,100-110,117-130,134-165`). Do not infer that Owned means arbitrary craft/attachment mutation: it means exact represented physical rows and current supported operations.

### P2 — Product assumptions contain survival selection; target/execution are separate context

**Classification:** architectural split, partly serialized elsewhere. `SessionContext` owns target and execution (`gd-session/src/lib.rs:181-209`). Product independently sets default practical rotation/profile and weighted average (`product.rs:604-640`), and uses the session target for DPS (`product.rs:647`). `ProductAssumptions` instead records selected survival encounter and aggregation/difficulty (`product.rs:565-595`). The saved file has top-level target and an `execution` section (`product.rs:1070-1081,1118-1131`).

**Risk:** treating `ProductAssumptions` as a complete one-stop request snapshot would lose the context split and omit target there. **Preserve during M51:** keep DPS target, execution profiles/rotation, and survival encounter distinct; do not collapse the selected survival encounter into a DPS target. Maintain the top-level target and execution persistence as existing output contracts.

### P3 — Generic search compatibility baggage is not product mode authority

**Classification:** deliberate compatibility API. `SearchConfig.item_pool` is described as base-path compatibility restriction; `search_source` is the full source universe (`gd-search/src/search.rs:487-496`). `AscendedSource` remains an alias of `SearchSource` (`search.rs:520-523`).

**Risk:** future module extraction could wrongly equate base-only `item_pool` with full physical provenance. **Preserve during M51:** product source resolution and CandidateBuild provenance stay authoritative. Do not remove/rename compatibility fields as part of `gd-app::product` organization without caller audit; no generic cross-game abstraction is warranted for this Grim Dawn-only product.

## Refactor preservation checklist: `gd-app::product`

These behaviors are constraints on an organizational/API-only refactor; changing any requires separate disposition.

| Responsibility | Current behavior and anchors | Must not be lost |
|---|---|---|
| Request | `ProductImproveRequest` carries Build, roll mode, `SessionContext`, `UserPolicy`, subsystem/preset selection, survival, owned sources, budgets, seed, timeout, floors, provenance metadata (`product.rs:211-237`). | Keep context, policy, selected encounter, source metadata, `no_proc_credit`, timeout/seed/budget, and separate product vs session assumptions. Defaults are current behavior, not permission to revise game semantics. |
| Physical source resolution | `OwnedSources::resolve_with_reader` checks envelope vs envelope_path exclusivity, memoizes repeated reads within one operation, resolves envelope plus player/transfers/GDIA, merges rows, and rejects empty/unresolved/missing-fingerprint sources (`product.rs:80-187`). | Preserve source bytes/hash provenance, fresh resolution for a new operation, deduplication/merge rules, and fail-closed rows. |
| Roll/source compatibility | Exact owned source requires Imported; Imported without exact owned candidate fails (`product.rs:543-558`). | Keep Owned×Imported and Hypothetical×Nominal boundary; no nominal fallback and no implicit mixed-source crafting semantics. Archive rows keep `CandidateSourceMode` plus provenance (`archive.rs:1711-1728`). |
| Policy | Product compiles inline policy, optional subsystem selector, and baseline (`product.rs:559-564`); output preserves supplied or serialized policy (`product.rs:1075-1080,1110`). | Preserve baseline-anchored locks, allowed/frozen domains, change budgets, and composition. Do not replace explicit GUI constraints with API unrestricted defaults. |
| Baseline and inspection | Builds session and candidate evaluation, rejects missing main action, evaluates baseline, and constructs inspections before search (`product.rs:596-603,682-735`). | Preserve unsupported-baseline fail-closed behavior, source freshness/roll identity, selected action validation, and all inspection metrics/confidence/provenance. |
| Operation ownership | Sync and async entrypoints use shared `busy.compare_exchange`; sync clears after return; async moves shared busy into worker and clears after `run_product` (`product.rs:452-497`). | Keep single-operation ownership and release on success, returned error, cancellation, and panic/unwind. Current manual clearing is vulnerable if a panic bypasses `store(false)`; M51 explicitly calls out RAII/unwind safety. |
| Outcome | `ProductImproveResult` permits status plus independently mutable front/file/alternatives (`product.rs:402-416`). Completed return owns exportable `ImprovementFile`; three cancellation sites return baseline, empty recommendations, and no file (`product.rs:915-935,953-974,1047-1068,1070-1185`). | Encode Completed with the complete exportable front and Canceled with only verified baseline/diagnostics. A timeout currently maps through the same Canceled status (`product.rs:519,906,942,1047`): preserve current behavior unless a separate timeout result is authorized. Do not export partial recommendations. |
| Consumers | CLI checks `result.status` before output (`gd-cli/src/main.rs:6257-6294`); GUI stores operation handle/result and checks status (`gd-gui/src/main.rs:598-601,2141`). | Update consumers atomically with any result-enum redesign. Keep request snapshot/metadata attached to the running GUI operation; do not reconstruct it from mutable controls on completion. |

## Evidence limits and disposition

No live-game or external source was consulted. Quest reward completion, toggle activation, and actual proc uptime remain unconfirmed at the per-character/mechanic level described above. Existing approximation labels are not calibration evidence. Archive target persistence is partial rather than absent; owned/hypothetical mode is explicit per archive row. M51's current scope permits restructuring these responsibilities while preserving the listed semantics; it does not authorize resolving the game-rule questions.
