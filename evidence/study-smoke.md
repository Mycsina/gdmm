# M21b study CLI wiring — smoke evidence (2026-08-12)

Status: HISTORICAL. This file records the M21b smoke on its named dirty-tree
lineage; it is not a current checkout gate.

Commit: 94429d3 (worktree `m21/study-cli`, branch tip at smoke time; the
smoke itself ran on the dirty tree containing the wiring, which the lineage
fingerprint records as `dirty_tree: true`).

## 2026-08-12 update: M21 warm-start + init budget cap (branch m21/study-warmstart)

The 0-iteration stages below are superseded by the M21 warm-start work
(`cargo run --release -q -- study grenado-real --budgets 1,5 --seeds 1
--out /tmp/study-ws-smoke` now yields init 0.2s -> search 0.8s with 10
iterations at the 1 s stage, and `seeded from 1s best` with 15 iterations at
the 5 s stage — see evidence/warmstart-smoke.md). The rest of this file
documents the original M21b wiring smoke, kept for the record.

## Smoke run

```
cargo run --release -q -- study grenado-real --budgets 1,5 --seeds 1 --out /tmp/study-smoke
```

Key output (abridged):

```
== study grenado-real ==  hash 67dd4a1d… | plan [1, 5] | seeds 1 | cold 0 | workers 8
  | root /tmp/study-smoke | workers per seed 8-4
  lineage: commit 94429d308fc2 (dirty tree) | binary d9f3fc2e80d7 | Cargo.lock fc4d2a88994b
  | game data 450c8750a1b1 | evaluator 0.1.0
[study] grenado-real seed 0 WarmStart 1s: best 1301.75 (1 builds, 40529 evals, 1.0s)
  | init 1.0s/1 warm-ups, search 0.0s, 0 iterations, 0 candidates
  | grenado-real/seed-000000000/checkpoint-0001s.json
[study] grenado-real seed 0 WarmStart 5s: best 2298.91 (1 builds, 206359 evals, 4.0s)
  | init 4.0s/1 warm-ups, search 0.0s, 0 iterations, 0 candidates
  | grenado-real/seed-000000000/checkpoint-0005s.json
[study] grenado-real seed 0 WarmStart: lineage grenado-real-0-1786532714 validated (2 checkpoints)

== study summary ==
instance grenado-real: … | 1 of 1 lineages completed | best 2298.91 at 5s (seed 0)
  improvement 300->900: 0.00% | final-seed variance 0.00 | verdict Uncertain
  - no 300s/900s pair: the budget plan does not reach the 900s stage
gates: jobs 2/2 completed | resumable true | corrupt checkpoints 0 | consecutive failures 0/3
```

Artifacts written: `study-summary.json` (gdmm-study-summary-v1),
`study-status.json` (gdmm-study-status-v1), `grenado-real/instance.json`
(provenance copy), and per step
`grenado-real/seed-000000000/{checkpoint-0001s,checkpoint-0005s,run-0001s,run-0005s}.json`.
The run report carries the full 16-field lineage fingerprint, cumulative +
incremental budgets, process wall time, and the oracle/archive/cache metric
slots; the 5s checkpoint records the warm-start parent
(`cumulative_seconds: 1`).

The 0-iteration stages are the EXPECTED first-version behavior: the per-chain
coordinate init consumes the whole incremental budget on real data (init
1.0s/4.0s of the 1s/4s stages), and the runner completes, checkpoints, and
reports them correctly with the init/search breakdown surfaced per step.

## Resume verification

- Re-run without `--resume` on existing output: refused, fail-closed
  ("study output … already contains checkpoints … pass --resume").
- Re-run with `--resume` after a REBUILD: the old lineage was superseded
  (`FingerprintMismatch { changed: ["binary_hash"] }`), moved to
  `grenado-real/superseded-<ts>/`, and a fresh lineage ran — the
  fail-closed binary-hash pin works.
- Re-run with `--resume` with the SAME binary: `complete
  (grenado-real-0-1786532808)`, jobs 2/2, nothing re-ran.
- Mid-lineage continue (deleted the 5s checkpoint + report): `continue from
  1s (parent best 1301.75, lineage grenado-real-0-1786532808)`, the 5s
  stage re-ran, the chain re-validated (2 checkpoints).

## --report-oracle

```
cargo run --release -q -- study grenado-real --budgets 1,5 --seeds 2 --out /tmp/study-oracle --report-oracle
```

Per-seed block (seed 0) and the aggregate render; zero invocations on the
short run is expected — the block must render, and it does:

```
[study] oracle (grenado-real seed 0 WarmStart):
oracle: 0 invocations, 0 triggers, 0 true traps, 0 false-positive traps, 0 closed traps
  accepted proposals: 0 (objective gain 0.00), oracle time 0.00s / 5.16s (0.0%)
  leftover placement: 0/0 agree with the exact allocator (measurement 0.00s)
  recommendation: leave the oracle alone
```

The two seeds ran concurrently under one global pool (workers per seed 8-4),
and the oracle telemetry is carried in every run report's
`metrics.oracle` slot.

## Verification gates (same tree)

- `cargo fmt --check` — clean
- `cargo clippy --workspace --all-targets --all-features` — only the known
  pre-existing `gd-search` `too_many_arguments` warning
- `cargo nextest run --release` — 535/535 passed (45 skipped, pre-existing)
- `cargo nextest run --release --profile full` — 574/574 passed, 0 failures
  (6 skipped, pre-existing)
- `cargo test --doc --workspace` — clean
