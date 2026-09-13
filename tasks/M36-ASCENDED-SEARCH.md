# M36 — Generalized Ascended and physical gear search

Status: COMPLETE; integrated at `2b588c3`

## Objective

Make the source universe and mutable-part policy independent search inputs.
Hypothetical mode derives legal Ascended choices for each candidate base item;
owned mode carries exact physical inventory rows and their roll provenance.
Existing searches retain their behavior when neither input is selected.

## Impact classes

`LEGALITY POLICY SEARCH_COVERAGE PERSISTENCE INTERACTION`

`EVALUATION` applies only where candidate-local roll transport or evaluator
identity is required by exact owned imported rows. Ascended formulas and
semantic identity remain unchanged.

## Required preflight

- Current behavior: ordinary search uses path-only base pools and intentionally
  excludes Ascended leaves; imported-roll improve is unsupported.
- Relevant types: `Build`, `GearChoice`, `OwnedItemInstance`, `SearchConfig`,
  `UserPolicy`, `CompiledBuildPolicy`, `Subsystem`.
- Invariants: `INV-SEM-01/03/05`, `INV-SRCH-01/04/09/10`,
  `INV-EVAL-01..05`, `INV-INT-01..04`, `INV-EPI-01..04`,
  `INV-ENG-01/03/05`.
- Evidence: M33 Ascended parser/model/evaluator fixtures; M35 policy and
  improve dispatch; exact physical `gearswap` pipeline; ItemDb Ascended tier,
  family, classification, and level helpers.
- Gap: the existing six-domain `--only` policy cannot independently unlock
  Ascended, and SearchConfig discards physical inventory rows.
- Planned files: `gd-model/build_policy.rs`, `gd-search/search.rs`,
  `gd-search/item_pool.rs`, `gd-search/archive.rs`, `gd-cli/main.rs`, and
  user/current-search documentation.
- Non-goals: transfer-only second two-handed Ascended metadata; new evaluator
  formulas; silently synthesizing owned rows or mixing physical rows.
- Stop conditions: stale/missing owned source identity fails closed; imported
  exact rows are not evaluated until their roll identity is transported.

## Acceptance

- Existing ordinary search output and Ascended exclusion remain unchanged when
  no Ascended/source option is selected.
- Hypothetical Ascended search enumerates all three tiers for every candidate
  base, filtered by family, classification, slot, and level reachability.
- Per-part policy can independently freeze or unlock base, prefix, suffix,
  component, augment, Ascended, and relic completion bonus, while existing
  subsystem presets remain compatible.
- Owned candidates retain exact instance/source identity and all item layers;
  duplicate copies remain distinct and stale source fingerprints are rejected.
- Search, policy, legality, evaluator, confidence, archive, session delta, and
  CLI output use the same canonical Build and source metadata.

## Stage A — candidate/provenance foundation

Preflight confirmed that the scaffold's search and evaluator boundaries still
consume bare `Build` values, while `OwnedItemInstance` already contains the
complete physical layers and roll seeds. Stage A adds `CandidateBuild` as a
validated sidecar: it retains the canonical `Build`, exact per-slot owned
rows, source fingerprints, and a deterministic provenance identity. Bare
`Build` callers remain unchanged.

Proof is intentionally staged. The model tests cover exact-physical-row
acceptance, per-row source-fingerprint binding, stale-source rejection, owned
seed projection, layer mismatch rejection, unsupported second two-handed and
modifier/transmute metadata rejection, duplicate physical-copy identity, and
provenance JSON round-trip. The search test evaluates one imported candidate
through the existing full evaluator/cache boundary and verifies that the
returned candidate carries the exact row seeds and full canonical identity;
the numeric hash is only an index convenience. General source selection,
mutation transport, archive persistence, incremental candidate evaluation,
and session comparison remain Stage B work.

## Stage B1 — candidate transport and replay boundaries

B1 threads the candidate sidecar through search archive admission, outcome
provenance, archive/front JSON, inverse archive reconstruction, and session
evaluation/comparison. Search admissions derive an exact owned row only when
every equipped owned-constrained slot has a coherent distinct physical row;
changed slots therefore cannot retain stale physical provenance, while
non-gear changes retain it. Duplicate semantic rows are allocated
injectively by instance ID. Candidate-local roll seeds are installed before
full scoring and included in evaluator cache keys, then restored at the
session boundary. Archive objective cells still use canonical Build scores,
while candidate sidecars are keyed by a full identity string and indexed by
the historical hash API for compatibility.

The B1 proof is focused: model tests prove changed-slot roll metadata is
cleared, duplicate exact rows remain distinct, and incomplete owned
selections fail closed; search candidate evaluation proves full identity,
distinct imported scores, injective source matching, and candidate-local roll
transport; archive tests prove distinct exact copies survive insertion and
JSON round-trip, explicit `hypothetical`/`owned` source mode is emitted, and
inverse replay rejects missing or stale owned sources. Session candidate
evaluation rejects a stale expected source fingerprint. Source-selection
policy and the final generalized lock CLI remain B2 work.


## Stage B2 — source integration and physical search identity

B2 removes the path-only source boundary from CLI search and the portfolio
projection path. An item pool now resolves exact physical rows and source
fingerprints into `AscendedSource::Owned`; imported candidate-local seeds are
accepted by search validation. Projection and improvement-front insertion
reuse authoritative archive sidecars, and the old heuristic
`selected_instance_ids` inference is removed. Duplicate rows with distinct
roll seeds select through the canonical build roll table, preserving their
physical identity at the candidate boundary.

The current B2 proof is staged: workspace compilation covers the source-aware
CLI and projection adapters; focused candidate tests cover duplicate seeded
row selection and archive/session provenance. Full operator-state transport,
generalized lock/source CLI coverage, and normal/diverse/improve end-to-end
fixtures remain required before B2 completion.

The current transport checkpoint extends that proof through the production
gear and devotion states. Owned gear choices expand once per exact physical
row and carry the row plus its layer-bound seeds through beam retention;
devotion mutations retain the same sidecar, while owned addon/affix stages
preserve the row-bound layers. `SearchOutcome` exposes aligned candidate
sidecars for session consumers. Focused search, session, CLI, and workspace
gates pass. Diverse/archive producer coverage and a dedicated duplicate-row
beam-to-session fixture remain owner evidence before B2 completion.

The next transport cut adds three fail-closed boundaries. `SearchConfig` can
inject an `initial_candidate`, and `EvaluationSession::improve_candidate`
passes that exact sidecar into the production search; a frozen-baseline session
fixture proves the physical instance ID survives improve, outcome alignment,
and session state. Owned base pools are derived internally from exact source
rows when the legacy `item_pool` path set is absent. The addon and affix
boundaries share one owned-row resolver, so a compatible physical row is
selected once per coherent build and is not rescanned or synthesized at the
next boundary. Portfolio improve resolves every equipped baseline slot to a
distinct exact row before chains start and rejects a missing or stale physical
baseline. Focused candidate, item-pool, CLI improve, session improve, and
workspace check gates pass; generalized lock CLI and diverse duplicate-row
end-to-end output remain owner evidence.

The B3 follow-up closes the remaining physical identity gaps. Portfolio
baseline admission now matches every present `Build.rolls` seed and reroll
field before choosing an injective source row. Session improve rejects a
candidate whose canonical build is not the current session build, and a new
source-aware API accepts the complete owned snapshot so stash alternatives
remain enumerable. Owned Ascended search carries full rows through its
candidate list rather than deduplicating equal Ascended paths; a production
gear-beam fixture proves duplicate seeded copies are scored and the selected
instance remains attached. Focused search/session gates and workspace check
pass. Diverse portfolio output and CLI baseline fixture evidence remain
owner follow-up.

The follow-up roll audit closes the stale-sidecar path: a mutation that only
changes a selected slot's seed or reroll metadata drops that slot's physical
row while preserving the new roll table for exact source re-resolution.
Owned gear-beam choice scoring and beam trimming now use the centralized
candidate-aware evaluator, so imported seeds affect rank before retention.
The direct Ascended duplicate-row fixture proves both physical copies are
evaluated, the selected instance and roll seed are retained, and the selected
candidate's score matches its exact row. Nine model candidate tests, the
search gear and Ascended regressions, two session imported tests, two CLI
imported tests, formatting, workspace check, and diff checks pass. Diverse
portfolio output and CLI baseline fixture evidence remain owner follow-up.

## Stage C — composable lock policy and source dispatch

The improve CLI now accepts repeated or comma-separated legacy domains and
composable mutable-part selectors. Gear selectors support global parts,
`part:slot`, and the bare `weapon` slot group; component and augment selectors
retain their per-slot forms. Bare legacy `ascended` remains the dedicated
Ascended subsystem, while qualified `ascended:slot` selectors retain that
subsystem identity so the Ascended phase executes. Mixed qualified Ascended
and addon selections use the optimize phase pipeline and keep omitted gear
layers frozen. Granular selectors reject contradictory inline `free` policy
entries and reject invalid relic-bonus targets.

Focused proof covers selector union, legacy parsing, and bare weapon expansion
(3 selector model tests), plus the full 72-test BuildPolicy suite. CLI tests
cover legacy and qualified dispatch, independent compiled policy composition,
repeated flags, contradiction rejection, hypothetical mutable gear without an
item pool, fail-closed owned Ascended source metadata, and exact duplicate
baseline resolution across all roll seed and reroll fields. The mixed qualified
Ascended/component fixture proves the Ascended phase remains in the selected
pipeline while non-selected slots stay frozen. README and user-guide examples
document the syntax. Existing shared-archive provenance tests remain the
diverse/portfolio evidence; no new live-data run is claimed here.

The Stage C policy audit added an explicit per-slot addon admission pass.
Every omitted component and augment layer is now anchored to the baseline,
including when the base is free, when only the other addon is selected, and
when Ascended is selected. A five-case compiled-policy matrix covers base,
component, augment, and Ascended combinations and verifies the selected layer
stays free while its counterpart remains frozen. The focused CLI and workspace
gates pass after this correction.

The Stage C persistence and parser correction makes the selector list
authoritative at replay and reporting boundaries. Parsed selections retain
explicit domains separately from derived dispatch domains and emit a stable,
parseable canonical `part:slot` list. Improve saves write this list as
`improve.selectors`; tradeoff saves and archive products write it under
`improve.selectors` and `product.constraints.selectors`, while retaining
`selected_subsystems` for compatibility. Slot-qualified skills, attributes,
devotions, and mastery are rejected. Bare slot shorthand expands ordinary gear
layers, with the Relic completion bonus added only for a bare `relic` selector.
Focused model parser, metadata round-trip, and tradeoff archive tests cover the
correction.

## Checkpoint close

The implementation is integrated on main at `2b588c3`. Focused proof on the
integrated tree passed the two imported-improve deferral tests, roll-overlay
metadata/new-slot coverage, owned no-roll save/replay, hypothetical Ascended
three-tier legality, diverse owned duplicate provenance round-trip, and the
legacy nominal improve digest. `cargo check --workspace --release`, format,
and diff checks passed. Generic imported-roll improve still requires an exact
owned source; no live-data run or global-optimality claim is made.
