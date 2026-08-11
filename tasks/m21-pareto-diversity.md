# M21c — Objective-diverse Pareto search

- **Track**: A (autonomous; the main remaining optimizer-design issue)
- **Status**: implemented; acceptance blocked
- **Depends on**: M13 (ALNS), M18 (archive), M15/M17 (dimensions), M12 (cache), M14 (oracle)
- **Blocks**: meaningful real-data archive fronts (feeds M21b diversity metric)

## Context

The archive is passive: a single-objective DPS search's restart finals
collapse into one epsilon cell, so the balanced/preset selectors have
essentially nothing meaningful to select from. The review's fix:
objective-diverse exploration — parallel ALNS chains with different
scalarizations writing into one shared archive, plus archiving far more
states than restart finals, plus reference-point repair that makes the
archive a search controller.

## Implementation status and acceptance block

The M21c search mode is implemented, but the real-data acceptance criterion
has not passed. At integration checkpoint `131bb7c`, the current test suites
were green, but short live Grenado runs produced an empty archive. Do not use
the implementation status as evidence that M21c is accepted.

The 2026-08-11 D2/D7 repair makes scheduled reseeds persistent: accepted
candidates update incumbent/best first, then an actual semantic reseed becomes
the iteration's final incumbent. Target selection uses the exact recent suffix
and only absent one-step oriented frontier cells. It ranks local density before
distance to a typed hard-floor-compatible seed, excludes target cells that
cannot meet those floors, and uses deterministic ties plus a one-hot direction
bias on the selected axis. These corrections do not close the real-data
acceptance block below.

The 2026-08-11 Phase 0 diagnosis reproduced the empty archive with installed
base + GDX1/GDX2/GDX3 data (data fingerprint
`1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1`):

```
cargo run --release -- search 2 5 --skill grenado --objective diverse \
  --chains 3 --seconds 2 --archive /tmp/gdmm-phase0.json
```

All three chains spent their full search budget in coordinate warm-up and
entered no ALNS candidate loop. Pure DPS completed one warm-up, but its
incumbent was constraint-infeasible; pure clear and pure survival completed
zero of one warm-ups. Each chain recorded about 2.00 s of initialization,
zero generated candidates, zero ALNS iterations, 0.00 s of ALNS time, zero
projection skips, and zero archive insertion attempts. Therefore, archive
filtering did not cause this short-run failure: the search did not submit a
point. This evidence diagnoses only the short-budget empty archive. It does
not satisfy the required 300 s, multi-cell real-data acceptance run or repair
the separately reviewed search semantics.

### D8 durable checkpoint repair (2026-08-11)

D8 is implemented on the repair branch. Periodic checkpoints and both final
Pareto archive output paths share one durable atomic writer: serialize first;
create a unique temporary file beside the destination with `create_new`; write,
flush, and file-`sync_all`; atomically rename; then parent-directory `sync_all`
on Unix. Temp files are cleaned after failures where possible, and every error
is returned. Windows uses the same file sync and same-directory rename, but the
stable standard library cannot portably sync a directory, so directory-entry
power-loss durability is explicitly not claimed there.

Rename is the commit boundary. Create, write, flush, file-sync, and rename
failures preserve the exact prior archive. A parent-sync failure is
post-commit: the run fails, but the destination is the complete new archive,
never missing or truncated. Serialization failures preserve the old archive
and never write a valid-looking error document.

`SharedArchive::maybe_checkpoint` returns `Result`. It takes a consistent
archive snapshot under the global mutex, then constructs JSON and performs all
filesystem work after release. A write failure is sticky and stops every chain
at its current archive boundary. The controlled 1,024-entry, 954,829-byte
release benchmark measured 43.041-44.667 ms of mutex blocking before D8 and
40.739-40.817 ms after D8; the remaining hold is the deep snapshot clone, while
serialization and the stronger durable-I/O sequence are outside the lock.

Fault-injection tests cover serialization, create, write, flush, file sync,
rename, and parent sync. Success and concurrent writers leave no temporary
files. A diverse-run test proves a checkpoint rename failure surfaces and
stops a three-second run in about 0.01 s.

## Scope

1. **Scalarized chains** (parallel ALNS, one controller): pure DPS; pure
   clear; pure survival; DPS with survival floor; clear with survival
   floor; low-complexity (button-burden); low-farmability-cost; random
   Dirichlet weight vectors; epsilon-constrained objective combinations.
   All chains share one epsilon-dominance archive (M18 machinery).
   Threading: reuse the bench/rayon pool pattern; each chain its own
   SearchEngine + shared Archive (RwLock or channel-fed — pick the
   simplest correct design).
2. **Archive more states**: every new chain incumbent; every accepted
   state currently nondominated; every operator-produced candidate that
   creates a new epsilon cell — not merely restart finals. **Bounded
   archiving** (fail-closed; 900s runs × many chains = memory/disk
   pressure): one canonical build per epsilon cell; a hard maximum
   archive-entry count; periodic dominance compaction (offline pass, not
   per-candidate); canonical-hash dedup before serialization; archive
   checkpoint written at a periodic interval, never write-per-candidate;
   optional compressed event journal; a maximum on retained
   rejected/evicted history. The archive keeps THREE distinguishable
   views (each reported separately so diversity provenance is
   diagnosable): archive-as-discovered-by-search; archive-after-offline-
   epsilon-compaction; preset-selected-from-archive.
3. **Hypervolume**: fix the reference point BEFORE each study run (a
   declared, documented per-instance reference), never derive it from the
   best observed front at the current budget — hypervolume must be
   comparable across 15/60/300/900s rows.
3. **Reference-point / target-cell repair**: choose an underrepresented
   archive region (least-populated epsilon cell among recent inserts, or a
   user-named target) → select the nearest current build → bias
   destroy/repair toward the deficient dimensions → preserve hard floors.
   The review's four examples are the operator-bias menu:
   - high DPS, insufficient survival → target defensive slot packages
   - high survival, too many buttons → destroy rotation branches
   - good dps+survival, poor attainability → destroy double-rare/Ascended
     items
   - strong single-target, weak clear → target AoE skill modifiers +
     devotions
   The bias = weight shifts on the existing 6 destroys / 9 repairs (M13's
   weight machinery extended with a per-chain direction vector).
4. **Validation on fixtures**: restricted instances where the archive front
   is enumerable (M18's known-front instance) — the diverse search must
   produce a front that dominates or equals the single-objective front and
   reaches more cells; bench regression (ALNS floors still hold).
5. **Real-data run**: `gdmm search --objective diverse --chains 8
   --seconds 300` on grenado + one pet + one rotation instance; report
   populated-cell counts vs single-objective (M18's observed single-cell
   collapse is the baseline to beat).

## Acceptance

- Fixture test: diverse search reaches strictly more epsilon cells than the
  single-objective run on the known-front instance, front still
  nondominated and dedup-correct; archive bounds enforced (hard cap,
  one-canonical-build-per-cell, compaction preserves the front);
  discovered-vs-compacted-vs-preset views are distinct and reported.
- The four target-cell bias cases are implemented and exercised by tests
  (synthetic instances where the bias demonstrably redirects the search).
- Real-data run populates multiple meaningful cells (e.g. ≥3 distinct
  cells across dps/survival/clear for grenado) — report the count vs the
  current single-cell baseline, plus hypervolume vs a fixed reference.
- Full suite green. The verified M21 integration baseline was 450 passing
  tests; use the verification command, not this snapshot count, as the gate.

## Verification

```
cargo nextest run --release --profile full
cargo run --release -- bench restricted-r1-skills --seconds 10 --search-mode alns  # floors hold
cargo run --release -- search 2 5 --skill grenado --objective diverse --chains 8 --seconds 60 --archive /tmp/diverse.json
cargo run --release -- archive /tmp/diverse.json --dimensions dps,survival,clear
```

## Report back

Files touched; design (chain config, shared archive, bias mechanism);
fixture proof numbers; real-data cell counts vs baseline; tests added;
OPTIMIZER_PROGRESS.md entry (search semantics: objective-diverse mode).
