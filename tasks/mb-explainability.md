# B — Explainability / ablation reports (first-class output)

- **Phase**: 1
- **Status**: not started
- **Depends on**: M8 (exact allocator — ablation needs deterministic
  allocation), M10 (devotion layout semantics), M12 (contribution
  provenance)
- **Blocks**: M13 (ablation reports catch evaluator bugs BEFORE the search
  overhaul — the review's reason to land this early)
- **Gate**: no — but land before M13 per the review's rationale

## Context

From the review (original item 12): after the exact local allocators exist,
every result includes an ablation report. This is not UI polish — it is one
of the best ways to discover evaluator bugs: nonsensical explanations
expose incorrect source attribution or objective terms quickly.

Required report contents from the review:

- Items: why this item was chosen; what constraint it repairs; DPS change
  if removed; survival change if removed; set bonus enabled; skill modifier
  enabled; best alternative item and score difference.
- Skills: per-point marginals (`Grenado 15 → 16: +4.2% DPS`;
  `High Impact 11 → 12: +1.1% DPS`; `Mastery 49 → 50: unlocks node, net
  +3.8%`).
- Devotions: temporary affinity dependency; final self-sustaining layout;
  proc binding selected because expected trigger rate is highest.

## Scope

1. **Per-item ablation**: for each gear slot, evaluate the build minus the
   item (and minus its affixes/components individually): DPS delta,
   survival delta, constraint repaired (which violated constraint the item
   fixes), set bonuses enabled, skill modifiers contributed; best
   alternative from the slot's searched candidates + score difference
   (search must retain the per-slot runner-ups — extend `search.rs` to keep
   them; M12 cache makes this affordable).
2. **Per-skill marginal report**: the M8 exact allocator already computes
   per-point marginals — emit them per skill with breakpoints and mastery
   unlock notes ("unlocks node").
3. **Devotion ablation**: for each constellation: granted stats consumed,
   affinity dependency chain (temporary feeders), proc binding + chosen
   trigger rationale (expected rate, per M10 7B approximation until M16).
4. **Output**: `gdmm explain <spec>` renders the three sections; the
   search result header links to an explain run; a test asserts that
   removing the item the report calls "+X% DPS" actually changes DPS by
   ~X% (round-trip honesty check).
5. **Bug-hunting harness**: sweep the M5 fixtures' explanations; any line
   where the ablation delta does not match a full re-evaluation flags a
   test failure (this is the real deliverable: it finds evaluator bugs).

## Non-goals

- No rotation-aware explanations (M16).
- No survival-scenario ablation (M17).
- No archive-level comparison (M18).
- No changes to search semantics.

## Read first

- `ROADMAP.md` milestone B; `SYSTEM.md` §7 (search structure), §10
- M8 (marginal report), M10 (devotion provenance), M12 (source
  contributions) deliverables
- `crates/gd-model/src/build.rs` (StatRefs sources), `search.rs`
  (candidate retention), `crates/gd-cli/src/main.rs` (subcommand wiring)

## Acceptance criteria

- `gdmm explain` on the acceptance fixture produces the three sections
  with numbers; round-trip honesty test passes on every M5 fixture
  (ablation delta ≡ re-evaluation delta within tolerance).
- Per-slot runner-up retention does not change search results (bench
  equivalence on M9 instances; only extra memory).
- Any evaluator bug found by the sweep is fixed before this milestone
  closes.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- explain fixtures/acceptance/sorcerer_ZP4m7YGZ.json
cargo run --release -- bench --all --seconds 10   # unchanged results
cargo clippy --release
```

## Report back

Report format, runner-up retention design, every bug the sweep found (the
point of the milestone), and an `OPTIMIZER_PROGRESS.md` entry (new output;
any evaluator fixes).
