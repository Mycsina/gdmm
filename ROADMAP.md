# gdmm roadmap

This file contains current product direction. Historical iteration plans and
raw study outputs are not the roadmap.

## North star

A trustworthy application loads a real or manually edited Grim Dawn build,
finds improvements under explicit constraints, and explains the accepted changes.
Grim Dawn is the only supported game.

## Current restructuring

M53 is complete at `tasks/M53-GUIDED-CHARACTER-WORKSPACE.md`. The native
Character → Allowed changes → Search → Compare journey, visual refinement,
recommendation decision facts, conservative trust and explicit picker lifecycle
are integrated. Bounded quality checks exposed and fixed change-budget allocation
and same-cell strict-improvement admission failures. The full release gate passed
674 cases on 2026-11-10; three Python cases pass. Native 900×760 and 1280×820
layouts were inspected. This does not establish full-game search adequacy,
positive recommendation acceptance or missing mechanics calibration.

M52 is complete at `tasks/M52-SAVE-POINT-BUDGETS.md`: save-derived point
ceilings survive validation, search, persistence and UI counters. The existing
GD wiki records current findings and remaining proof obligations.

M51 is complete at `tasks/M51-CONSTRAINED-IMPROVEMENT-RESTRUCTURE.md`.
Its three Luna 6 High audits cover behavioral tests, implicit state machines,
and assumptions without confirmation. The shared improvement boundary separates
request resolution, constraints, operation ownership, inspection, and outcomes.
CLI and GUI compose the same completed/canceled result contract.
The owner-directed business-test reduction and evidence-to-wiki consolidation
are complete. Remaining GUI lifecycle and semantic findings stay named in the
wiki; this checkpoint does not claim they are all implemented or resolved.

M51 preserves game mechanics and the existing search strategy. M49 remains the
source of unresolved game-rule and product-acceptance work. The existing
[GD wiki](../knowledge/10-open-questions.md) records the corrected audit findings
and the questions that still require semantic evidence.

## Next iteration: correctness before wider product claims

M49 is ACTIVE at `tasks/M49-PRODUCT-CORRECTNESS-PLAN.md`, authorized 2026-10-03.
Contract verification and implementation preflights are underway. Its packages address imported character fidelity,
selected-action/charged streams, classified exact-owned inventory, pet progression
and bonus scope, GUI coherence/recovery, faithful public-build intake, and current
end-to-end acceptance. Search changes follow a proved reachability/admission
defect on corrected inputs rather than M48's no-improvement outcomes alone.

The first product remains improving an existing or manually edited character
under visible constraints. Keep the shared damage–selected-survival frontier,
existing native GUI, and current search machinery. Broader discovery exposure
and optimizer replacements are outside this iteration. See
[the GD wiki](../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) for measured problems and named unknowns.

## Current implementation

The hybrid constraint kernel is the production feasibility boundary. It emits
ordinary canonical `Build` values, after which centralized legality, policy,
requirements, constraint, set-parity, evaluator, confidence, and archive gates
remain authoritative.

`improve` starts from one feasible baseline and runs five fixed preferences:
damage endpoint, damage-lean, balanced, survival-lean, and survival endpoint.
It pools validated candidates in one nondominated front over practical DPS and
selected-encounter survival. The selected encounter and survival floors are
explicit inputs, and the six modeled scenarios remain diagnostics. The full
front and portfolio metadata are persisted; the terminal view presents the
damage, balanced-knee, and survival choices. `--single-objective` preserves
the bounded legacy route. This remains a bounded heuristic, so global basin
adequacy is still evidence debt `IMPROVE-TOPOLOGY-001` with status
`OPEN / RESOURCE-LIMITED`.

`discover` runs a fixed multi-start skeleton portfolio with local uniform LNS
below each start and pools results through the discover-owned archive. The
accepted claim is `PORTFOLIO-SUFFICIENT` at the tested objective and archive
level. It is bounded production evidence, not a global-optimality claim.

EvaluationSession provides one loaded runtime, baseline/current builds, policy,
target and execution context, typed mutation/invalidation, caches, named
comparisons, and delegated improve/discover operations. Workflow commands
compose this contract. `optimize` is specialized for imported-build search
with four explicit scopes: addons; addons plus attributes; addons plus
attributes plus Ring1/Ring2/Medal gear; or addons plus attributes plus
devotions with all gear fixed. Scope 1 is the default. `explain` remains a
pure diagnostic. Imported-roll improvement requires a complete exact-owned
source and candidate-local roll identity. The bounded owned acceptance retained
no alternative, so changed-candidate replay remains unproved by that run.

The M46 follow-up to the manual editor closes a base-item level-requirement gap in
central legality. Scope and proof obligations are indexed in
`tasks/M46-BASE-ITEM-LEVEL-LEGALITY.md`.

M44's editor and M48's failed paper-doll layout are historical. M53 replaces
the default with compact equipment tiles and a responsive guided workbench.
Native inspection covers compact 900×760 and expanded 1280×820 layouts,
compatible picker context, closing and typed change limits. Exact legacy
viewport sizes, positive alternatives, transitions among distinct alternatives,
all layer hovers and changed exact-owned replay remain unverified. Current
limits are in [the GD wiki](../knowledge/09-gdmm-architecture.md#guided-workbench-and-trustquality-follow-up-2026-11-10).

## Confidence admission

Discover archive entries persist the evaluator confidence report. Absolute
`unsupported` entries are rejected before pooled replay. Approximate entries
remain eligible with component reasons. Schema 2 checkpoint and entry
identities include confidence, and resumed operations enforce the same
fail-closed checks as fresh operations. Local `top_n=1` remains a coverage
limit.

M32 evidence restored the 11 retained M27 finalists through the canonical
build-spec inverse and verified canonical round-trip plus historical hash
parity. The accepted diagnostic used the current configured target (zero
resistances, DA 3000, armor 4000, absorption 100, freeze-ineligible, single
target, radius 6) under practical and relaxed execution. All 11 were
approximate and none unsupported. The historical M27 `boss` target is retained
as source context only; its literal absorption `0.7` is not normalized, so this
is not an exact replay of the historical target.

M32 changes confidence, persistence, and evidence handling only. Its semantic
disposition is `CONFIDENCE`, `PERSISTENCE`, and `EVIDENCE`; it does not change
evaluator formulas, numeric ranking, legality, policy, search strategy, or
archive dominance.

M33 added the dedicated v11 Ascended gear field across legality, policy,
evaluation, persistence, search preservation, session mutation, and CLI views.
Static survival now consumes modeled static-proc healing, chance-gated ADCTH on
permanent grants retains source pairing, and equal survival vectors use DPS as
their last tie-break. These semantic changes use evaluator version `v11`.
Ordinary search does not generate Ascended bonuses, and the unverified
transfer-stash second two-handed field remains fail-closed metadata.
No current Steam Cloud save has equipped Ascended, so raw owner live-save E2E
is unavailable and no live calibration is claimed.

M35 completed the baseline-relative damage/survival product route. It changes
ranking, search coverage, persistence, and interaction plumbing while keeping
evaluator formulas and semantic identity `v11` unchanged. The focused gates
passed with gd-search groups of 3, 4, 8, and 21 tests, gd-session 16 tests,
gd-cli 148 passed with 1 ignored, workspace check/format/diff checks, and
Clippy with only pre-existing warnings. Imported-roll portfolio improve and
global-optimality claims remain out of scope.

The earlier target absorption correction remains current: named target presets
and survival scenarios use percentage points. The M32 diagnostic keeps the
historical M27 target's literal `0.7` as source context.

M37 GUI v1 superseded the earlier UI non-goal and selects native Rust
`eframe`/`egui` with `egui_plot` and `rfd` for the first baseline-relative
improve workflow. The GUI must compose the
existing session/search/evaluator contracts and keep assumptions, provenance,
confidence, and bounded-search language visible. The implementation is
integrated through `aac53ec`, including the native `gd-gui`, shared `gd-app`
product boundary, and background model-load/save-import workers. The old
synchronous import callback was reproduced at 27.6 seconds with a warm cache;
the fix keeps egui responsive, preserves the entered paths and main skill, and
shows progress or errors.

M37 engineering proof is complete: the pre-fix fast workspace nextest run
reported 1,257 passed and 68 skipped; workspace format/check and doc gates
passed, with strict Clippy limited to pre-existing `gd-model` diagnostics.
Post-fix targeted checks report 12 `gd-gui` tests and 10 `gd-app` tests passed,
plus format, check, Clippy, and diff checks. Live launch and path-entry
evidence is retained in [the GD wiki](../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48); its raw report is in
`target/m37-gui-acceptance-20260915/acceptance-report.md`. Full interactive
import-to-plot acceptance is still pending because the macOS console was
locked during the final interaction pass; no additional code blocker is known.
Do not mark M37 complete until that retest succeeds with the console unlocked.

M38 GUI redesign is integrated after direct user review. The first live M37
screenshot established that the vertically stacked developer form is not a
usable product surface. M38 retains native `eframe`/`egui`, `egui_plot`, `rfd`,
and the shared `gd-app` operation boundary. It introduces a
Configuration/Search/Results information architecture, local persistence for
path/preferences only, responsive split search and result workspaces, a typed
per-slot/per-part allowed-change matrix over the existing canonical selectors,
and a clearer recommendation/inspection hierarchy. The scope and gates
are in `tasks/M38-GUI-REDESIGN.md`.

M38 changed `INTERACTION` and local GUI `PERSISTENCE` only. Evaluator numbers,
legality, policy meaning, ranking, search coverage, build/front/checkpoint
formats, and evaluator identity remain fixed. M37's engineering and live-launch
evidence remain valid history. Unlocked full-workflow acceptance is still
pending on M38; it is not claimed from the first form.

The player-facing M38 requirements are implemented: save-derived allocated
skill selection with verified game icons; aggregation explanations; grammar-
backed selector and item-lock completion; a clearly explained Relic completion
bonus; player-language scope/freshness; bounded-search copy in Results; and
actionable explanations for unsupported effects. The scope summary says the
search may change the build and omits editable/frozen equipment-cell counts.
Icon research and installed-archive implementation are recorded in
[the GD wiki](../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48); no game artwork is bundled.

The 2026-09-20 current-save blocker report is preserved at
[the GD wiki](../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149). M43 corrected the separate Waist
Armor/Jewelry table-family rule. M45 then classified prefixunique records from
the installed prefix-table graph; the exact current save imports both unique
Ring prefixes without unresolved paths, and the nominal build passes
centralized legality. This resolves exact-save import/legality acceptance only;
M38's remaining GUI viewport, distinct-alternative, hover, and exact-owned
inventory acceptance stays separate. See [the GD wiki](../knowledge/02-data-formats.md#item-applicability-corrections-steam-build-24825149).

M38 status is `IMPLEMENTED / ACCEPTANCE-PENDING`. Final engineering gates
passed: workspace release nextest reported 1,320 passed and 69 skipped; the
focused integration run reported 656 passed and 52 skipped; focused
GUI/application gates reported 53 GUI and 27 application tests before merge.
Workspace release check, formatting, documentation, and Clippy passed, and code
reviews approved the integrated changes. The release GUI builds and launches,
but live interaction could not be completed because `@oai/sky` Computer Use
requires `NODE_REPL_TRUSTED_SERVICES`, unavailable in the current environment.
See [the GD wiki](../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48) for details.

## Current data identity

The installed game is now Steam build `25813250`, as recorded by M51.
The retained registry and archetype fixtures use build `24825149` with fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
Their acceptance does not transfer to the new installation without review.
M31 found only typed data,
historical-fixture, and mutable-input drift; it found no evaluator or search
semantic regression. The current Arcane Missile path is
`records/skills/playerclass05/arcanemissile.dbr`.

## Next work and evidence debt

1. Exercise a supported real build with an independently justified improvement,
   then verify positive recommendation selection, inspection and changed-build
   replay under explicit source and change constraints. Do not weaken feasibility
   to turn the current infeasible Dense Fur witness into acceptance.
2. Extend the bounded quality proofs to representative real constrained searches
   with affordable budgets and independently established alternatives. Retain
   exact-owned provenance and distinguish unknown availability from purchases.
3. Resolve unsupported mechanic families blocking real builds, including the
   inspected Thermite Mine path, through the existing semantic review process.
4. Complete live display calibration and the outstanding exact three-state
   sheet capture. Existing wiki findings do not supply missing runtime values.
5. Finish unreached small-window and positive-result UI checks, and measure
   release cancellation behavior. Continue M49's remaining fidelity work without
   treating M53's visual redesign as mechanics validation.

Owner tooltip and roll captures are absent. Do not infer their values from
installed data or synthetic captures. These evidence gaps do not block
unrelated session or discover work.

## Explicit non-goals

Do not begin adaptive ALNS/UCB research, GA search, macro or hierarchical
improve, broad mechanics sweeps, general CP-SAT, full survival encounter
simulation, save writing, or discovery UI. M37 established, and M38 refines,
the narrow baseline-improve GUI; neither authorizes a discovery interface.

## Stable control-plane documents

- `STATE.md` is the current cockpit and evidence disposition.
- `SYSTEM.md` is stable architecture and ownership.
- `docs/INVARIANTS.md` is the invariant contract.
- `docs/EPISTEMIC_PROTOCOL.md` defines wiki consolidation and claim supersession.
- `TESTING.md` defines accepted gates and profile rules.
