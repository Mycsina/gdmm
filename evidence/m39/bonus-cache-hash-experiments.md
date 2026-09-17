# BonusCache shard-hash experiments: both rejected

Status: REJECTED, reverted. The working tree matches `HEAD` plus the preserved untracked handoff.

## Why this was tried

A live `sample` profile of a completing 120-second product search
(`improve --single-objective --only devotions,attributes,components,augments`,
fresh process, mid-ALNS sampling) identified string hashing as the top cost:
`Hasher::write` about 3,044 leaf samples, `hash_one` variants about 700,
`memcmp` about 350, concentrated in `BonusCache::get` and
`GearBonusSources::source_bonus`. `BonusCache` is one fixed array of 16
single-entry shards. `hash_build` ran SipHash over roughly 100
`Option<String>` gear fields per cache get to pick one shard. Cache
correctness never depends on that hash: the exact-equality `matches` gate
guards every hit.

## Experiment A: FNV-1a shard hash

Plain FNV-1a over path bytes replaced SipHash in `hash_build`.
12 alternating pairs, identical fronts, requested budget 15:

- baseline median 11.665 s, candidate median 13.161 s (about 12% slower)
- ratio range 0.855 to 0.896, median 0.881

## Experiment B: FNV-1a plus splitmix64 finalizer

The regression matched a shard-collision mechanism, so one splitmix64
finalizer restored avalanche at the same byte cost.
12 alternating pairs, identical fronts, requested budget 15:

- baseline median 11.562 s, candidate median 13.278 s (about 13% slower)
- ratio range 0.835 to 0.885, median 0.880

Good avalanche did not recover the loss, so shard spread was not the cause.
The per-byte path walk itself costs more than the SipHash it replaced, most
likely because SipHash sees compact pre-serialized fields while FNV touches
each byte plus separators in interpreted loops that LTO cannot collapse.

## Disposition

Both variants were reverted with `git checkout --`. The production tree
contains the devotion signature change (`b1fffbf`) only.
`BonusCache::get` string-key hashing stays SipHash. Neither experiment
changed evaluator identity, results, fronts, hashes, or admission.
Raw timings: `target/m39-workflow/fnv-abba.json` and `fnvmix-abba.json`
(process wall seconds, ABBA pairs), uncommitted local artifacts.

Lesson recorded: profile-guided hotspot identity does not guarantee a
winning replacement; the exact-equality cache design already pays for its
hashing, and any change must be ABBA-proven against the product before it
is kept.
