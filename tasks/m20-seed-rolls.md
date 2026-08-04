# M20 — Exact seed-to-roll reconstruction

- **Phase**: 3
- **Status**: not started
- **Depends on**: M11 (imported rolls are the validation corpus; roll
  ranges), M1 (data provenance/hashes)
- **Blocks**: nothing (final milestone; explicitly deferred by the review)
- **Gate**: no

## Context

From the review (revised step 20): exact seed-to-roll reproduction, the
probability distribution of rolls, and seed optimization are do-later work.
The v1.3 UI exposes detailed roll ranges (ref [4]) and M11's save import
provides actual rolled values — together these are the validation corpus
for reverse-engineering the executable's jitter layer (~±20% per the
community RE). Search does not need exact reproduction: nominal/imported/
min/max/conservative modes (M11) plus second-stage reranking cover
robustness. Do not start until M11 exists and unless the community RE is
inconclusive enough that we need our own.

## Scope

1. **Corpus**: collect (save item, imported roll, data min/max) triples
   via M11's import; require M1 hashes to pin the data version of each
   triple.
2. **Distribution fit**: from the corpus, infer the roll distribution per
   stat family (uniform over range? jitter formula? seeded?), validated by
   KS-style fit on held-out triples. If the community has a published
   formula for the version we ship, validate ours against it.
3. **Seed reconstruction** (only if the corpus demands it): given an item
   instance, recover the seed inputs (save/instance fields) and reproduce
   the roll; then `roll_seed` becomes a first-class input for M11's modes
   (reproduce exact items in validation and in `import-save` round-trips).
4. **Seed optimization** (explicitly out of the original scope, listed for
   completeness): choosing saves/seeds to hit good rolls — the review says
   this is unnecessary for search; confirm and document, don't build.

## Non-goals

- No changes to search objectives/topology (robustness stays a rerank).
- No rolling/optimization UI.
- No work if the corpus is too small — report the corpus size and stop.

## Read first

- `ROADMAP.md` milestone 20 + refs [4]; `SYSTEM.md` §2 (rolls), §8 item 6,
  §9 (save crack)
- M11 deliverable (RolledStat, import-save), M1 (provenance)

## Acceptance criteria

- Corpus report: N triples, by data version, held-out fit result.
- Either (a) distribution matches a published formula (validated) and
  seed reproduction is verified on ≥ 10 held-out items, or (b) documented
  "not enough evidence; staying on M11 modes" with the fit numbers.
- Full suite passes; clippy clean.

## Verification

```
cargo test --release
cargo run --release -- roll-corpus --report
cargo run --release -- import-save <sample> --reproduce   # if (a)
cargo clippy --release
```

## Report back

Corpus stats, fit/validation evidence, the (a) or (b) verdict, and an
`OPTIMIZER_PROGRESS.md` entry.
