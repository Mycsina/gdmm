# M23 family #5 — the chance-gated skill-side Modifier stream (`bonus[t]`)

Session 2026-08-25, worktree `m23/poolbonus` (base integration@d92e6a6).
Implements the KB 04 "SkillAttributeStore wave" verdicts: percent modifiers
authored WITH a non-zero `{field}ModifierChance` are a separate engine
stage — they never enter the always-on character pools and multiply the
skill's own percent term by `(1 + sum/100)`. Player-reachable instance:
Reckless Tempest `tier2_13e.dbr` (+250% lightning @30%), the only such
devotion star game-wide. All numbers below use the installed game data
(steam-build-24619876) with `--roll-mode imported` unless stated.

## Model shape

- New per-type bucket `SkillInputs::bonus[t]` beside `terms[t]`
  (the Value stream). Pool application:
  `mult[t] = 1 + (pct_char[t] + global_pct + |terms[t]| x (1 + bonus[t]/100)) / 100`.
  The tooltip/sheet-mode identity stages the cross-type sum once:
  `terms_total = Sum |terms[t]| x (1 + Sum bonus[t] / 100)` (the engine's
  single generic Damage attribute, SkillAttributeType 0).
- Routing (`build.rs::bonus_routing`): within ONE record slice,
  an `offensive{X}Modifier` entry routes to `bonus` exactly when the same
  slice pairs a non-zero `offensive{X}ModifierChance` at the effective
  level (`skill_at` clamps each array independently at
  `min(level-1, len-1)`, matching `GetTotalValue`). Zero-chance pairs and
  unpaired modifiers stay bare (character pools + Value stream).
  The elemental chance field gates fire/cold/lightning together.
- Sources scanned into the player-wide stream
  (`player_wide_skill_bonus`, joined by every `collect_skill_inputs`
  consumer — main chains, WPS rows, basic attacks): allocated devotion
  stars EXCLUDING `_skill.dbr` payloads, permanent sheet toggles/passives
  and their `buffSkillName` payloads (active-exclusive rule mirrored from
  the sheet fold), granted toggles/passives (`folds_into_base` class).
  Skill-chain-local carriers (tree modifiers/transmuters) route per chain;
  proc payloads stage their own hits in `proc_inputs` (payload-local,
  trigger-rate-weighted by the aggregation).
- Char-pool exclusion (the engine's char accumulator carries only
  always-on stats): `fold_devotions`, `fold_skills_scoped` (sheet skills +
  buff payloads), and `fold_granted_stats` skip Modifier-stream entries.
  Bare modifiers keep flowing exactly as before.

## Acceptance numbers (sorcerer_ZP4m7YGZ, imported rolls)

| state | SHEET-MODE dps | per-hit | vs anchor 160,642 |
|---|---|---|---|
| base HEAD (d92e6a6) | 153,043 | 115,671 | -4.7% |
| WIP as found (stage added, over-fold kept) | 201,714 | 152,456 | +25.6% |
| final (stage + char-pool exclusion) | **190,459** | 143,950 | **+18.6%** |

- The old -4.7% agreement was TWO errors cancelling: the +250 lightning
  over-fold (a2-dps-fidelity.md capture request 2) against the missing
  stage (capture request 1). Both are listed as defects in the a2 ledger;
  neither side was fitted.
- Per-type sheet pools now reconcile with the game capture to +/-1 like
  every other type: lightning pct+global 2608 vs game row 2607 (was
  2858, +251). `why offensiveLightningModifier` (nominal rolls):
  2129 -> 1879 (-250, the star).
- Staged skill terms on the acceptance build: |Sum Value| 432, staged
  x3.5 = 1512 vs the game-implied 1773.5 (-15%) — the KB's open |base|
  audit (KB 10 items 1/4; note the KB's "model's 528" figure does not
  match the measured 432 under imported rolls and needs re-derivation
  during that audit).

## Residual attribution (honest)

The remaining +18.6% sheet-line gap is NOT covered by a documented open
item today. Decomposition status:

- Char pools: exact (above). Stage structure: decompile-supported.
- Staged magnitude: -15% (named |base| audit).
- The aggregate overshoot therefore sits in the pre-percent flat
  composition and/or the sheet-line skill mix; quantifying it is the
  follow-up audit. Nothing is fitted; the CLI shared-term anchor band
  stays 0.8..=1.2 with the measured ratio 1.183 inside it.
- Open question (new): proc payload hits currently receive only
  payload-local gated modifiers; whether player-wide carriers also stage
  proc damage events in-engine is not settled by the KB verdicts.

## Tests

Synthetic (fast profile): star routing split (gated vs bare sibling),
zero-chance edge, per-level clamp gating, `_skill.dbr` payload exclusion,
elemental tri-type routing, per-type staging math in `compute_hit`.
Live-data pins: import_save SHEET-MODE 190,459; confidence block shows
per-source Modeled stage components and no blanket approximation;
ablation synthetic fixtures assert the same classification split.

## Gates

fmt clean; clippy same warnings as baseline (18, sites shifted only);
fast profile 908/909 — the one failure
(`gear_swap_sweeps_the_owner_sorcerer_against_the_stash_fixture`) fails
identically at base HEAD: the data store's unclassified-field audit
rejects the installed build's records (environment drift, 20199 pairs /
329 fields, reproduced on d92e6a6). EVALUATOR_SEMANTIC_VERSION left at v4
per orchestrator instruction; results change for builds carrying
chance-gated carriers, so the merge needs its one semantics bump.
