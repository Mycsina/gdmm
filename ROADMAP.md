# gdmm — Revised Roadmap (post expert review)

Source: expert review of the v1.3.0.2-era system description. This roadmap
replaces the loose "roadmap" section of `SYSTEM.md` (which is preserved as the
system description). Each milestone has a delegatable brief in `tasks/`.

Guiding principle from the review:

> Do not invest heavily in a better optimizer until the evaluator is correct
> across several build archetypes and can be benchmarked on known-optimum
> instances.

Status legend: ✅ done — 🔶 done, useful approximation — ⬜ not started.
Reviewer's original numbering is preserved (1-20) so the review maps 1:1;
supplementary milestones are A and B. Tasks M2 (three-family RR) and M3
(conversion order) are already committed — no briefs exist for them.

## The three changes to make immediately

1. **Hashing + parser coverage first** (M1). v1.3.0.2 introduced new
   templates/fields (`Skill_WPAttack_Radius`, `% Total Resist`,
   `% Crowd Control Resist`, channeling defensive attributes, fixed-order
   skill-modifier loading, new loot tables); a parser that silently ignores
   a new field produces plausible but wrong builds. The loaded data must be
   identified by ARZ/ARC hashes, not a displayed version string.
2. **Damage ledger + archetype matrix as a hard gate** (M4, M5) before any
   exact search (M8). Without it we risk solving Grenado perfectly while
   being structurally wrong for WPS, DoT, pets, retaliation, shapeshift.
3. **Benchmarking + incremental evaluation before ALNS** (M9, M12). Without
   known optima and cheap delta evaluation, ALNS "feels better" while merely
   producing different builds.

## Phases

- **Phase 0 — Evaluator truth**: M1, M4, M5, M6, M7. Hard gate: Phase 0 must
  pass before M8 starts (exact allocator marginals are only as good as the
  evaluator).
- **Phase 1 — Exact local search + measurement**: M8, M9, M10, M11, M12,
  A, B.
- **Phase 2 — Whole-build search**: M13 (ALNS), M14 (optional CP-SAT repair).
- **Phase 3 — Content robustness**: M15, M16, M17, M18, M19, M20.
- **Phase 4 — M21: live validation and full-scale convergence** (current).
  All 20 milestones + A + B are merged. The review's verdict: 0.00% gap on
  the 17 bounded instances proves the search recovers the evaluator's
  optimum on bounded spaces — it does NOT yet prove the evaluator matches
  the game across live builds, or that full-scale real-data searches are
  converged. Phase 4 stops architecture growth and validates/calibrates.

  Two tracks:
  - **Track A (autonomous)**: tooling + compute that needs no game access —
    convergence study, Pareto-diverse search, oracle instrumentation,
    fuzz/differential harnesses, capture-ingestion tooling, mechanics
    matrix skeleton. Parallelizable.
  - **Track B (owner-in-the-loop)**: anything needing live-game captures,
    play-testing, or observed values — the capture campaign, survival
    encounter runs, roll observations, community builds. Blocked on the
    owner; briefs contain the exact protocols and templates.

  **Two gates** (fail-closed: unattended work must not fabricate or infer
  empirical data, and must not call itself "done" without owner input):

  - **M21-E (engineering complete)**: all five branches integrated into
    `m21/integration` with every merge gate green; tooling, manifests,
    study runner, Pareto diversity, fuzzing complete; long-budget studies
    run; reports generated; no fabricated empirical data. Promoted to
    `main` only after the orchestrator inspects the final summary.
  - **M21-V (live validation complete)**: eleven-state capture bundle
    ingested; multiplier resolved, OR narrowed to explicitly named
    unresolved terms (no fitted residual constant permitted); observed
    roll corpus analyzed; GrimTools differential tests completed; encounter
    calibration completed; confidence matrix updated from observations.
    This gate needs the owner and cannot be closed unattended.

## Milestones

| # | Milestone | Status | Dependencies | Brief |
|---|-----------|--------|--------------|-------|
| 1 | Extractor provenance + schema-coverage report | ⬜ | — | `tasks/m01-extractor-coverage.md` |
| 2 | Three-family RR + conditional eligibility | ✅ | — | — |
| 3 | Conversion order (fixtures retained) | ✅ | — | — |
| 4 | Damage ledger + controlled tooltip audit | ⬜ | M1 (soft) | `tasks/m04-damage-ledger.md` |
| 5 | Archetype evaluator matrix (10 archetypes) | ⬜ | M4 (hard gate) | `tasks/m05-archetype-matrix.md` |
| 6 | Toggle reserve, upkeep, burst/sustained energy | ⬜ | — | `tasks/m06-energy-model.md` |
| 7 | Correct isolated cooldown-reset rate (rotation-marked) | ⬜ | — | `tasks/m07-reset-rate.md` |
| 8 | Exact mastery/skill/attribute allocator (incl. requirements, breakpoints, weapon swap) | ⬜ | M4, M5, M6, M7 | `tasks/m08-exact-allocator.md` |
| 9 | Search benchmark harness + exact small-instance solver | ⬜ | M8 | `tasks/m09-benchmark-harness.md` |
| 10 | Devotion final-layout add/remove search | ✅ | M4, M5 | `tasks/m10-devotion-layout.md` |
| 11 | Ascended-affix legality + imported/min/max rolls | ⬜ | M1 | `tasks/m11-rolls-ascended.md` |
| 12 | Incremental evaluation, caching, contribution provenance | ⬜ | M9 | `tasks/m12-incremental-eval.md` |
| 13 | Multi-slot ALNS (small initial operator set) | ⬜ | M5, M6, M8, M9, M10, M11, M12, A, B | `tasks/m13-alns.md` |
| 14 | Optional CP-SAT repair (demonstrated bottlenecks only) | ⬜ | M9, M13 | `tasks/m14-cp-sat-repair.md` |
| 15 | Target ensembles + robust objectives + separate clear score | ⬜ | M5 | `tasks/m15-target-ensembles.md` |
| 16 | Rotation scheduler + rotation-aware proc/devotion binding | ⬜ | M7, M15, A | `tasks/m16-rotation-scheduler.md` |
| 17 | Scenario-based survival + circuit breakers | ⬜ | M6, M15, M16 | `tasks/m17-scenario-survival.md` |
| 18 | Pareto archive + user-facing presets | ⬜ | M15, M17 | `tasks/m18-pareto-archive.md` |
| 19 | Construction/respec path, then leveling support | ⬜ | M10 | `tasks/m19-respec-path.md` |
| 20 | Exact seed-to-roll reconstruction | ⬜ | M11 | `tasks/m20-seed-rolls.md` |
| A | Button-burden complexity model (replaces `--actives`) | ✅ | M9 | `tasks/ma-button-burden.md` |
| B | Explainability / ablation reports | ✅ | M8, M10, M12 | `tasks/mb-explainability.md` |
| 21a | Capture campaign + tooltip-multiplier resolution + roll corpus + mechanics matrix | ⬜ (B) | game access | `tasks/m21-capture-campaign.md` |
| 21b | Long-budget real-data convergence study (8 archetypes × 6 budgets × 20-30 seeds) | ⬜ (A) | bench infra | `tasks/m21-convergence-study.md` |
| 21c | Objective-diverse Pareto search (parallel scalarized ALNS chains + target-cell repair) | ⬜ (A) | M13, M18 | `tasks/m21-pareto-diversity.md` |
| 21d | Oracle usefulness instrumentation (real-data trap/closure metrics) | ⬜ (A) | M14 | `tasks/m21-oracle-instrumentation.md` |
| 21e | Survival scenario calibration (versioned scenario data + encounter runs) | ⬜ (A/B) | M17 | `tasks/m21-survival-calibration.md` |
| 21f | Cross-build differential testing + build-level fuzzing (quality gates) | ⬜ (A/B) | M4, M12 | `tasks/m21-differential-fuzzing.md` |
| M21-E | Engineering-complete gate (all five branches + gates + studies + reports) | ⬜ | 21a-21f (A parts) | see gates |
| M21-V | Live-validation-complete gate (captures, multiplier, rolls, GT, encounters, matrix) | ⬜ (owner) | 21a-21f (B parts) | see gates |

## Reclassifications (from review)

- **Ulzuin's Chosen / reset (M7)**: current `1/(1-q)` counts expected casts
  in a reset chain but overestimates sustained throughput (ignores cast
  animation/action occupancy). Status now: ✅ reset-chain count, 🔶 sustained
  rate approximation, ⬜ rotation-aware scheduling. M7 fixes the isolated
  rate to `q·a + (1-q)·max(C, a)` per cycle.
- **Weapon swap**: the 14-slot model represents one active set. Either model
  the secondary weapon set or explicitly mark it unsupported — decided in M8.
- **"Leveling path" renamed**: M19 is a devotion construction/respec sequence
  first; full leveling (gear availability, faction access, temporary builds)
  is explicitly out of scope for it.

## Dependency map

```
M1 ──┬─→ M4 ──(gate)→ M5 ──┬─→ M8 ─→ M9 ──┬─→ M12 ──→ M13 ─→ M14
     ├─→ M11 ──────────────┼─→ M10 ────────┤         ↑  ↑  ↑
     └─→ M20               │                ├─→ A ────┘  │  │
                           ├─→ M15 ──→ M16 ─┼────────────┘  │
                           │            ↓   └─→ B ──────────┘
                           └─→ M6 ──→ M17 ──┘                │
                            ↑         ↑                      │
                           M7 ────────┴──────────────────────┘
```

Edge rationale (the nontrivial ones):

- **M1 → M4/M11/M20**: hashed data provenance is required before tooltip
  audits can be attributed to a data version, before roll data can be
  validated, and before "do-now" rolls land.
- **M1 → M5**: coverage report tells us which archetype mechanics the parser
  silently drops (e.g. `Skill_WPAttack_Radius`, `% Total Resist`).
- **M4 → M5**: each archetype fixture uses the ledger methodology (controlled
  deltas, not totals).
- **M5 → M8, M13, M15**: evaluator must be archetype-correct before exact
  allocator marginals, before ALNS produces final builds, and before
  multi-target scoring reuses the same evaluation paths.
- **M6 ∥ M7, both → M8**: energy and rate must be right before the allocator
  solves skill/attribute budgets over them.
- **M8 → M9**: the harness benchmarks the exact allocator as its first
  subject; known optima come from the ledger-validated fixtures (M4/M5).
- **M9 → M12 → M13**: ALNS is only justified if the harness shows the
  current coordinate search plateauing on the small instances; M12 gives
  ALNS the cheap delta evaluation it needs.
- **M10 ∥ M8**: devotion layout search is independent of the skill/attribute
  allocator; both feed M13 (devotion-region + skill-branch destroy
  operators).
- **A → M13, M16**: button-burden becomes a constraint/objective before ALNS
  (so `low-button-count` repair is defined) and gets refined by the rotation
  scheduler.
- **B → M13**: ablation reports land before the search overhaul so evaluator
  bugs surface early ("nonsensical explanations expose incorrect source
  attribution quickly").
- **M15 → M16 → M17 → M18**: robust objectives come first (so the search
  stops exploiting single-target profiles), then rotation, then survival,
  then the archive that aggregates them.
- **M11 → M13**: ascended-affix legality is a search-space constraint and
  must be in before ALNS; **M11 → M20**: imported rolls are the validation
  data for seed reconstruction.

Critical path: M1 → M4 → M5 → M8 → M9 → M12 → M13 → M14 → M16 → M17 → M18.

## Archetype validation matrix (M5)

| Fixture | Main mechanic |
|---------|---------------|
| Grenado | Zero-WD cooldown caster |
| Spam caster | Cast-speed-limited skill |
| AAR | Channeled skill |
| Fire Strike / Cadence | Default attack replacer |
| DAR + several WPS | Weapon-pool distribution (renormalization when total > 100%) |
| Bleed/poison build | DoT stacking and duration (independent per source) |
| Pet build | Player/pet stat separation |
| Retaliation build | Retaliation and RATA |
| Berserker build | Shapeshift/form state |
| Cooldown rotation | Multiple interacting casts |

These are distinct evaluation paths, not cosmetic variants.

## References (from the review)

1. https://forums.crateentertainment.com/t/grim-dawn-version-v1-3-0-0-hotfixes/155979/1 — v1.3.0.x patch notes (current: v1.3.0.2 Hotfix 2).
2. https://www.grimdawn.com/guide/gameplay/combat/ — WPS renormalization, DoT stacking, reset/attack mechanics.
3. https://www.grimdawn.com/guide/character/character-basics/ — secondary weapon set.
4. https://forums.crateentertainment.com/t/changelog-monitor-july-3/151011 — v1.3 UI roll-range display, Shattered Realm changes.
5. https://developers.google.com/optimization/cp/cp_solver — CP-SAT (integer constraints; cannot directly represent the nonlinear DPS model).
6. https://pubsonline.informs.org/doi/epdf/10.1287/trsc.1050.0135 — ALNS (adaptive operator selection; start with few operators).
7. https://www.grimdawn.com/guide/character/item-skills/ — item-skill categories (rotation/emergency/aura) for the button-burden model.

## Delegation protocol

Each `tasks/` brief is self-contained for a subagent: context, dependencies
(what to read first), scope, non-goals, acceptance criteria, files,
verification commands, and "report back" requirements. Subagents MUST read
`SYSTEM.md`, `OPTIMIZER_PROGRESS.md` (semantic-change changelog — add an
entry per milestone), and the brief before touching code. Work is released
in dependency order; milestones marked as a gate block downstream briefs.
