# M21 Historical Report

Status: HISTORICAL. This report records the 2026-08-12 M21 integration
checkpoint. M21-V was still open at that checkpoint; use the current M23
reports for present status.

Date: 2026-08-12. Branch: m21/integration. Updated after the capture campaign and the D1/D2 fixes.

This report separates verified combat semantics, capture-calibrated mechanics, evaluator-only assumptions, measured search-performance improvements, and remaining fidelity risks. It does not claim convergence or game fidelity where no evidence exists.

## 1. What this round integrated

All work merged to m21/integration in the fixed order D -> C -> M21d -> E, then M20, the fixture re-pin, and the capture-driven fixes.

| Milestone | Commit | Content |
|---|---|---|
| D/M21c repairs | ca87315 | Balanced normalization direction, armor-after-resistance (8 sites), channeled DoT rate, source-aware leech, shield block recovery, transactional archive insert, durable checkpoints, frontier repair, Dirichlet fix, epsilon-scaled bias |
| D acceptance | 8906a8d | 3-tier evidence: smoke plus three 300 s real-data runs |
| C/M21b contracts | 3a6c717 | Study module: incremental budgets 1/4/10/45/240/600, confidence manifests, lineage fingerprints, atomic writes |
| M21d | a5fc16e | Oracle usefulness telemetry: counters, decision table, leftover agree-rate |
| E/M21f | f9ca037 | Mutation engine (8 classes), gdmm mutate, fuzz harness: 9 invariants plus 5 metamorphic checks |
| M20 | c1994ff | GDIA seed-roll engine port: MINSTD plus jitter and draw order, corpus predictions |
| Fixture re-pin | 94429d3 | Re-pin to steam-build-24619876, build registry, gdmm fixtures repin, pet spawn type fix |
| Study wiring | f61da02 | gdmm study runner, 8 predeclared instances, --report-oracle, SIGINT exit-130, resume |
| Roll validation | 916a834 | 11-item validation set: 121/121 tooltip lines match; total-damage scaling fix |
| Scale-aware corpus | 895879b | Corpus triples carry scaled bounds (attributeScalePercent); capture-rolls ingests tooltip values |
| GT builds | 2de36eb | 3 GrimTools builds resolved to specs (Zealot, Dervish, Warder) |
| Encounter capture | 8345232 | Beronath capture (2 fights, 95-row event log) plus first model-vs-observation comparison |
| fold_sources fix | b9d6882 | Provenance attribution reconciles exactly (D2) |
| Study warm-start | 3aba38e | Seed injection plus init budget cap (D1) |
| Pet base attack | e16b7eb | Pet basic attack = innate record, not the weapon-pool; pet_dps 1862.6 -> 1317.4 |

Gate state on the final tree: fmt clean; clippy only pre-existing warnings; fast suite 546/546; full suite 588/588 (4 skips); doc tests green; tree clean.

## 2. Verified combat semantics (regression-pinned)

- Physical mitigation order: resistance before armor, at all eight call sites. Worked example pinned: 1000 phys / 50% resist / 400 armor / 100% absorption = 100, not 300.
- Balanced selection and bias steer minimized dimensions (buttons, APM, farm) correctly. Orientation is epsilon-scaled.
- Channeled DoT application rate = hold fraction x ticks/sec. The rate does not depend on damage magnitude.
- Source-aware life leech: DoTs never leech. Eligibility is per source. One common output feeds survival, rotation, the allocator fast path, and the diverse fast ranking.
- Shield block recovery: renewal-process correction. Block rate = p x landed / (1 + p x landed x recovery). Burst variance is documented as approximate.
- Archive invariants: cap never exceeded. Representative replacement has net length change 0 and no eviction. New-cell dominance causes no spurious eviction. Evicted-cap 0 is safe.
- Checkpoint durability: temp file, fsync, atomic rename, parent sync. Fault-injection tested.
- Pet spawns: both Skill_SpawnPet and Skill_TargetedSpawnPet resolve.
- Warm-start seeding: the injected build cannot bypass constraints (spend, legalize, level pin, full constraint report).
- Init budget cap: a capped warm-up becomes the starting incumbent and the search loop runs the remaining budget.

## 3. Capture-calibrated mechanics (NEW — this round's captures)

- Roll engine: validated against 12 live-game items (121/121 tooltip lines, including base-record jitter, rare affix jitter, and scaling). One engine bug found and fixed: offensiveTotalDamageModifier IS scaled by attributeScalePercent (Signet: 24 x 1.3 = 31). The amulet oracle (60/38/23) is green and range-confirmed [56-72]/[35.2-44.8]/[19.4-24.6] on scaled bounds. The corpus triples now carry scale-aware bounds, so capture-rolls ingests game tooltip values (3 observed, 97 short of the analysis threshold).
- Pet tooltip (summon 16): +180% to All Damage chain confirmed. The model's base attack read the wrong record (weapon-pool slash01 instead of the innate "Thorned Claws"); corrected, pet_dps 1862.6 -> 1317.4, matching the capture. GrimTools' pet engine independently agrees (innate x 2.8).
- GT builds: 3 specs at fixtures/gt-builds/ (Zealot 5,698 DPS, Dervish 13,469, Warder 26,615 incl. pet). Gaps documented: pet sub-skills, dual-wield off-hands, unique affixes. These are the differential instances for in-game checks.
- Archetype regression rows: locked per build in fixtures/registry.json. A build mismatch fails with an actionable re-pin message.

## 4. Survival calibration (first real encounter row)

The Beronath capture (video-derived, lower-bound, source attribution unverified) produced the first model-vs-observation comparison (evidence/encounter-first-comparison.md):

| Term | Model | Observed | Verdict |
|---|---|---|---|
| Max HP | 12006 | 12119 | CLOSE (-0.9%) |
| Base recovery | 1454/s (VF on) | ~372/s modal | FAR |
| Attack-linked sustain | 0/s | ~770/s pulses | FAR |
| Lethal burst magnitude | burst99 11544 | >= 11825 | CLOSE |
| Lethal burst time-scale | spread over 3 s | inside 0.25 s | FAR (death: model says survives) |
| TTW no-heal | 21 s | 17.5 s | CLOSE (1.2x) |
| TTW with sustain | 300 s capped | 17.5 s | FAR |

The two calibration targets for M21e: burst window semantics (the model spreads a lethal burst over 3 s; the game delivered it in 0.25 s) and sustain composition (model all-regen, game mostly pulses). Owner questions: Vindictive Flame state during the fight, and the source of the ~770 HP/s pulses.

## 5. Evaluator-only assumptions and model gaps

- Pet special attacks (Ground Slam) and pet retal DPS remain unmodeled. A future capture of the Ground Slam section would pin them.
- Onslaught and Fangs of Asterkarn: no implementation.
- Clear metric: geometric multiplier. It does not model pack time-to-kill, travel, or shotgun rules.
- Conversion semantics: the skill-side percentage assertion (build.rs:5102) conflicts with the official guide. It needs a focused capture.
- Survival scenarios: six synthetic scenarios. Their magnitudes are qualitative. The Beronath row is the first real reference.
- Execution constraints: instantCast, charges, cast-while-moving, animation locks, energy starvation not fully modeled.
- Encounter attacker profile: Beronath's OA/cadence/per-type split is unmeasurable from video. Needs telemetry.

## 6. Defects found by M21f and this round (status)

1. fold_sources modifier-level attribution: FIXED (D2). Per-source sums reconcile exactly on the pinned build; the fuzz corpus gates are lifted (2506 builds, zero failures).
2. Static vs rotation attack-speed display divergence: documented, deferred (D3). The equivalence domain is explicit in check_static_rotation.
3. Static plain rate ignores the cast/animation gate: documented, deferred (D3).
4. Roll engine offensiveTotalDamageModifier scaling: FIXED (game-validated).
5. Pet base attack record: FIXED (capture-validated).

## 7. Measured search-performance improvements

- Balanced-bounds precomputation (d96dbc6): the quadratic per-entry bounds scans became a single pass per dimension.
- Init budget cap + warm-start seeding (3aba38e): real-data chains now reach the search loop. Smoke: 0 iterations at 300 s before; 10-28 iterations per chain at 20 s after; stage-2 seeded chains improve (best 910.80 -> 1457.39 on the 1,5 s study).
- Still deferred until representative profiling: archive indexes, instance-conditioned operator no-ops, shared folded evaluation, channel-based submission, hypervolume allocation reuse.

## 8. Remaining fidelity risks and open decisions

- D1 closed, D2 closed, D3 documented (deferred by decision), D4 closed by the roll validation.
- Long study execution: the runner is ready (warm-start proven, init capped). The owner decides when to run the full budget schedule; the init-eats-budget risk is resolved but the 300 s re-runs should confirm search-phase archive inserts.
- M21e calibration: burst window semantics and sustain composition are the next model work, driven by the Beronath row.
- Roll engine: the validation set can grow with more item captures; the Dmg/Def draw order is now game-validated on the captured items.
- Owner capture campaign, remaining: GrimTools in-game checks (load Zealot/Dervish/Warder, screenshot the character sheet), pet Ground Slam tooltip, Vindictive Flame state note for future encounters.
- M21-V gate: open by design. It needs owner input. main is NOT promoted.
