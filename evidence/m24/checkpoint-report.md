# M24 integration checkpoint

Date: 2026-08-31
Branch: `m23/integration`
Base: `5427e43f0bbc9091a9eb5208921c6ee8b8783d49`

## Integrated commits

- Source `87b49390d195956e4047053d377ddd8e425a7e38` — M24 Stage A opt-in
  search telemetry; integrated as `beaa9699d0c621cc49e3a393df4346cf8cbd9da8`.
- Source `592c680e42f5fdacd99afcf6e737a67acda88112` — blocked Stage B evidence;
  integrated as `04db71e104408433cc8091484f0bee95517579e0`.
- Rejected initializer behavior `23eb8e241865e5b72fed2b2d11f8e0256a6c2ce3`
  was not integrated.

## Stage A findings

Stage A is complete. Telemetry is opt-in and the disabled path retains normal
candidate ordering, evaluator results, acceptance gates, and archive behavior.
The fixed 32-cell cohort recorded 0 initializer first-feasible events and 82
full evaluator requests; its dominant whole-search pre-evaluation rejections
were `skill_rank_cap` 15,984, `skill_point_budget` 7,154, and
`skill_exclusive_conflict` 3,176. The retained benchmark captures reached
their known optima with 100% feasible runs.

## Stage B trials and acceptance

Stage B is BLOCKED. The two generic bounded-initializer candidates both
produced 0/32 productive stage-1 cells and 0/32 initializer first-feasible
events. The second candidate used 8,010 stage-1 evaluations; the first used
8,016. The three-seed, 30-second full-scale Grenado trial produced no feasible
incumbent at 1, 10, or 30 seconds, although it reached 87 ALNS iterations (30
accepted, 57 rejected) and 9 restarts. The acceptance target was at least 8/32
productive cells and a substantially earlier feasible incumbent; it was not
met.

No Stage B initializer setting, default, beam cap, or ordering change is
retained. The current production tree has no Stage B behavior.

## Integration gates

- `cargo fmt --check`: pass.
- `cargo clippy --workspace --all-targets --all-features`: pass; warnings are
  non-denying repository warnings, including the telemetry commit's
  `let_and_return` warning.
- `cargo nextest run --release --profile fast`: 1,007 passed, 72 skipped;
  one test was marked slow.
- `cargo nextest run --release --profile full`: 1,037 passed, 1 failed, 5
  skipped out of 1,074 scheduled; 36 tests were not run after fail-fast
  cancellation. The failure was
  `diverse::tests::diverse_reaches_more_cells_than_single_objective_on_known_front`,
  which observed equal cell counts under the full-suite workload.
- Exact isolated rerun of that test: 1 passed, 1,078 skipped.
- `cargo test --doc --workspace`: 7 doc-test crates, 0 passed, 0 failed.
- Focused M24 telemetry tests: 4 passed, 1,075 skipped:
  evaluator timing opt-in, evaluator timing worker accumulation, ALNS identity,
  and fast-gear telemetry boundaries.

The full-suite failure was reproduced as a timing-sensitive result and passed
in isolation. Production semantics were not altered to mask it.

## Disposition and next decision

M24-A is complete. M24-B is blocked by inability to produce a feasible
incumbent under the tested generic intervention. STOP: do not start another
milestone or initializer intervention until a new evidence-backed proposal
defines a credible acceptance path.
