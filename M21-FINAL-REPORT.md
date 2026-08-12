# M21 Final Report

Date: 2026-08-12. Branch: m21/integration. This report separates verified combat semantics, capture-calibrated mechanics, evaluator-only assumptions, measured search-performance improvements, and remaining fidelity risks. It does not claim convergence or game fidelity where no evidence exists.

## 1. What this round integrated

All work merged to m21/integration in the fixed order D -> C -> M21d -> E, then M20 and the fixture re-pin.

| Milestone | Commit | Content |
|---|---|---|
| D/M21c repairs | ca87315 | Balanced normalization direction, armor-after-resistance (8 sites), channeled DoT rate, source-aware leech, shield block recovery, transactional archive insert, durable checkpoints, frontier repair, Dirichlet fix, epsilon-scaled bias |
| D acceptance | 8906a8d | 3-tier evidence: smoke + three 300 s real-data runs, archives + journals committed |
| C/M21b contracts | 3a6c717 | Study module: incremental budgets 1/4/10/45/240/600, confidence manifests, lineage fingerprints, atomic writes |
| M21d | a5fc16e | Oracle usefulness telemetry: counters, decision table, leftover agree-rate |
| E/M21f | f9ca037 | Mutation engine (8 classes), `gdmm mutate`, fuzz harness: 9 invariants + 5 metamorphic checks |
| M20 | c1994ff | GDIA seed-roll engine port: MINSTD + jitter + draw order; corpus predictions |
| Fixture re-pin | 94429d3 | Re-pin to steam-build-24619876; build registry; `gdmm fixtures repin`; pet spawn type fix |
| Study wiring | f61da02 | `gdmm study` runner, 8 predeclared instances, `--report-oracle`, SIGINT exit-130, resume |

Gate state on the final tree: fmt clean; clippy has only the pre-existing `allocator.rs:2176` warning; fast suite 535/535; full suite 574/574 (6 pre-existing skips); doc tests clean; tree clean.

## 2. Verified combat semantics (regression-pinned)

- Physical mitigation order: resistance before armor, at all eight call sites. Worked example pinned: 1000 phys / 50% resist / 400 armor / 100% absorption = 100, not 300.
- Balanced selection and bias steer minimized dimensions (buttons, APM, farm) correctly; epsilon-scaled orientation.
- Channeled DoT application rate = hold fraction x ticks/sec, independent of damage magnitude.
- Source-aware life leech: DoTs never leech; eligibility per source; one common output across survival, rotation, allocator fast path, diverse fast ranking.
- Shield block recovery: renewal-process correction; block rate = p x landed / (1 + p x landed x recovery); burst variance documented as approximate.
- Archive invariants: cap never exceeded; representative replacement has net length change 0 and no eviction; new-cell dominance causes no spurious eviction; evicted-cap 0 is safe.
- Checkpoint durability: temp file, fsync, atomic rename, parent sync; fault-injection tested.
- Pet spawns: both Skill_SpawnPet and Skill_TargetedSpawnPet resolve; pinned pet row unchanged at 1862.6 on build 24619876 (data byte-identical across the update; verified against the old store cache).

## 3. Capture-calibrated mechanics

- Grenado skill damage: M4 capture pins the rows.
- Archetype regression rows: locked per build, now keyed in fixtures/registry.json; the installed build must match a pinned build or the tests fail with an actionable re-pin message.
- Roll engine (M20): ported from GDIA (MIT). Char-store draw validated against the fixture: 38/38. Dmg/Def store draw order NOT validated: the manifest oracle (47/38/21) mismatches the port (60/38/23). The oracle test is kept red as ignored evidence. The manifest provenance ("values chosen inside the data-defined ranges") is ambiguous and needs owner clarification; one fresh in-game tooltip capture of the amulet (seed 344955278) settles the draw order.

## 4. Evaluator-only assumptions and model gaps (confidence manifest levels)

- Pet model: constant-rate approximation; pet %-bonus composition (raven innate +180%, ring +32%) awaits an in-game pet-tooltip capture. Boss (Monster-type) targeted spawns use per-level chains not modeled.
- Onslaught/Fangs of Asterkarn: no implementation.
- Clear metric: geometric multiplier; does not model pack TTK, travel, shotgun rules.
- Conversion semantics: the skill-side percentage assertion (build.rs:5102) conflicts with the official guide; needs a focused capture.
- Survival scenarios: six synthetic scenarios; magnitudes qualitative. Absolute TTW is not trustworthy; relative ranking is the first gate (M21e).
- Execution constraints: instantCast, charges, cast-while-moving, animation locks, energy starvation not fully modeled.
- Roll engine Dmg/Def draw order (see section 3).
- Warm-start seed injection: the study runner records the parent best but does not inject it (no seeding API). Long study runs need this before their convergence signals are meaningful.

## 5. Defects found by M21f (pinned, not silently fixed)

1. `ledger::fold_sources` folds allocated modifiers at level 0 instead of full-build level; breaks `why`/`explain` attribution on most real builds. Pinned as ignored evidence; the fix is small and queued as an owner decision.
2. Static evaluation uses the unadjusted attack-speed sheet; the rotation uses the adjusted sheet. Pinned; equivalence domain documented.
3. Static plain rate ignores the cast/animation gate (rate = 1/cooldown, physically impossible cadence on cast-locked skills). Pinned; equivalence domain documented.

## 6. Measured search-performance improvements

- Balanced-bounds precomputation: the quadratic per-entry bounds scans in `weighted_best` are a single pass per dimension (d96dbc6).
- The remaining deferred items (archive indexes, instance-conditioned operator no-ops, shared folded evaluation, channel-based submission, hypervolume allocation reuse) are NOT done; they await representative profiling.

## 7. Remaining fidelity risks and open decisions

- Init consumes the whole real-data budget: all three 300 s runs showed `candidates 0 iters 0`; the archive holds init-phase inserts only. The study's budget arithmetic is correct, but every long row will be init-only until init is capped or reduced. This is the largest search-effectiveness risk.
- Roll oracle provenance: owner clarification or one fresh capture (section 3).
- fold_sources fix: owner decision (section 5).
- Static/rotation equivalence: owner decision on whether to change static semantics (wide blast radius; the equivalence domain is now explicit).
- Seed injection for warm-start: owner decision before long study runs (section 4).
- Owner capture campaign: roll observations (now a validation set, not the data source), GrimTools links, encounter runs, pet tooltip, one amulet tooltip.
- M21-V gate: open by design; needs owner input. main is NOT promoted.
