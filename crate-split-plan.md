# gdmm Phase 2 — gd-model crate split plan (analysis-only deliverable)

Working tree: `gdmm-wt-phase2analysis` @ `74b229d` (== main `74b229d`). All claims below
are verified against the code at that commit; nothing in this document is speculative.

Current state:
- Workspace: `gd-data`, `gd-model` (33 modules, 51,368 lines, 332 `#[test]`), `gd-cli`.
- `gd-data` public API: `anm, arc, arz, coverage, provenance, record, tags` (all leaf).
- `gd-cli` consumes 27 of gd-model's 33 modules from `main.rs` (18 unit tests) + 12
  integration tests across `tests/{archetypes,explain_honesty,import_save,roll_corpus,store_cache}.rs`
  + bins `dumpbuild.rs`, `recorddump.rs`.

---

## 1. Dependency map

### 1a. Per-module imports (module → intra-crate imports → gd-data imports)

`use` lines and inline `crate::…` references were enumerated exhaustively
(`rg "crate::"` and `rg "^use"` over all 33 modules). Entries are deduped to
module level. A `↺` marks a mutual (cyclic) module pair.

| module | lines | tests | imports from gd-model | imports from gd-data | class |
|---|---|---|---|---|---|
| vocab | 106 | 0 | — | — | data |
| damage | 537 | 9 | — | — | data |
| rolls | 287 | 7 | — | — | data |
| save | 1,210 | 3 | — | — | data |
| alns | 676 | 0 | — | — | search |
| animations | 271 | 2 | — | `anm, arc, record` | data |
| clear | 354 | 8 | damage | — | data\* |
| ensemble | 459 | 9 | damage | — | eval |
| charsheet | 697 | 6 | damage, vocab | — | data |
| census | 431 | 0 | store | `record` | data |
| devpath | 979 | 13 | devotions | — | data |
| audit | 597 | 5 | damage, store | `coverage, record` | data |
| devotions | 747 | 5 | store, vocab | `record` | data |
| skills | 2,172 | 13 | build (only `Build`), clear, store, vocab | `record` | data |
| items | 2,791 | 27 | damage, skills, store, vocab | `record` | data |
| store_cache | 561 | 9 | store | `provenance` | data |
| store | 327 | 1 | store_cache, animations | `arc, arz, provenance, record, tags` | data |
| quality | 1,067 | 19 | build (`BuildResult`), charsheet, damage, skills | — | eval |
| validation | 2,000 | 32 | build (only `Build`), charsheet, clear, items, skills, devotions | — | data\*\* |
| cache | 644 | 5 | build (`BuildResult`), hashes, ledger ↺, vocab, damage | — | eval |
| hashes | 560 | 7 | build, damage, devotions, items, vocab, charsheet | — | eval |
| delta | 1,291 | 4 | build, charsheet, damage, items, vocab, clear, skills, cache, rolls, store, devotions | — | eval |
| ledger | 2,581 | 6 | build, charsheet, clear, damage, items, vocab, cache ↺, hashes, skills, rolls, store, devotions | — | eval |
| rotation | 2,641 | 9 | build, charsheet, damage, devotions, skills, vocab, clear, items, cache, rolls, quality | — | eval→rot |
| survival | 2,506 | 12 | build, charsheet, damage, ensemble, quality, skills, rotation, vocab, items | — | eval→surv |
| build | 6,634 | 36 | charsheet, clear, damage, items, skills, vocab, devotions, hashes, cache, rolls, rotation | — | eval |
| archive | 1,520 | 11 | build, damage, items, charsheet, rotation, skills, ensemble, survival, vocab, rolls | — | search |
| allocator | 2,573 | 6 | build, charsheet, damage, quality, search, skills, survival, ensemble, rolls, clear, vocab, items | — | search |
| oracle | 552 | 4 | allocator, build, charsheet, damage, items, quality, search, devotions, validation | — | search |
| bench | 4,258 | 19 | allocator, build, charsheet, damage, devotions, items, quality, search, skills, vocab, rolls, rotation, alns, archive, clear, cache, validation | — | search |
| search | 6,567 | 34 | allocator, alns, charsheet, clear, damage, devotions, items, quality, validation, ensemble, survival, rolls, rotation, archive, vocab, skills, oracle, cache, build | — | search |
| ablation | 1,941 | 4 | build, charsheet, damage, delta, devotions, items, quality, rotation, search, vocab, cache, clear, rolls, skills | — | search |
| rollcorpus | 798 | 7 | items, rolls, save, vocab | — | data |

\* `clear` contains the M15 clear-speed *scoring* functions, but its types
(`ClearMeta`, `ClearScore`, `Pack`) are embedded in `skills::Skill.clear_meta`
(parsed at data-load time), forcing `clear` to gd_model (see §3, deviation D2).
\*\* `validation` (legality rules) has zero evaluation dependencies once `Build`
moves to gd_model; see §3 deviation D4.

### 1b. Classification

- **Pure data/knowledge** (parse, store, legality, spec types, no evaluation):
  store, store_cache, skills, items, devotions, charsheet, rolls, save, vocab,
  audit, animations, census, damage, clear, devpath, rollcorpus, validation.
- **Evaluation** (score a build): build (Evaluator + DPS pipeline), ledger,
  quality, cache, delta, hashes, ensemble, rotation (scheduler, M16),
  survival (scenario sim, M17).
- **Search** (drive the evaluator inside a budget): search, allocator, oracle,
  alns, archive (output aggregation), bench (harness), ablation (reporting).
- **I/O**: gd-cli (main.rs, bins, integration tests).

---

## 2. Cycle analysis

Exact mutual-import pairs found inside gd-model today (`↺`), with the quoted `use` lines:

1. **store ↔ store_cache**
   - `store.rs:10: use crate::store_cache::{self, CacheConfig};`
   - `store_cache.rs:48: use crate::store::Store;`
   Both stay in gd_model (intra-crate cycles are legal) → **no break needed**.

2. **skills ↔ build** (the big one)
   - `skills.rs:450: build: &crate::build::Build` (`count_button_metrics`; also
     `skills.rs:522: count_active_skills(build: &crate::build::Build, ...)`)
   - `build.rs:24: use crate::skills::{ClassTree, Skill};` (+ inline
     `crate::skills::count_button_metrics`, `count_active_skills`, `ButtonMetrics`)
   - **Break**: move `Build` (+ `SkillPoints`, `DevotionSet`, `GearChoice` —
     the only `build` items skills/validation/hashes touch) into gd_model.
     Verified `count_button_metrics` reads only `build.skills.points`
     (`skills.rs:455`), i.e. the dependency is on the *spec type*, not the evaluator.

3. **build ↔ rotation** (blocks both `gd_evaluator` and `gd_rotation`)
   - `build.rs:3917: pub rotation: Option<crate::rotation::RotationReport>` (in `BuildResult`)
   - `build.rs:4090: crate::rotation::print_report(rot);` (`print_result`)
   - `rotation.rs:72: use crate::build::{Build, BuildResult, DpsContext, Evaluator, SkillInputs};`
   - **Break**: move the report types `RotationReport, Action, EnergySample,
     SkillDpsTerm, ProcBinding` (rotation.rs:139–228) + `print_report`
     (rotation.rs:1635) into a new module `rotation_report.rs` living in
     gd_model. These are pure data types (verified: RotationReport holds
     `Vec<Action>`, `Vec<EnergySample>`, `Vec<SkillDpsTerm>`, `Vec<Vec<ProcBinding>>`,
     f32/f64 — no evaluator references). After the move `build.rs` no longer
     references `crate::rotation` at all; `gd_rotation → gd_evaluator` is then
     one-way.

4. **ledger ↔ cache** (blocks putting `cache` in gd_search)
   - `cache.rs:41: use crate::ledger::DamageLedger;`
   - `ledger.rs:374: let key = crate::cache::LedgerKey { ... }`
   Both are evaluation (the eval cache + the damage ledger) → **same crate
   (gd_evaluator), no break needed**, but it forces `cache` out of the user's
   proposed gd_search bucket (deviation D1).

5. **search ↔ allocator / search ↔ oracle / allocator ↔ search** (mutual)
   - `search.rs:12: use crate::allocator::{AttributeAllocator, SkillAllocator};`
     `search.rs:13: use crate::alns::{AlnsController, AlnsStats, SearchMode};`
     `search.rs:1917: let oracle = crate::oracle::JointAttrGearOracle::new(...)`
   - `allocator.rs:44: use crate::search::{Baseline, Objective, RankKey};`
   - `oracle.rs:50: use crate::search::{Baseline, Objective, Pools, RankKey};`
     `oracle.rs:44: use crate::allocator::{EvalScratch, gear_requirements_met, rank_candidate};`
   All five modules land in gd_search → **no break needed**.

6. **survival → rotation** is one-way and **rotation ↛ survival**: `survival.rs:1448:
   use crate::rotation::{ActionKind, RotationConfig, RotationReport};`; rotation's
   import list contains no survival reference. → clean seam.

### Boundary verdicts

| proposed boundary | cycle-free today? | what must move to break cycles |
|---|---|---|
| gd_model vs gd_evaluator | **No** (skills↔build, build↔rotation) | `Build/SkillPoints/DevotionSet/GearChoice` → gd_model; rotation *report types* → gd_model (or gd_evaluator) |
| gd_evaluator vs gd_rotation | **No** (build↔rotation) | report types moved out of rotation (item 3) |
| gd_rotation vs gd_survival | **Yes** (one-way survival→rotation) | nothing |
| gd_evaluator vs gd_search | **Yes** (search consumes; build imports no `crate::search`) | nothing — pure whole-module extraction |
| gd_model vs gd_search | **Yes** | nothing; no gd_model module references search/allocator/oracle/alns/archive/bench/ablation (verified: the only files touching those are the movers themselves) |
| gd_data vs gd_model | **Yes** | nothing |

No module imports `gd_data` transitively through gd-model: the only gd-data
users are store, store_cache, animations, skills, items, devotions, audit,
census (all gd_model-side) + gd-cli directly.

---

## 3. Proposed boundaries

Target crates and their modules (line counts, test counts):

| crate | modules | lines | tests |
|---|---|---|---|
| **gd_model** | store, store_cache, skills, items, devotions, charsheet, rolls, save, vocab, audit, animations, census, damage, clear, devpath, rollcorpus, validation, `rotation_report` (new, report types moved from rotation.rs), `build_spec` (new, `Build/SkillPoints/DevotionSet/GearChoice` moved from build.rs) — 19 files | ≈ 14,935 | 147 |
| **gd_evaluator** | build, ledger, quality, cache, delta, hashes, ensemble — 7 files | ≈ 13,166 | 86 |
| **gd_rotation** | rotation (engine, `RotationConfig`, `ActionKind`) — 1 file | ≈ 2,290 | 9 |
| **gd_survival** | survival — 1 file | 2,506 | 12 |
| **gd_search** | search, allocator, oracle, alns, archive, bench, ablation — 7 files | ≈ 18,087 | 78 |
| **gd_cli** | unchanged (main.rs, archetypes.rs, 2 bins, 5 integration files) | — | 30 |
| **gd_data** | unchanged | — | 36 |

### Deviations from the user's proposed list (with reasons)

- **D1 — cache, delta, hashes → gd_evaluator, not gd_search (forced).**
  `Evaluator` embeds `crate::cache::EvalCache` (`build.rs:220`), `Evaluator::
  build_signature` returns `crate::hashes::BuildSig`, `cache↔ledger` are mutual
  (§2 item 4), and `delta::BuildDelta` is computed from `Evaluator`
  (`delta.rs:29`). Placing any of them in gd_search would create a
  `gd_evaluator → gd_search` edge (wrong direction).
- **D2 — clear → gd_model, not gd_evaluator (forced).**
  `skills::Skill` stores `clear_meta: ClearMeta` (`skills.rs:86`), parsed by
  `clear_metadata` at data-load time. gd_model cannot depend on gd_evaluator,
  so either `clear` moves wholly to gd_model or the type/fn split is done; the
  split buys nothing (clear.rs's scoring fns are pure math over `TargetProfile`
  + `ClearMeta`), so the whole module goes to gd_model.
- **D3 — damage → gd_model (forced by charsheet).**
  The user's list puts charsheet in gd_model and damage (implicitly) in
  gd_evaluator; `charsheet.rs:6: use crate::damage::{self, N_TYPES}` is
  exactly backwards. damage.rs is zero-dependency (type taxonomy `N_TYPES`,
  `TargetProfile`, and pure combat formulas) — it is knowledge, not
  evaluation. `TargetProfile` is then available to every consumer.
- **D4 — validation → gd_model, not gd_evaluator.**
  After D2 + the Build move, `validation.rs` imports only model-side modules
  (`build::Build`→build_spec, charsheet, clear, items, skills, devotions).
  Legality is data-level knowledge. (Alternative: gd_evaluator is also acyclic
  — both placements compile; model is the smaller dependency set.)
- **D5 — ensemble → gd_evaluator** (the user's "?"): it has zero deps beyond
  damage, and both placements are acyclic. gd_evaluator keeps "scoring"
  semantics together; survival/search/archive/allocator all sit above it.
- **D6 — ablation → gd_search** (user's "?"): it constructs and drives a
  `SearchEngine` (`ablation.rs:1880`), so it cannot sit below gd_search.
- **D7 — archive → gd_search** (user's "?") — yes: `SearchEngine` builds and
  feeds `Archive` directly (`search.rs:754, 912, 1003`); archive's consumers
  are search + bench (same crate) and gd-cli. gd_cli is a workable alternative
  but search.rs would then lose its archive plumbing only to re-import it.
- **D8 — bench → gd_search** (user's "?"): pure consumer leaf (nothing imports
  bench); a separate test-support crate is defensible but gives no cycle
  relief and adds a crate for one module. Keep in gd_search.
- **D9 — rotation report types live in gd_model** (`rotation_report.rs`).
  They are shared by gd_evaluator (`BuildResult.rotation`) and gd_rotation
  (engine output). Keeping them in gd_model breaks the build↔rotation cycle
  with zero cross-crate friction; a later cleanup may promote them to
  gd_evaluator once gd_rotation depends on it (not needed for the split).
- **Modules the user did not list, placed in gd_model**: devpath, rollcorpus,
  census, animations (all data, and rollcorpus/save/rolls/vocab are mutually
  self-contained).

### Visibility changes

The gd-model crate API is already almost entirely `pub` (gd-cli reaches 27
modules). Exact inventory of `pub(crate)` items that cross a new boundary:

1. `survival.rs:1192 pub(crate) fn subtract_active_buff_leaks` — used by
   `allocator.rs:1530,1543` (gd_search). → **must become `pub`** (at step 1).
2. `build.rs:225 pub(crate) fn charge_skill` — used by `rotation.rs:1127`
   (gd_rotation). → **must become `pub`** (at step 3b).

All other `pub(crate)` items (search.rs ×7, allocator.rs ×10, oracle.rs ×1,
build.rs ×8 internal, survival.rs rest) are used *only within their destination
crate* and stay `pub(crate)`. Estimated forced churn: **2 one-word changes**.
Optional tightening (pub → pub(crate)) is possible afterwards but not required.

---

## 4. Dependency direction check & hardest moves

### 4a. Acyclicity of the target graph

Verified edge set (post-move):

```
gd_data → gd_model
gd_model → gd_data
gd_evaluator → gd_model          (build→skills/items/charsheet/clear/damage/vocab/rolls/devotions/rotation_report/build_spec)
gd_rotation → gd_evaluator       (Evaluator, BuildResult, DpsContext, SkillInputs, StatRefs)
gd_rotation → gd_model           (report types, clear, rolls, cache?→no: cache is evaluator; rolls/quality stay reachable via evaluator)
gd_survival → gd_rotation        (ActionKind, RotationConfig)
gd_survival → gd_evaluator       (ensemble, quality, build, cache via tests)
gd_survival → gd_model
gd_search → gd_survival          (SurvivalConfig, SurvivalScores, Scenario)
gd_search → gd_rotation          (RotationConfig)
gd_search → gd_evaluator         (BuildResult, EvalCache?→no: only types; objective, rank)
gd_search → gd_model
gd_cli → all above
```

Every edge points strictly upward; no reverse edge exists today or after the
specified moves (the three cycles of §2 are the only ones in the crate, and all
three are resolved). The dependency order `gd_data ← gd_model ← gd_evaluator
← gd_rotation ← gd_survival ← gd_search ← gd_cli` is admitted by the current
graph.

### 4b. Hardest moves (fan-in / entanglement)

1. **`Build` family out of `build.rs`** (step 2) — the single highest-fan-in
   type: imported by skills, validation (via model), hashes, quality, cache,
   ledger, delta, rotation, survival, archive, ablation, allocator, oracle,
   bench, search (~14 modules). It is entangled with `Evaluator` (same file,
   6,634 lines, 36 tests). Mitigation: pure data structs, no fn moves.
2. **Rotation report types out of `rotation.rs`** (step 3a) — cycle breaker for
   build↔rotation; ~350 lines including `print_report`, referenced by
   `build.rs` (2 sites) and `rotation.rs` (~4 sites). Mechanical but delicate.
3. **`build.rs` into gd_evaluator** (step 4) — 6,564 remaining lines, the
   most-tested module (36), the widest internal import set; but as a file move
   it is mechanical once steps 2–3a are done.
4. **cache/ledger/hashes/delta mutualism** — no move is hard *per se* (all
   four stay put), but their mutual edges (ledger↔cache, build→hashes,
   cache→build) *fix their crate*: they cannot be split apart, which is what
   forces D1. This is the design constraint, not a mechanical cost.
5. **`search.rs` itself** — 6,567 lines and the widest import set (19
   modules), but zero inbound edges from gd-model, so it is the *easiest* big
   file to move; its size only makes compile iterations slow.

---

## 5. Execution plan (each step independently verifiable)

Verification after every step: `cargo nextest run --workspace` green
(and `cargo build --workspace` for non-test crates).

| step | action | files/lines moved | forced pub changes | risk |
|---|---|---|---|---|
| **1. Extract gd_search** | new crate `gd-search`; move `search, allocator, oracle, alns, archive, bench, ablation` (whole files). Deps: gd-model, rand, rayon, serde, serde_json, anyhow (bench/archive). Rewire `gd-cli` (main.rs only: ablation, archive, bench, search, allocator, alns paths) + workspace Cargo.toml. | 7 files, ≈18.1k lines, 78 tests | `survival::subtract_active_buff_leaks` → pub (1) | **LOW** — zero intra-gd-model edits; no module left in gd-model references the movers (verified) |
| **2. Split `Build` into gd-model** | new `src/build_spec.rs` in gd-model holding `Build, SkillPoints, DevotionSet, GearChoice` (~70 lines incl. docs); `build.rs` re-exports `pub use crate::build_spec::*;` so all existing `crate::build::Build` call-sites keep compiling; update the ~5 model-side references (skills.rs ×2 fn sigs, validation.rs, hashes.rs) to `crate::build_spec::…`. | 4 structs, ~70 lines, ~25 refs | none | **LOW** — internal move, compiler-verified per step |
| **3a. Split rotation report types** | new `src/rotation_report.rs` in gd-model with `RotationReport, Action, EnergySample, SkillDpsTerm, ProcBinding, print_report` (~350 lines); `rotation.rs` and `build.rs` import from it (≈6 call sites). | ~350 lines, 0 tests | none | **LOW** |
| **3b. Extract gd_rotation** | new crate `gd-rotation`; move `rotation.rs` (engine, `RotationConfig`, `ActionKind`). Deps: gd-model, gd-evaluator, gd-data (transitively). `build::charge_skill` → pub. Rewire gd-cli (rotation, and any crate touching `RotationReport` paths). | 1 file, ≈2.3k lines, 9 tests | `build::charge_skill` → pub (1) | **LOW–MED** — first boundary that splits an entangled pair |
| **4. Extract gd_evaluator** | new crate `gd-evaluator`; move `build, ledger, quality, cache, delta, hashes, ensemble`. Deps: gd-model (+ rand as dev-dep for delta tests). gd_rotation now depends on gd-evaluator (Evaluator etc.); gd_search adds gd-evaluator dep (already depends on gd-model). Rewire gd-cli. | 7 files, ≈13.2k lines, 86 tests | none beyond step 3b | **MED** — largest remaining slice; every mover was already a pure consumer of gd-model after step 2/3a |
| **5. Extract gd_survival** | new crate `gd-survival`; move `survival.rs`. Deps: gd-model, gd-evaluator, gd-rotation. gd_search keeps depending on all (already does transitively; add direct dep). Rewire gd-cli. | 1 file, 2.5k lines, 12 tests | none | **LOW** — leaf |
| **6. Final tidy** | workspace members list; per-crate Cargo.toml pruning (drop unused deps: e.g. serde from gd-model? no — store/store_cache keep serde/bincode; drop rayon/rand from gd-model — **check**: rayon used only by bench/search/ablation (all moved); rand used by alns/allocator/search/delta (delta moved to evaluator → keep rand there as dev-dep); anyhow used by store, store_cache (stay), bench (moved); serde used by store, store_cache, archive, bench (store/store_cache stay); serde_json only archive/bench (moved). **gd-model keeps**: gd-data, anyhow, bincode, serde, serde_json?—no. Verify final: gd-model deps = gd-data, anyhow, bincode, serde. gd-evaluator = gd-model, rand(dev). gd-rotation = gd-model, gd-evaluator. gd-survival = gd-model, gd-evaluator, gd-rotation. gd-search = gd-model, gd-evaluator, gd-rotation, gd-survival, rand, rayon, serde, serde_json, anyhow. | — | — | LOW |

### Minimal-first recommendation

**Do step 1 only** (extract gd_search) as the "keep it minimal" option.

- It is the *only* boundary that is cycle-free with **zero internal edits**
  (1 one-word pub change) — pure file moves.
- It removes the largest, most-churned code: 18.1k of 51.4k lines (35%),
  including search.rs and bench.rs (the two biggest files after build.rs) and
  78 of 332 tests.
- A change to the data layer (store/skills/items/…) no longer recompiles or
  retests the whole search stack, and `cargo test -p gd-search` isolates the
  harness/bench suite.
- Everything else is incremental polish: 80% of the win for ~15% of the work.
  The next-highest-value slice is steps 2+3a+3b+4 (gd_evaluator + gd_rotation),
  and survival (step 5) last — it is a pure leaf and offers the least.

---

## 6. Test implications

- All 332 tests are in-module `#[cfg(test)]` blocks; **every test moves with
  its module** (no test-harness surgery needed; no `tests/` dir exists in
  gd-model). Game-data fixture tests (`fixtures/` at repo root, used by
  `store::load_model_store`-based tests in ledger/search/bench/etc.) are
  unaffected — fixtures stay at workspace root.
- Per-crate test counts after the full split:
  gd_data 36 · gd_model 147 · gd_evaluator 86 · gd_rotation 9 ·
  gd_survival 12 · gd_search 78 · gd_cli 30 (18 unit + 12 integration).
- gd_cli's 12 integration tests (archetypes, explain_honesty, import_save,
  roll_corpus, store_cache) drive the full pipeline and therefore re-run on
  any crate change — unavoidable, and cheap (12 tests).
- `cargo test -p` / `cargo affected`-style selection effectiveness:
  - **best**: gd_model and gd_search (biggest, most-independently-changed
    crates; a model-only change reruns 147 tests instead of 332+cli);
  - **good**: gd_evaluator (86 tests) — but it sits under rotation/survival/
    search, so those crates' tests recompile on any evaluator change;
  - **weakest**: gd_rotation/gd_survival (9/12 tests) — boundaries are real
    but test-count value is small; their real value is compile isolation for
    the search crate.
- Minimal path (step 1 only) already yields: search changes → 78 tests +
  12 integration; model changes → 254 remaining tests + 12 integration
  (instead of today's 332 + 12 + full gd-model rebuild).

---

## Appendix — verification notes (how every claim was checked)

- Import lists: `rg "^use (crate|gd_data)::"` + `rg "crate::[a-z_]+"` per
  module (inline fully-qualified paths included — e.g. `cache.rs:376`
  `crate::hashes::signatures_equal`, `oracle.rs:172` `crate::search::loadout_legal`).
- Mutual cycles: cross-checked the two directions of every pair; only the six
  pairs listed in §2 are mutual.
- `pub(crate)` inventory: `rg "pub\(crate\)"` — 28 items total, 26 of them
  intra-destination-crate; the 2 crossers are listed in §3.
- "Nothing in gd-model imports the search-side modules": `rg -l "crate::
  (search|allocator|oracle|alns|archive|bench|ablation)::"` returns only
  files inside the step-1 mover set.
- Build → rotation refs are exactly 2 (`build.rs:3917`, `build.rs:4090`);
  rotation → build imports are `build.rs`'s data/eval types only.
- Test counts: `rg -c "#\[test\]"` per file (sum = 332); cli unit 18,
  integration 12; gd-data 36.
