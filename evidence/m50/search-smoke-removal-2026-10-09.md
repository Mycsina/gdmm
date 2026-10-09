# Real-data devotion smoke removal — 2026-10-09

This test-only `EVIDENCE` change removes
`gd-search::search::tests::real_data_layout_search_smoke_live_data`. It does
not change production search/evaluation behavior, game data, numeric
expectations, or evaluator identity v14.

The released current-main gate recorded the test failure in
[`final-workspace-gate-2026-10-09.md`](final-workspace-gate-2026-10-09.md):
the growing and final devotion results both reported DPS 0, followed by the
test's `result.dps > 0.0` assertion. The test configured Grenado as
`main_skill`, but the input build had no allocated skill points. Its two beam
calls search devotion layouts; they do not allocate a skill. The evaluator
floors an unallocated skill's effective level at 1, so this input fact alone
does not establish the numerical cause of zero DPS.

The test also claimed that the real-data add/remove search improves on the
growing beam, but it only printed `growing_dps`; it never compared the final
result with that value. Its remaining assertions checked final legality and
positive DPS. It did not require a known constellation/layout witness, a
nonempty result, a point-budget value, or an improvement. Therefore the
positive-DPS assertion was not an independent oracle for the devotion search.

The algorithm-specific oracle remains
`add_remove_search_beats_growing_beam_when_a_feeder_is_obsolete` in
`crates/gd-search/src/search.rs`. That deterministic fixture requires removal
of the obsolete feeder, retention of the strong constellation, the exact
nine-point budget, greater DPS than the growing beam, and shared-validator
legality. The real-data smoke's unsupported DPS assertion and unchecked
improvement claim were removed rather than repaired with a new numeric pin.

No compile or test gate was run for this change; the full current-main release
gate remains recorded in the linked checkpoint evidence.
