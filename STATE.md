# gdmm current state

This file is the current project cockpit. It records the implementation
contracts and evidence limits that must survive cleanup of iteration history.
Historical study detail is disposable after the accepted facts below are
preserved in current fixtures and reports.

## Active checkpoint — M51 constrained improvement restructuring

The owner confirmed that Grim Dawn is the only supported game. The primary
product searches for improvements to an existing or edited build under explicit
constraints. The active task is
[`M51`](tasks/M51-CONSTRAINED-IMPROVEMENT-RESTRUCTURE.md).

Three Luna 6 High audits cover behavioral tests, implicit state machines, and
unconfirmed assumptions. The shared application workflow now separates requests,
physical sources, policy, inspections, operation ownership, and completed/canceled
outcomes. CLI and GUI use the same result contract. Findings and dispositions are
indexed in [`the M51 audit`](evidence/m51/restructuring-audit.md).

Focused gates passed: application 33, GUI 51, CLI allowed-change cases 2, CLI
empty-front artifact case 1, GDIA adapter 3, and GrimTools adapter 13. The full
release gate ran 1,275 tests: 1,272 passed, 3 failed, and 2 were skipped. Two
failures are stale data-identity inputs. The third is an unseeded sampled-pool
search with no proved feasibility witness. Exact results are in
[`M51 verification`](evidence/m51/verification.md). No game-mechanic calibration
follows from these checks. Evaluator identity remains v14.

The installed game is now Steam build `25813250`. Its archive hash differs from
the October 9 gate, while the retained registry and capture fixtures still name
`24825149`. Historical identity and acceptance paragraphs below describe their
recorded checkpoints. M51 does not repin those fixtures or resolve M49's remaining
confidence, progression, activation, or live-game questions.

## Product route

The production pipeline is:

```text
installed data -> typed model -> ordinary Build -> legality/policy gates
  -> evaluator and confidence report -> search/archive admission -> CLI/session view
```

The feasibility boundary is the hybrid constraint kernel. It produces ordinary
canonical `Build` values. Central legality, policy, requirements, constraint,
set-parity, and archive gates remain authoritative; search strategies do not
redefine them.

`improve` starts from one feasible baseline and runs a fixed five-preference
portfolio:

```text
feasible baseline -> damage / damage-lean / balanced / survival-lean /
survival endpoint -> shared nondominated front
```

The product axes are practical DPS and selected-encounter survival. Encounter
selection and survival floors are explicit inputs; the six modeled scenarios
remain diagnostics. The complete front and portfolio metadata are persisted,
while the terminal view presents the damage, balanced-knee, and survival
choices, deduplicating identical builds. `--single-objective` preserves the
bounded legacy route. Portfolio search is a bounded heuristic and does not
claim a global optimum.

`discover` uses the multi-start skeleton portfolio with local uniform LNS below
each accepted start, then pooled comparison and archive admission. Discover is
`PORTFOLIO-SUFFICIENT` at the tested objective and archive level. This is a
bounded production claim; it does not claim global optimality or globally
adequate LNS.

The EvaluationSession owns one loaded runtime, baseline/current builds,
BuildPolicy, target/execution context, typed revisions and invalidation,
caches, named comparisons, and delegated improve/discover operations. Workflow
CLI commands are views and presets over those shared semantics. `optimize`
is a specialized imported-build operation with four explicit scopes: addons;
addons plus attributes; addons plus attributes plus Ring1/Ring2/Medal gear; or
addons plus attributes plus devotions with all gear fixed. Scope 1 is the
default. `explain` remains a diagnostic.
Imported static evaluation and named comparisons are supported. Exact-owned
Imported improve is supported when a complete physical source resolves and
candidate-local provenance and roll identity remain intact through search,
evaluation, and archive. Without exact-owned provenance, Imported improve
fails closed before search with an ordinary error. Neither route falls back to
nominal rolls. The latest copied-save run completed with no improvement. See
[C-owned acceptance](evidence/m49/C-owned.md). This status supersedes the M36
statement below. That entry remains historical.

## Current confidence and persistence contract

Production discover archive entries carry the shared evaluator confidence
report. Absolute `unsupported` entries are rejected before pooled replay;
approximate entries remain eligible and retain component reasons. Checkpoints
and entry identities use schema 2 and include the report, so fresh and resumed
operations use the same fail-closed admission contract. Local `top_n=1` still
limits coverage: admission cannot recover a trusted candidate discarded before
pooled replay.

M32 trust evidence restored all 11 retained M27 finalists through the canonical
build-spec inverse and verified canonical round-trip and historical hash parity.
The current configured target was zero resistances, DA 3000, armor 4000,
absorption 100, freeze-ineligible, single target, radius 6, with practical and
relaxed execution. All 11 were approximate and none unsupported. The retained
M27 `boss` target is recorded as historical source context only: its embedded
absorption `0.7` is not normalized and the diagnostic is not an exact replay of
that historical target.

This M32 change affects `CONFIDENCE`, `PERSISTENCE`, and `EVIDENCE` only. It does
not change evaluator formulas, numeric ranking, legality, policy, search
strategy, or archive dominance.

M33 completed the dedicated GDX3 Ascended gear path and repaired survival
sustain consistency. Canonical builds now retain, validate, evaluate, hash,
freeze, compare, serialize, explain, and preserve the one Ascended record in
v11 character saves. Ordinary search does not invent Ascended bonuses. The
unverified transfer-stash second two-handed field remains physical metadata and
fails closed at the evaluation boundary. Static survival now consumes the full
target-specific evaluator leech result, including modeled static procs, and
equal survival vectors use DPS as their final tie-break. Permanent granted
passives now retain chance-gated ADCTH source pairing. These `EVALUATION` and
`RANKING` changes bump `EVALUATOR_SEMANTIC_VERSION` to `v11`.
No current Steam Cloud save has equipped Ascended, so raw owner live-save E2E
is unavailable and no live calibration is claimed.

M34 completed the safe product trim. The obsolete v1 full-database pool,
unreferenced prototype package, helper binaries, and helper script were removed
after reachability checks; the fuzz corpus was already test-only. This removed
10,602 lines without changing production semantics, evaluator identity, or
evidence history. The trim task records the completed gates and handoff.

M35 completed the baseline-relative damage/survival product route. It adds the
five-chain portfolio, selected-encounter survival configuration, explicit
baseline-relative DPS floors, shared nondominated admission, and persisted
portfolio diagnostics. It changes `RANKING`, `SEARCH_COVERAGE`, `PERSISTENCE`,
and `INTERACTION` behavior while preserving evaluator formulas and semantic
identity `v11`. The focused gates passed with gd-search groups of 3, 4, 8, and
21 tests, gd-session 16 tests, and gd-cli 148 passed with 1 ignored; workspace
check, format, and diff checks passed, and Clippy reported only pre-existing
warnings. The M35 task records the exact handoff and limitations.

M36 completed the generalized Ascended and physical-gear source and policy
route. Hypothetical searches enumerate legal Ascended tiers, while owned
searches retain exact physical rows, roll seeds, rerolls, source identity, and
duplicate-copy provenance through search, archive, session, improve, and save
boundaries. Composable per-part and per-slot selectors are persisted as
canonical selector metadata. Generic imported-roll improve without an exact
owned source remains a typed unsupported operation.

The integrated checkpoint is `2b588c3`. Final focused proof on the integrated
tree passed the two imported-improve deferral tests, roll-overlay
metadata/new-slot coverage, owned no-roll save/replay, hypothetical Ascended
three-tier legality, diverse owned duplicate provenance round-trip, and the
legacy nominal improve digest. `cargo check --workspace --release`, format,
and diff checks passed. No live-data run or global-optimality claim is made.

The prior target absorption correction remains part of the semantic history:
named target presets and survival scenarios use percentage points. The M32
diagnostic records the historical M27 target's literal `0.7` without
normalizing it.

M37 produced the first integrated native GUI. The GUI imports a character and
owned inventory sources, exposes encounter assumptions and locks/allowed
changes, runs baseline-relative improve, plots practical damage against
selected-encounter survival, and shows
burst/recovery/required-change/confidence details. Native Rust
`eframe`/`egui` with `egui_plot` and `rfd` remains the technology decision,
with the shared `gd-app` adapter owning typed model/import/product seams. This
supersedes the prior UI non-goal in `ROADMAP.md`; it does not authorize
discovery UI, save-file writing, or semantic duplication.

The implementation is integrated through `aac53ec` and the cumulative M37
GUI/application history: `993f68e` (shared application layer), `2de9e7a`
(product identity and cancellation), `6642f97` (native GUI), `6548299`
(context/provenance), `e4567c8` (selector freeze policy), `d67d426`
(immutable requests and plot selection), and `aac53ec` (responsive model
loading and character import). The final import fix moves both expensive
model loading and save/build parsing off the egui thread, polls completion,
keeps entered paths and main-skill text, and shows progress or errors in the
import panel. Direct reproduction of the old path took 27.6 seconds with a
warm cache, which explains the unchanged live form while the synchronous
callback was blocked.

M37 engineering gates passed: before the import fix,
`cargo nextest run --release --profile fast --workspace --all-targets`
reported 1,257 passed and 68 skipped; format, workspace check, focused tests,
and doc tests passed. Strict workspace Clippy remains blocked only by
pre-existing `gd-model` type-complexity diagnostics; GUI Clippy exits
successfully with existing style warnings. After `aac53ec`, `gd-gui` tests
reported 12 passed, `gd-app` tests reported 10 passed, targeted format/check
and diff checks passed, and GUI Clippy still had no errors.

Live launch evidence shows the native window and responsive path entry. Full
interactive import, improve, plot, inspection, and save acceptance remains
pending because the macOS console was locked, preventing reliable final
control interaction after the responsive-import fix. This is the only current
interactive acceptance limitation; the prior synchronous import defect is
fixed in code. The tracked evidence report is `evidence/m37/gui-v1.md`. Its
raw report and screenshots are retained at
`target/m37-gui-acceptance-20260915/acceptance-report.md`; generated target
artifacts are not part of the control-plane commit.

M38 GUI redesign is integrated after the user's direct product review. The
first live screenshot showed that M37's single vertically stacked form is not an
acceptable product interface: setup, constraints, execution, results, and raw
diagnostics compete in one window; labels do not consistently precede
controls; and filesystem paths are not retained. M38 keeps native
`eframe`/`egui` and the shared `gd-app` semantic boundary, but reorganizes the
workflow into Configuration, Search, and Results tabs. It adds local
version-tolerant persistence for path/preferences only, responsive search and
result panes, a typed per-slot/per-part allowed-change matrix over the existing
canonical selectors, and a clearer comparison/inspection hierarchy. Raw
selectors remain an advanced control. Its task brief is
`tasks/M38-GUI-REDESIGN.md`.

M38 was restricted to `INTERACTION` and local GUI `PERSISTENCE`. It did not
authorize evaluator, model, legality, policy, ranking, search-coverage,
build/front/checkpoint schema, or semantic identity changes. M37's engineering
evidence and acceptance limitation remain historical inputs; they must not be
rewritten or discarded. The 2026-09-26 supported-save run passed the import to
alternative-inspection and save path. M38 remains acceptance-pending for the
unreached 960x640 viewport and transitions among distinct alternatives.

M38 implements the player-facing acceptance: main skills are selected from
the imported character's allocated attacks with verified installed-game icons;
aggregation choices have explanations; selectors and item locks have
completion; the Relic completion bonus is explained; scope and freshness are
plainly stated; bounded-search language is in Results; and unsupported-effect
errors name the affected effect in player language. The scope summary says that
the search may change the build and does not show editable/frozen equipment-cell
counts. Icon mapping and runtime implementation evidence are recorded in
`evidence/m38/skill-icons.md`; no game artwork is bundled.

M43 corrected the ordinary Waist rule by allowing Armor + Jewelry table
families; see `tasks/M43-WAIST-AFFIX-FAMILIES.md` and
`evidence/m43/waist-affix-families.md`. M45 classifies source-linked
`prefixunique` LootRandomizer leaves as prefixes and derives polarity from
their parent table path. The exact current save now imports both unique Ring
prefixes and its nominal build passes centralized legality. Exact-owned
inventory acceptance remains separate. See `tasks/M45-PREFIXUNIQUE-AFFIX-IMPORT.md`
and `evidence/m45/prefixunique-affixes.md`.

The M46 follow-up to the manual editor also exposed a central legality gap: base gear
level requirements are filtered by search but absent from `BuildValidator`.
The follow-up is indexed at `tasks/M46-BASE-ITEM-LEVEL-LEGALITY.md`; its
implementation and focused evidence are recorded at
`evidence/m46/base-item-level-legality.md`.

M44's manual Build editor is integrated locally, and its engineering checks and
code review passed. Status remains `IMPLEMENTED / LIVE-ACCEPTANCE-PENDING`:
live acceptance failed on the original full-width equipment layout, then that
layout was superseded by the paper-doll revision. The redesigned editor has not
been visually accepted: Sky timed out despite the app being launched and listed
while the desktop was open. Acceptance at 1225x768, 960x768, and 960x640 remains
open; no claim of accepted visual quality is made. The old-layout failure and
redesigned-layout timeout are recorded separately in
`evidence/m44/live-acceptance-2026-09-27.md`. M45 repaired exact-current-save
prefix import, and M46 added base-item level checks to centralized legality;
neither closes M44's remaining GUI acceptance.

The integrated player-facing implementation is on `main` through `2f0fb9b`,
`2d48011`, and `b2f6269`, with implementation follow-ups `4dc2c9b`, `70e50d2`,
`2026a47`, and `ea023de`. Final engineering gates passed: workspace release
nextest reported 1,320 passed and 69 skipped; the focused integration run
reported 656 passed and 52 skipped; focused GUI/application gates reported 53
GUI and 27 application tests before merge. Workspace release check, formatting,
documentation, and Clippy passed. Code reviews approved the integrated code.

M38 status is `IMPLEMENTED / ACCEPTANCE-PENDING`. The 2026-09-26 run on the
supported Sorcerer fixture imported Canister Bomb and retained one real
alternative in each of two runs. Plot/table/recommendation selection,
comparison/inspection, old/new Head hovers, complete-front and selected-build
JSON saves, and path/preference restart persistence passed. Search/Results
stacked and scrolled at 961x769; exact 960x640 and transitions among distinct
alternatives remain untested. Exact-current-save import/legality and
exact-owned inventory remain separate blockers. See `evidence/m42/gui-acceptance.md`.

The M38 Results review also exposed raw record paths in required-change rows.
M41 implements localized names and hover previews for base gear, affixes,
Ascended bonuses, components, augments, and Relic completion bonuses. Base-item
previews include the matching baseline or candidate slot layers. This is
`INTERACTION`/`EVIDENCE` only and leaves evaluator, policy, ranking, search, and
persistence semantics unchanged. The 2026-09-26 run verified old and new base
Head previews, including attached component and augment, so that narrow live
path is accepted. Other item-layer hover paths and narrow-window wrapping
remain pending; M41's full live acceptance is not claimed. See
`tasks/M41-RESULT-ITEM-PREVIEWS.md` and `evidence/m41/item-delta-previews.md`.

The product candidate-budget accounting correction is integrated at `d892e32`
(preceded by baseline-only inspection copy at `e0b465b`). The 128 setting is a
soft target for complete-build candidate evaluations; atomic work can overshoot.
`accounting_version: 2` separates these candidate counts from categorized full
evaluator requests; the legacy per-chain `evals` is outcome work. M42 observed
GUI 138 search candidates / 422 full requests. The initial CLI invocation
omitted `--only`, so it used broader unscoped gear-beam/farmability/rotation
behavior and is not a valid GUI parity reference; it recorded 96 / 4,523.
With the GUI's explicit selectors, CLI replay matched 138 candidate
evaluations, 422 total full requests, 41 allocator probes, and per-chain work
counts. Two exact-selector CLI repeats retained different candidate hashes
despite the same seed and work, an observed reproducibility limit under the
wall-time search. Hash equality is not required as a parity condition here;
these results do not support a backend defect claim. See `tasks/M42-GUI-ACCEPTANCE.md`
and `evidence/m42/gui-acceptance.md`.

## Parallel performance work

M39 is active by owner direction at `tasks/M39-COHESION-PERFORMANCE.md`.
It starts with measured signature allocation improvements, then profiles search before broader preparation and SIMD work.
Owner redirection requires current-main versus candidate SEARCH measurements, not standalone build evaluation.
Confidence support work is parked outside M39. This supersedes the requirement to unblock default portfolio confidence before performance work.
The owner separately authorized M40 to correct the practical zero-swing filler
confidence case. It remains an independent `CONFIDENCE`, `INTERACTION`,
`SEARCH_COVERAGE`, `PERSISTENCE`, and `EVIDENCE` task at
`tasks/M40-ZERO-SWING-CONFIDENCE.md`. M39 scope and evidence are unchanged.
M40 was implemented on an isolated branch with focused confidence, rotation,
search, checkpoint, and three-save nominal improve evidence. The known-zero
grant clears the prior unsupported baseline gate; positive swings remain
approximate, and missing filler outcomes remain unsupported. Numeric evaluator
fixtures were not repinned; semantic identity is v12. Exact-owned improve
remains unverified because the available physical inventory has unresolved
rows. Implementation commit `eda5e04` is integrated on current `main`. See
`evidence/m40/zero-swing-confidence.md` for its focused proof and a later GUI
smoke that does not directly inspect WPS outcome classification.
The full-input `improve --single-objective` pilot reached the search route but failed in both versions with the same change-cost error.
Four failed pilots produced no usable front or work counters. No search speedup or default GUI/portfolio gain is established.
Historical failed-improve evidence: `evidence/m39/search-comparison.md`.
Owner review then authorized an existing restricted fixture for search-engine evidence only, with no semantic gate bypass or fixture changes.
The budget-8 pilot's 3,038-evaluation outcome counter did not indicate engine overshoot: the engine counter was 10, and neither version reached an ALNS iteration.
The corrected comparison used requested budget 128 on the unchanged fixture and reached actual search: 41 ALNS iterations in both versions, with matching work counters, results, hashes, archive points, and provenance.
Twelve alternating pairs measured medians 71.195 ms (main) and 70.902 ms (candidate); the 0.4% median difference is small relative to run variation.
Current evidence: `evidence/m39/completed-search-comparison.md`, which supersedes `evidence/m39/fixed-search-budget-pilot.md` as the current measurement.
No search speedup is established. The signature optimization stays unmerged pending a representative completed-workload profile.
Its scope is `SEARCH_PERF EVIDENCE`. M38 remains the independent GUI task.
The phase-3 prepared gear-bonus snapshot is implemented and committed at `13ba0db`; evidence at `79f0fb7`.
The owner-accepted 15-second improve workload completed 12 ABBA blocks (24 fresh runs) with
byte-identical fronts; wall medians fell from 11.28/11.39 s (before, signature-only/main) to
8.14 s (after). The restricted fixture shows identical deterministic work/results in both trees
but a small warm-run wall regression (~0.069 → 0.100 s), which is unresolved evidence and the
reason the patch is not merged. Focused gates: 202 evaluator lib tests, 2 integration,
28 rotation/survival, 18 session, format clean. Current evidence:
`evidence/m39/prepared-gear-bonus-snapshot.md`. No product/GUI gain claim is made.
The v2 review fixes resolve that report's fixture regression: fixture budget-128 medians
0.0659 s corrected versus 0.0997 s original-prepared (0.0689 s main) with identical
deterministic work in all 24 runs, and real-search medians 7.940 s corrected versus
11.095 s main and 11.215 s signature-only with byte-identical fronts.
Work-accounting correction: the CLI's 42 baseline evaluation requests are not total search
work; only the restricted fixture provides fixed-work parity. One corrected-real-search batch
used a stale binary from an example-only rebuild and is marked invalid in the evidence.
Current v3 evidence: `evidence/m39/prepared-gear-bonus-snapshot-v2.md`
(v3 section; v2/v1 retained below in the same file).

### Owner-approved GUI policy correction

M39 performance and comment work merged through `39192f6`.
The owner then approved `POLICY + INTERACTION` scope for two shared-app selector defects.
The initial implementation was `7bd479d`. Independent review found remaining alias and broad-selector lock defects; correction `c044e4d` is integrated into `main` through merge `95eae19`.
Granular policies now retain omitted-domain baseline freezes and distinguish an omitted base from an explicit whole-slot lock.
Compiler `Frozen` semantics, evaluator identity `v11`, search algorithms, and persisted schemas remain unchanged.
Policy-constrained candidate reachability changes as intended. No performance or live GUI acceptance claim follows.
The initial correction passed serial gates: app 15 tests, model policy 75 tests, CLI policy 9 tests, and CLI selector groups of 10 and 4 tests.
The final correction passed app 21 tests, model policy 75 tests, and overlapping CLI groups of 9, 10, and 4 tests; format, diff, and focused release Clippy checks passed with existing warnings.
The M39 brief records the failing-before/passing-after evidence and exact scope.
M38 GUI wiring and live acceptance remain separate.
It preserves case-insensitive explicit restrictions, rejects unknown or differing duplicate slot aliases, and fixes configured-class ordering for mastery pins.
CLI composition remains unchanged. Its granular base overwrite is a separate disclosed issue in the M39 brief.
Speed acceptance applies to M39 performance changes, not this policy correction. The policy correction is integrated; live GUI acceptance remains separate.

## Installed data identity

The operational identity is Steam build `24825149` with data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`. Active
registry and archetype fixtures use this identity. Old capture corpora, old
registry pins, and incompatible operational paths are removed.

M31 typed the earlier failures as `DataIdentityDrift`,
`HistoricalFixtureIdentityMismatch`, or `MutableFixtureDrift`. No parser,
model, evaluator, ranking, legality, policy, confidence, or search semantic
regression was found, and no evaluator number was attributed to build 248. The
Arcane Missile path is
`records/skills/playerclass05/arcanemissile.dbr`; current selection includes
that row and its 3/3 start gates pass.

## Evidence limits and next work

M49 remains ACTIVE under `tasks/M49-PRODUCT-CORRECTNESS-PLAN.md`. A/C1, B1,
C2, and E are integrated. E uses evaluator identity v14 and marks pet
bio-level and expected active-count uncertainty as unsupported. F is integrated
with partial release-runtime acceptance. B2 charged streams, D pet progression
and counts, and G faithful public-build intake remain open.

The copied CCarlos owned-improve run completed under evaluator identity v14.
Its release binary SHA-256 begins `d524e17f`. The run made 107 candidate
evaluations against a soft target of 100, recorded 325 full evaluator requests,
and found no alternatives. The front retained only the baseline, so this run
proves neither candidate replay nor raw UID/seed decoding or calibrated damage.
See [`C-owned.md`](evidence/m49/C-owned.md) for the full binary, source, output,
and copied-input hashes.

F passed 59 GUI tests before M50 removed ten GUI tests; the post-cut GUI suite
passed 49/49. The release build and package passed. The release GUI loaded the
copied CCarlos save and inspected its baseline, but found no alternatives.
Alternative inspection, three target viewport sizes, and missing/corrupt-save
recovery remain unverified. The evidence records an earlier default-app launch
that wrote owner settings; no restore was attempted. See
[`F-gui.md`](evidence/m49/F-gui.md) and [`test-trim-batch-1.md`](evidence/m50/test-trim-batch-1.md).

The M50 pivot has integrated 86 test removals. Eleven focused backend checks
passed on source `24270a1`. The previously recorded post-trim workspace gate
ran against source `18e0117` and failed fast; its historical counts remain in
the M50 batch manifest. The first full release-profile workspace gate
completed on source `7897477137c41b4370f36ff1f9f6a4a22f70f81c`: 1,272 tests
ran, 1,255 passed, 17 failed, and 2 were skipped. The second full gate
completed on source `2941fae430f716e4e067bfaa5fe954f1b405fc11`: 1,269 tests
ran, 1,268 passed, one failed, and 2 were skipped; nextest exited 100. Its
sole failure was `gd-session tests::discover_operation_runs_through_identity_preserving_boundary`,
which asserted left 6 versus right 7 at `crates/gd-session/src/lib.rs:3323`.
The final full gate passed on source `63b2894bdc87f8591b519bc7e7ffe1b161c4a913`:
1,269 tests passed, 2 were skipped, and none failed. The session boundary test
passed in 1.015 seconds. The updated pet-pool fixture, installed-data cache
comparison, and every-archetype explain honesty tests passed. Exact test names
and captured errors from all three gates are in
[`final-workspace-gate-2026-10-09.md`](evidence/m50/final-workspace-gate-2026-10-09.md).
The release GUI package was built from the passing source at
`target/release/gd-gui.app`; its bundled executable matches the current
release binary. The app was not launched. The installed
`database.arz`, tracked owner inputs, and nine current original-save hashes
matched before and after all three checkpoints. The earlier debug-profile devotion
check was worker-reported as 1 passed in 156.58 seconds; the debug archetype
sweep was interrupted before a result. See the M50 batch manifest for prior
failure details and current evidence limits. See
[`tasks/M50-E2E-INTEGRATION-TEST-PIVOT.md`](tasks/M50-E2E-INTEGRATION-TEST-PIVOT.md)
and [`test-trim-batch-1.md`](evidence/m50/test-trim-batch-1.md).

## Session focused repair, final gate, and remaining search limitation

After the source-`2941fae` full gate, the session boundary test was rewritten
to remove a wall-clock comparison against a second run of the same search
implementation. Its focused release selection passed 1/1 on source `0cc6177`;
the redundant attempt-counter assertion was removed in follow-up `3b44803`
because the retained nonempty archive witness already proves useful output.
The focused fixture checks session identity, frozen attributes, imported-roll
conservation, and distinct mismatch rejection paths. It is synthetic fixture
evidence, not installed-game or combat-calibration evidence. The corrected
source passed the full release workspace gate on `63b2894`, including the
session boundary test. The source-`2941fae` failure remains historical.

The test also surfaced a path-specific ordinary diverse-search limitation:
`budget_evals = Some(100)` is not forwarded to per-chain execution when no
custom chains are supplied, while the configured wall-clock timeout remains
active. See `crates/gd-search/src/diverse.rs:1583-1588` and the M50 batch
manifest. This is not a claim about every search route and was not changed in
the session test repair. Production budget-forwarding behavior requires its
own preflight before modification.

The owner prefers game-behavior investigation and measurement before a decision
on linked-modifier conversion numbers or their confidence claim. Complete G
attribution, B2 charge mechanics, and D pet progression/counts remain
unresolved. No globally supported pet claim is made. GUI viewports and error
paths, useful diverse-build alternatives, and owner-capture evidence remain
open. The source-`7897477` full gate had 17 failures; the source-`2941fae`
checkpoint had one session boundary assertion failure. The latest
source-`63b2894` full gate passed. The complete gate inventories are recorded in
[`final-workspace-gate-2026-10-09.md`](evidence/m50/final-workspace-gate-2026-10-09.md).
First reconcile contracts
and source evidence, then repair input/action/ownership/pet semantics before
judging search quality. GUI layout work can proceed independently; trusted
alternative inspection depends on genuine supported retained results.

The first M49 integration at `2928e86` repairs canonical imported level and
seeded CLI search level propagation, classifies known non-gear inventory while
retaining complete physical rows, and refuses owned swap advice on unresolved
source rows. Independent current-format decoding cross-checks all nine saved
levels without changing the originals. Evidence is indexed in
`evidence/m49/A-import.md`, `A2-independent-decoder.md`, `C-owned.md`, and
`integration-A-C1.md`. Focused checks, workspace compilation, formatting and
Clippy passed; the final M49 default/full checkpoint gate had not run at that
integration checkpoint.
Evaluator identity remains v12; no formula changed in these repairs.

B1 and E are integrated. G has bounded source joins, but full source attribution
and alias/legality mapping remain open. B2 and D still need engine-rule evidence
before broader trusted claims. Exact-owned replay, full save conservation,
story-item general loot eligibility, and useful GUI alternatives remain
unclosed. The four story records resolve under the existing model predicate;
this does not prove a general loot rule. Integrated A/C1 worktrees are removed;
the older M39 worktrees remain preserved.

Static engine evidence in `evidence/m49/B2-engine.md` confirms charge-dependent
weapon and skill-local damage paths, but does not yet map the private attribute
tables to DBR field names or prove callback eligibility. `D-rule-ledger.md`
confirms a narrow same-owner spawn-limit clamp; pet level, broader summon
coverage and effective alive count remain unknown. Neither trace changes
production formulas or releases a numerical implementation.

M49 execution checkpoint (2026-10-03): all three active Luna High workers hit
the usage limit; the tool reports availability again at 4:39 PM. No cargo,
converter, or search process was running at the checkpoint. The task remains
ACTIVE; no final acceptance is claimed. The owner subsequently confirmed quota
was restored, and the same three Luna High workers resumed their existing
responsibilities. The quota interruption is no longer the active blocker.

- B1 commit `287ff672` is reviewed and integrated at `11d7c69`. Typed roles,
  rank-specific damage payloads, actual grants, and the separate native default
  attack share admission across sessions, exact allocation, and all ordinary
  search outputs. Unavailable attacks cannot become scored recommendations.
  The final worker search gate passed 324/324, with formatting, diff checks,
  and focused Clippy passing; prior failures and the independently recovered
  test-edit incident remain in `B1-search-failure-inventory.md`.
  The fixed-level item-grant numerical correction and confidence changes bump
  evaluator identity to v13. No persistence schema changes. Post-integration
  focused gates passed one parser/grant, one physical baseline, one ordinary
  output admission, and one equipped-grant check. Real-source E2E completed
  serially against copied Steam Cloud sources. CCarlos is level 42 with learned
  Flame Strike and no Grenado allocation; Grenado selection correctly fails
  with no effective rank. The acceptance workflow therefore uses learned
  Flame Strike without altering the save. Its 95-row inventory has two source
  fingerprints and matches the corresponding retained C1 physical rows
  exactly; this is correspondence evidence, not independent raw seed decoding.
  The initial v13 owned base-only search found no alternative: five chains,
  107 candidate evaluations against a soft target of 100, and 325 evaluator
  requests. The later v14 rerun is the current result summarized above.
  Twelve baseline physical rows match the fresh envelope, including distinct
  ring seeds. This proves baseline correspondence, not useful alternative or
  candidate replay acceptance. The three-second run instead
  ended at its deadline; the CLI incorrectly saved it as `no_improvement` and
  errored exporting the absent front. This interaction defect is fixed by
  integrated `93ca0e3`: real canceled runs preserve existing output files and
  leave absent files absent. Actual no-pool and incomplete-pool runs fail
  closed; a completed empty portfolio still exports normally. See the latest
  acceptance in `evidence/m49/C-owned.md`.
  The observed unseeded Coordinate movement case found no feasible build in
  ten seconds despite a known legal three-point witness; this is a named
  search-coverage limit. Raw CLI unsupported-confidence exposure and charge
  mechanics/calibration remain open. The clean implementation worktree and
  branch were removed after root verified complete ancestry on main.
- G safety corrections through `5744743` are reviewed and integrated at
  `89c29a7`. The converter rejects unresolved ordinary mappings, validates all
  staged specs before publication, and preserves source mastery IDs without
  coercing floats or booleans. The focused converter suite passed 13 checks.
  All 220 source devotion-star rows have structural joins; these do not prove
  their proc bindings. Full intake remains blocked by binding/potion and
  Ascended/item-grant identity gaps. Phase 1 retains exact tag candidates and
  nine formula roots. Phases 2 and 3 now retain 125 table roots, all 752 exact
  child records, and 898 conserved parent edges. Fourteen mastery IDs have one
  bounded target/modifier/pool candidate each; exact source template alias and
  equipped-base identity/legality remain unverified. Three stat-only identities
  remain unresolved. These are evidence-only joins, not accepted canonical
  inputs; see `G-ascended-phase2-phase3-result-summary.json` in `evidence/m49`.
- C2 commit `33b0c3d` replaces CLI first-match baseline selection with the
  shared strict resolver. Root reviewed and integrated it at `4d1961e`;
  all Rust production/test source exactly matches its three-check passing
  snapshot. Real-source baseline conservation is recorded above; useful
  candidate/replay acceptance remains pending. The merged, clean
  implementation worktree and branch were removed after ancestry verification.
- E `376b7ad` is reviewed and integrated. Direct class `petBonusName` payloads
  retain rank-indexed stats, apply to the separate pet pool under existing
  permanent/exclusive assumptions, and record source/link/rank applications.
  Pet OA modifiers now use the shared percentage lane. Parser, independent
  OA/damage pool arithmetic, isolation, and final confidence checks passed
  one each; targeted compilation passed. Pet bio-level and expected active
  count uncertainty is newly registered as Unsupported, which blocks product
  recommendations with affected Pet rows while preserving diagnostic numbers.
  Pure-player builds do not receive unused pet-aura flags. Numerical and
  confidence changes bump evaluator identity to v14; Build and raw Store
  schemas are unchanged. No aggregate pet DPS calibration is claimed. Details
  and the preflight correction are in `evidence/m49/E-preflight.md`.
- F's interaction changes are integrated from evaluator identity v14. The
  release bundle ran with isolated settings and inspected the copied baseline.
  No alternative appeared. The exact smaller viewports, missing/corrupt-save
  recovery, useful alternative inspection, and post-trim workspace gate remain
  unverified. `evidence/m49/F-gui.md` records the settings-file incident and
  current limits.
  C2's preflight is `C2-preflight.md`; the initial B1 review remains preserved
  in `B1-review-initial.md`. Resume these existing responsibilities and trees,
  rather than creating duplicate workers or evidence indexes.

Unreviewed implementations are not on main. Preserve their active worktrees
until integration, then verify ancestry and clean state before removing them.

M48 evidence-only GUI/CLI/diverse-build audit is complete at
`tasks/M48-PRODUCT-EXPLORATION-AUDIT.md`; root interpretation and reproducible
observations are indexed in `evidence/m48-product-audit/REPORT.md`.
The M48 checkpoint found imported level defaulting to 100, GUI omission of
charged attack replacers, zero practical main rates on those cases, missing
pet multiplicity/passive contribution routes, and owned-pool intake rejection.
The A/C1 integration above supersedes the level and known non-gear intake
findings; the remaining mechanics and workflow acceptance are still open.
Three bounded nominal searches retained no alternatives; current GUI acceptance
is partial (baseline-only Results), with equipment/chart overlaps confirmed.
These are observations, not calibrated game accuracy or global-optimum claims.
Production code/tests and original game saves were unchanged. Audit scratch
was removed; M39 work and owner files were preserved. Fixes need explicit
semantic preflights and current behavior proof rather than historical repins.

M47 correctness-first test trim is complete. See
`tasks/M47-CORRECTNESS-TEST-TRIM.md` and `TESTING.md`. Historical
output locks and presentation assertions were removed, and circular pet-crit
expectations were replaced with independent arithmetic. The discovered
inventory falls from 1,415 to 1,338 cases (77 fewer), with 1,280 default matches,
1,336 full matches, and two ignored cases. The full profile now requires the
installed game archive and enables nine previously gated live tests; five
data-dependent tests are excluded from the default profile. Counts are not
correctness scores. All integrated M47 worktrees/branches are removed; the
three M39 worktrees and owner files are preserved. No production semantics or
evaluator identity changed.

The 2026-09-30 integrated release gates passed: default 1,280 tests, full
1,334 tests with two ignored/skipped, formatting, Clippy (existing warnings),
and doc tests (zero examples). A default-profile nextest `LEAK` status
reproduced for the pure portfolio candidate-counter test; the full run did not
report it. Read-only tracing found no spawned resource in that test, so the
diagnostic remains unexplained and unsuppressed. Optional owner-save/transfer
branches are not proven by the captured success output.

M47 also found an unresolved confidence claim: the current capture protocol
has no current Grenado sheet/tooltip evidence, but production still labels its
charge curve `CaptureValidated`. The stale test assertion was removed; a
separate `CONFIDENCE` task is needed to correct that claim.

The current unsupported-mechanics index is
`/Volumes/Projects/gd/knowledge/10-open-questions.md`, with survival and
mechanic summaries in `11-survival-model-and-encounters.md` and
`12-key-mechanics.md`. The generated `gd-cli dev coverage` diagnostic for
Steam build `24825149` / fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` reports
153 `Skill*` templates (96 supported, 26 parsed-eval-unsupported, 11 partial,
20 unsupported) and 4,381 indexed fields (1,400 supported, 2,758 ignored,
223 unsupported, zero unclassified). This broad diagnostic is distinct from
the 21-template/486-record `SkillSecondary_*`/`Skill_PetAttack` census pinned
in `crates/gd-model/src/audit.rs`; these labels are not automatically
registered in per-build confidence and are not live-game accuracy evidence.
The evaluator semantic identity is
`gd-evaluator-semantics-2026-09-20-v12`.

Current source status: incoming survival DoT is modeled from evaluator-authored
scenario profiles, but survival magnitudes remain approximate and no owner
encounter calibration is claimed. Crowd control is excluded from survival
scoring; unresolved CC-join questions are parked unless a CC model is
authorized. Timed-buff uptime and search proc credit use documented
approximations. M40 distinguishes a known zero-swing filler outcome from
missing/unsupported outcomes; see `evidence/m40/zero-swing-confidence.md`.

One read-only CCarlos Grenado import/evaluation reported DPS 465 with
Approximate absolute and relative confidence and no Unsupported component for
that exercised build. Its reported reasons include the default defensive proc
and evaluator-only survival assumptions. This is build-specific evidence only.
`PetPlayerScaling` summon contribution remains unmodeled. The confidence fix in
`ec6eb49` scans allocated pet-spawn skills omitted from `result.pets` and marks
unmodeled summons Headline/Unsupported; its regression uses a synthetic
Thermite-shaped spawn. This changes confidence classification only: evaluator
semantic identity remains v12 and DPS numbers are unchanged. Newly evaluated
archive admissions apply the existing Unsupported gate. Saved `gdmm front`
files are offline snapshots without confidence metadata and were not replayed,
so this fix does not reclassify them retroactively. See
`crates/gd-evaluator/src/confidence.rs`.

M33, M35, and M36 are complete. Accepted scope, evidence limits, and gates are
recorded in `tasks/M33-ASCENDED-SURVIVAL-SEMANTICS.md`,
`evidence/m33/ascended-survival-semantics.md`, and
`tasks/M35-TRADEOFF-PRODUCT.md`, and `tasks/M36-ASCENDED-SEARCH.md`.

- `IMPROVE-TOPOLOGY-001` is `OPEN / RESOURCE-LIMITED`: obtain genuine improve
  A/B inputs and a realistic work budget before making a global topology claim.
- Obtain the exact three-state live-sheet capture for sheet reconciliation.
- Owner tooltip and roll captures remain absent. Do not infer owner evidence
  from installed data or synthetic capture output.
- The bounded portfolio retained Onslaught rows as approximate for mastery
  pairs `[5, 10]` and `[2, 10]`, with survivors `[6, 10]` and `[1, 10]`.
  This does not establish Onslaught itself as the cause of any unsupported
  result. The live owner grant acceptance now runs the complete build-spec
  inverse through the production rotation binder and passes with 11 grants.
- M37 GUI v1 is implementation-complete history with retained evidence at
  `tasks/M37-GUI-V1.md` and `evidence/m37/gui-v1.md`. Its live acceptance gap
  remains open; M38 implementation is complete but its own live acceptance is
  pending at `tasks/M38-GUI-REDESIGN.md`.
- M38 GUI redesign is `IMPLEMENTED / ACCEPTANCE-PENDING`; the 2026-09-26
  supported-save run supersedes the 2026-09-21 zero-alternative result for
  import, alternative inspection, and save acceptance. Narrow viewport and
  distinct-alternative transitions remain open. The exact current save's
  prefixunique import and legality were accepted separately in M45; exact-owned
  inventory remains open. See `evidence/m38/gui-redesign.md`,
  `evidence/m42/gui-acceptance.md`, and `evidence/m45/prefixunique-affixes.md`.
- M44 manual Build editor is `IMPLEMENTED / LIVE-ACCEPTANCE-PENDING`. The
  original full-width layout failed live review and was superseded by the
  paper-doll revision; that revision remains visually untested because Sky
  timed out with the app running and the desktop open. M45 exact-save import and
  M46 centralized base-item level legality are follow-ups, not live editor
  acceptance. See `evidence/m44/manual-build-editor.md` and
  `evidence/m44/live-acceptance-2026-09-27.md`.
- Bloody Pox finalization-path correctness remains queued after M38.
- Keep live-sheet and improve-topology evidence separate from both.

These evidence gaps do not block unrelated session or discover work.

## Stable references

- `SYSTEM.md`: architecture and ownership boundaries.
- `docs/INVARIANTS.md`: cross-cutting semantic invariants.
- `docs/EPISTEMIC_PROTOCOL.md`: append-accretive evidence and supersession.
- `TESTING.md`: accepted gates and test-profile rules.
- `ROADMAP.md`: current product priorities and explicit non-goals.
