# M24 Stage B: bounded initializer intervention

Status: BLOCKED. Stage A telemetry justified a small initializer intervention,
but the generic implementation did not meet the authoritative acceptance
criteria. The Stage A tree remains the implementation baseline.

## Intervention evaluated

The candidate changed the shared `SearchEngine` path only:

- `SearchConfig::init_budget_seconds = None` resolved to a bounded 5% of the
  run timeout. An explicit value remained an explicit per-restart cap, measured
  from that restart's pass start.
- During the coordinate initializer, the effective beam width was bounded to
  two across gear, affix, and devotion retention. The existing ALNS path then
  received the remaining deadline.
- No benchmark-family, discovery-only, evaluator, policy, legality, or
  validator special case was added. Stage A telemetry remained unchanged.

This candidate was reverted after acceptance failure. No Stage B behavior is
promoted.

## Authoritative results

The fixed cohort is the first 32 entries (indices 0 through 31) from the M23
`discovered-skeletons.json` checkpoint. It used the Stage A budgets and one
second per cell. Both generic candidates produced 0/32 productive stage-1
cells and 0/32 initializer first-feasible events. The second candidate used
the centralized phase-effective beam width and produced 8,010 total stage-1
evaluations. The first candidate produced 8,016. Raw second-run output and
compact per-cell checkpoint records are checked in beside this file.

The three-seed, 30-second full-scale Grenado run produced no feasible
incumbent at 1, 10, or 30 seconds. It did enter ALNS: 87 iterations, 30
accepted, 57 rejected, and 9 restarts. The candidate fixed the old
initializer-starvation symptom, but it did not produce the required feasible
incumbent substantially earlier. ALNS time alone is insufficient for
acceptance.

| measure | Stage A baseline | generic candidate | acceptance |
|---|---:|---:|---|
| fixed cohort productive stage-1 cells | 0/32 | 0/32 | fail; target >=8/32 |
| fixed cohort initializer first-feasible | 0 | 0 | fail |
| Grenado feasible incumbent at 30 s | none | none | fail |
| Grenado ALNS at 30 s | 0 iterations | 87 iterations | improvement, not sufficient |

## Exact commands and verification

Exact commands are in `stage-b/full-scale.command.txt` and
`stage-b/discovery.command.txt`; raw outputs are in the matching `.log`
files. The discovery command uses the explicit absolute game-data path and
the checked-out M23 skeleton checkpoint. No shell-home or placeholder path is
used.

With the candidate, these focused gates passed:

- `cargo fmt --check`
- `cargo check -p gd-search -p gd-cli`
- `cargo test -p gd-search initializer_cap_is_relative -- --nocapture`
- `cargo test -p gd-search bounded_initializer -- --nocapture`

The tests cover the per-restart deadline contract and normal ALNS evaluator,
compiled-policy, legality, and validator gates. The candidate's 5% cap and
phase width are not retained because they did not achieve a feasible
incumbent or the required discovery improvement. Stage B remains blocked
pending a new evidence-backed intervention.
