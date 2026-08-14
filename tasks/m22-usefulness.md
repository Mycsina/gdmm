# M22 — Usefulness plan: from correct machinery to trustworthy numbers

Date: 2026-08-13. Status: plan, not started.

Diagnosis from the Grenado showcase (evidence/grenado-showcase/REPORT.md):
the search, archive, warm-start, budget, and gear-lock systems all work. The
tool is not useful yet because the two metrics a player optimizes — damage
and survivability — are the least game-verified parts of the evaluation. The
dps number of the owner's build (207,908) is model-only; the survival model
rates it unkillable while the game killed it at 17.5 s. Fixing usefulness =
anchoring exactly these two metrics to game captures, then letting the
proven search machinery work on true numbers.

## 1. What we know is correct (verified, do not re-litigate)

| System | Evidence |
|---|---|
| Data extraction (DBRs, save import, spec resolution) | The owner's imported build evaluates coherently; every capture matches records |
| Roll engine (M20) | 121/121 tooltip lines on 12 live items; amulet oracle 60/38/23 green; scaling fix capture-verified |
| Skill damage for Grenado | Naked level-26 capture-anchored, zero ledger residual (M4) |
| Pet base attack | Capture-validated (innate record, cross-validated with GrimTools) |
| Mitigation order (resist before armor, 8 sites) | Regression-pinned |
| Search machinery (ALNS, diverse, archives, checkpoints) | Acceptance evidence + showcase; warm-start and init-cap proven on real data |
| Gear locks (M21g) | Showcase: lock held in 100% of 4 x 300 s searches, fail-closed |

Everything above is reusable. Nothing in this plan redoes it.

## 2. Open issues that block usefulness (ranked)

1. Survival model is uncalibrated against real fights: burst window spread
   over 3 s vs observed 0.25 s; sustain composition inverted (model
   all-regen 1,454/s vs observed ~372/s + ~770/s pulses); the model says the
   owner's build survives everything, the game says it dies.
2. End-to-end dps is never verified: only items and one naked skill were
   captured. The 207,908 figure has no in-game sheet or combat check.
3. Item-granted skills are zeroed ("Unknown" lines in every eval) — the
   owner's gear triggers real damage and sustain the model ignores.
4. Conversion semantics conflict (build.rs:5102) — open question with the
   official guide; Grenado builds depend on conversion.
5. No warm-start from a spec in the CLI: search re-finds the frontier from
   an archetype instead of improving a known build (the showcase's empty
   middle).
6. Small fixes found by the showcase: --save ignored by diverse; balanced
   knee normalization overshoot; lvl 65 vs 94 pistol tier preference;
   import-save leaves main_skill unset; stale balanced baselines.

## 3. Plan

Phase 1 — Anchor the numbers (nothing else matters until this is done)
  A. Owner capture session 1: full character sheet + every equipped item
     tooltip + Grenado tooltip with gear on + Vindictive Flame state. One
     30-60 min session, screenshots to fixtures/captures/sorcerer-lvl100/.
  B. Build-state manifest + evaluator comparison for the full build (not
     items): dps, OA/DA, armor, absorption, resists, HP, regen. Fix every
     discrepancy with evidence, exactly like the amulet. Deliverable: the
     207,908 figure is capture-verified or corrected.
  C. Survival calibration: burst-window semantics (deliver lethal bursts in
     the observed time scale) + sustain composition (regen vs pulse/heal
     sources) against the Beronath row. Acceptance: the model reproduces
     the observed death (dies at ~17.5 s to >= 11,825 inside 0.25 s) and the
     observed fight-2 survival, not "300 s everywhere".
  D. Item-granted skill modeling for the owner's gear triggers.
  E. Conversion capture/fix (independent of the Sorcerer if needed).
  F. Warm-start from spec (wire the existing initial_build API to a CLI
     flag + the study runner already has the inverse).
  G. Search polish: fix --save for diverse; bound balanced knee weights;
     import-save main_skill; refresh balanced baselines.
  H. Tier-valuation audit (why lvl 65 beats lvl 94 in the model).
  I. Roll corpus to 100 observations (owner, ongoing — every session adds).

Phase 2 — Make it beat builds
  J. First full study execution on grenado-real (900 s warm-start schedule,
     with C + F in place). Compare against the owner's verified baseline.
  K. Owner capture session 2: respec/gear the top found build in-game,
     capture the sheet, compare against the model prediction. This closes
     the loop: model -> search -> game -> verify.

Phase 3 (after K) — iterate: any prediction error found in K becomes a new
  Phase 1-style calibration task. The loop is the product.

## 4. Collaboration dependency matrix

Rows depend on their columns (X = blocking, o = parallel, - = none).

| Task | A | B | C | D | E | F | G | H | I | J | K | Owner role |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| A capture session 1 | - |   |   |   |   |   |   |   |   |   |   | does it |
| B full-build verify | X | - |   |   |   |   |   |   |   |   |   | reviews fixes |
| C survival calibr.  | X | X | - |   |   |   |   |   |   |   |   | validates vs fights |
| D item-granted      |   | X |   | - |   |   |   |   |   |   |   | confirms triggers |
| E conversion        | o | o |   |   | - |   |   |   |   |   |   | may capture |
| F warm-start CLI    |   | o |   |   |   | - |   |   |   |   |   | - |
| G search polish     |   |   |   |   |   |   | - |   |   |   |   | - |
| H tier audit        |   | X |   |   |   |   |   | - |   |   |   | - |
| I roll corpus       |   |   |   |   |   |   |   |   | - |   |   | every session |
| J first study       |   | X | X | o |   | X | X |   |   | - |   | approves compute |
| K capture session 2 |   |   |   |   |   |   |   |   |   | X | - | does it |

Critical path to usefulness: A -> B -> C -> J -> K (survival leg) with
A -> B -> F -> J -> K (warm-start leg) merged at J. Everything else is
parallel and cannot delay the path.

Work split: owner = A, I, K, review of B/C evidence; agents = B, C, D, E,
F, G, H; orchestrator = evidence review at every gate.

Success definition (what "decently useful" means): after K, the tool's
predicted sheet numbers for a found build match the in-game capture within
the roll envelope, and its survival verdict for the owner's build matches
the Beronath outcome. From that point, search results are recommendations
the owner can trust without re-testing every one by hand.
