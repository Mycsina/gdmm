# M23 W6.5 — P1/P2: hot-path lookups measured, bonus snapshots landed

Follow-up to `evidence/m23/unrestricted-profile.md`. Worktree
`m23/p1p2` (integration@073a938). Question: where exactly does the
remaining hashing go, and can mastery/gear-skill bonus re-walks become
per-incumbent state?

## Method

- Baseline: skills-only improve on the owner Sorcerer
  (`fixtures/acceptance/sorcerer_ZP4m7YGZ.json`, 60 s budget), release
  build, quiet machine, three runs each way.
- Sample: macOS `sample`, full-run and search-window captures, leaf-attributed.
- Counters: temporary atomic probes at every candidate lookup site
  (`StatVocab::get`, `fold_character`, `mastery_bonus`,
  `skill_index.get`, `find_component/find_augment/find_affix`,
  `by_path`, `item_sets`, `set_piece_counts`, gear-bonus wrappers,
  `fold_slot_stats`, elemental stat reads), drained per run.

## Baseline (pre-change)

Wall 7.38 s; evaluations 17,679 (deterministic across runs); cache hits
547 of 17,678 requests (3.1%); ≈417 ns/eval end to end.

On-CPU shares (search window): SipHash `write` ~40%, `hash_one` ~16%,
`memcmp` ~13%, `gear_skill_bonus_indexed` self ~13%, `mastery_bonus`
self ~3%. Inclusive: the bonus walk subtree was ~70% of on-CPU time.

Call counts per run:

| site | calls | per eval |
|---|---|---|
| mastery_bonus (incl. one `skill_index` SipHash each) | 92,706,936 | 5,245 |
| item_skill_bonus | 83,877,704 | 4,745 |
| items.by_path gets | 30,902,312 | 1,748 |
| find_component | 27,114,684 | 1,534 |
| find_augment | 20,336,013 | 1,150 |
| item_sets gets | 9,400,670 | 532 |
| set_piece_counts | 1,880,134 | 106 |
| StatVocab::get (all sites) | 41,262 | 2.3 |
| fold_character sheet lookups | 144 | 0.008 |

**P1 verdict: stopped.** Stat/vocab-keyed lookups are provably cold
(<0.1% of on-CPU; 41k lookups per run). The hashing cost lives in
skill-path-keyed maps inside the bonus walk — P2's territory. No
StatVocab surface change.

## P2 implementation

`gd-evaluator::gearbonus`: immutable `GearBonusSources` snapshot —
resolved pool indices for every base item, eligible affix, augment,
component, relic bonus, and active set tier, in the original walk order.
Mastery filtering is precomputed per class as saturating sums
(`MasteryByClass`), so queries do no string work. A single-entry
`BonusCache` keyed by the exact source-path list rebuilds only when a
candidate's gear sources differ; the guard compares hash-free (map
iteration plus canonical slot positions). Walk order and the
saturating-add chain are preserved exactly.

Two mid-implementation findings fixed before measuring clean: the first
guard allocated cloned key vectors per query (visible as
malloc/clone/sort samples), and comparing via `HashMap<Slot,_>::get`
reintroduced ~70 SipHashes per query — both replaced by the hash-free
guard above.

## After

Wall 2.82–3.16 s (2.6x); evaluations identical at 17,679; cache hits
identical at 547; improve output rows byte-identical against the
pre-change baseline (only environmental lines differ: data-store cache
state, model-build wall readout).

Search-window profile after: remaining SipHash/hash_one share is the M12
cache keys plus the one `skill_index` resolution per query;
allocator churn from candidate clones is now the top cost (~30%), which
matches the already-recorded follow-up on buffer reuse / in-place
mutation.

Locked archetype rows unchanged (`archetype_regression_table_is_locked_
live_data` within fast profile). Fast gate 903 passed / 69 skipped;
clippy warnings identical to baseline; cargo fmt clean.
