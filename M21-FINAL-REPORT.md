# M21 Final Report

Date: 2026-08-12. Branch: m21/integration.

This report separates verified combat semantics, capture-calibrated mechanics, evaluator-only assumptions, measured search-performance improvements, and remaining fidelity risks. It does not claim convergence or game fidelity where no evidence exists.

## 1. What this round integrated

All work merged to m21/integration in the fixed order D -> C -> M21d -> E, then M20 and the fixture re-pin.

| Milestone | Commit | Content |
|---|---|---|
| D/M21c repairs | ca87315 | Balanced normalization direction, armor-after-resistance (8 sites), channeled DoT rate, source-aware leech, shield block recovery, transactional archive insert, durable checkpoints, frontier repair, Dirichlet fix, epsilon-scaled bias |
| D acceptance | 8906a8d | 3-tier evidence: smoke plus three 300 s real-data runs, archives and journals committed |
| C/M21b contracts | 3a6c717 | Study module: incremental budgets 1/4/10/45/240/600, confidence manifests, lineage fingerprints, atomic writes |
| M21d | a5fc16e | Oracle usefulness telemetry: counters, decision table, leftover agree-rate |
| E/M21f | f9ca037 | Mutation engine (8 classes), gdmm mutate, fuzz harness: 9 invariants plus 5 metamorphic checks |
| M20 | c1994ff | GDIA seed-roll engine port: MINSTD plus jitter and draw order, corpus predictions |
| Fixture re-pin | 94429d3 | Re-pin to steam-build-24619876, build registry, gdmm fixtures repin, pet spawn type fix |
| Study wiring | f61da02 | gdmm study runner, 8 predeclared instances, --report-oracle, SIGINT exit-130, resume |

Gate state on the final tree: fmt clean. Clippy has only the pre-existing allocator.rs:2176 warning. Fast suite 535/535. Full suite 574/574 (6 pre-existing skips). Doc tests clean. Tree clean.

## 2. Verified combat semantics (regression-pinned)

- Physical mitigation order: resistance before armor, at all eight call sites. Worked example pinned: 1000 phys / 50% resist / 400 armor / 100% absorption = 100, not 300.
- Balanced selection and bias steer minimized dimensions (buttons, APM, farm) correctly. Orientation is epsilon-scaled.
- Channeled DoT application rate = hold fraction x ticks/sec. The rate does not depend on damage magnitude.
- Source-aware life leech: DoTs never leech. Eligibility is per source. One common output feeds survival, rotation, the allocator fast path, and the diverse fast ranking.
- Shield block recovery: renewal-process correction. Block rate = p x landed / (1 + p x landed x recovery). Burst variance is documented as approximate.
- Archive invariants: cap never exceeded. Representative replacement has net length change 0 and no eviction. New-cell dominance causes no spurious eviction. Evicted-cap 0 is safe.
- Checkpoint durability: temp file, fsync, atomic rename, parent sync. Fault-injection tested.
- Pet spawns: both Skill_SpawnPet and Skill_TargetedSpawnPet resolve. The pinned pet row is unchanged at 1862.6 on build 24619876. The data is byte-identical across the update, verified against the old store cache.

## 3. Capture-calibrated mechanics

- Grenado skill damage: the M4 capture pins the rows.
- Archetype regression rows: locked per build, keyed in fixtures/registry.json. The installed build must match a pinned build. On mismatch, the tests fail with an actionable re-pin message.
- Roll engine (M20): ported from GDIA (MIT). The Char-store draw is validated against the fixture: 38/38. The Dmg/Def store draw order is NOT validated. The manifest oracle (47/38/21) mismatches the port (60/38/23). The oracle test is kept red as ignored evidence. The manifest provenance ("values chosen inside the data-defined ranges") is ambiguous and needs owner clarification. One fresh in-game tooltip capture of the amulet (seed 344955278) settles the draw order.

## 4. Evaluator-only assumptions and model gaps (confidence manifest levels)

- Pet model: constant-rate approximation. The pet %-bonus composition (raven innate +180%, ring +32%) awaits an in-game pet-tooltip capture. Boss (Monster-type) targeted spawns use per-level chains not modeled.
- Onslaught and Fangs of Asterkarn: no implementation.
- Clear metric: geometric multiplier. It does not model pack time-to-kill, travel, or shotgun rules.
- Conversion semantics: the skill-side percentage assertion (build.rs:5102) conflicts with the official guide. It needs a focused capture.
- Survival scenarios: six synthetic scenarios. Their magnitudes are qualitative. Absolute time-to-death is not trustworthy. Relative ranking is the first gate (M21e).
- Execution constraints: instantCast, charges, cast-while-moving, animation locks, energy starvation not fully modeled.
- Roll engine Dmg/Def draw order (see section 3).
- Warm-start seed injection: the study runner records the parent best but does not inject it (no seeding API). Long study runs need this before their convergence signals are meaningful.

## 5. Defects found by M21f (pinned, not silently fixed)

1. `ledger::fold_sources` folds allocated modifiers at level 0 instead of full-build level. It breaks `why` and `explain` attribution on most real builds. It is pinned as ignored evidence. The fix is small and queued as an owner decision.
2. Static evaluation uses the unadjusted attack-speed sheet. The rotation uses the adjusted sheet. It is pinned. The equivalence domain is documented.
3. Static plain rate ignores the cast or animation gate (rate = 1/cooldown). On cast-locked skills this cadence is physically impossible. It is pinned. The equivalence domain is documented.

## 6. Measured search-performance improvements

- Balanced-bounds precomputation: the quadratic per-entry bounds scans in `weighted_best` became a single pass per dimension (d96dbc6).
- The remaining deferred items are NOT done: archive indexes, instance-conditioned operator no-ops, shared folded evaluation, channel-based submission, hypervolume allocation reuse. They await representative profiling.

## 7. Remaining fidelity risks and open decisions

- Init consumes the whole real-data budget. All three 300 s runs showed `candidates 0 iters 0`. The archive holds init-phase inserts only. The study's budget arithmetic is correct. Every long row will be init-only until init is capped or reduced. This is the largest search-effectiveness risk.
- Roll oracle provenance: owner clarification or one fresh capture (section 3).
- fold_sources fix: owner decision (section 5).
- Static or rotation equivalence: owner decision on whether to change static semantics. The blast radius is wide. The equivalence domain is now explicit.
- Seed injection for warm-start: owner decision before long study runs (section 4).
- Owner capture campaign: roll observations (now a validation set, not the data source), GrimTools links, encounter runs, pet tooltip, one amulet tooltip.
- M21-V gate: open by design. It needs owner input. main is NOT promoted.
