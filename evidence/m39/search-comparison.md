# Search comparison: both pilots fail before a usable result

Status: `WAITING_FOR_EVIDENCE`. No search speedup is established.

The owner redirected M39 acceptance to search, not standalone build evaluation or confidence support work.
The existing `improve --single-objective` route received the complete nominal input without a scope restriction.
Both binaries returned the same change-cost error. Neither produced a front.
These timings measure failed search requests, not completed search throughput or fixed-work speed.

## Builds and input

| Item | Identity |
| --- | --- |
| Main source | `98cff4239d6baf7ad8d1e915819015e87ec7a788` |
| Candidate source | `50965da722994a2b0ce2136ed5006039a643602f` |
| Production patch | `b1fffbf`, devotion signature tagging only |
| Main binary SHA-256 | `3600e32b77c0fac774dd19364b99d39a4d1dc0403cb49b6be0ebdb7252854cd8` |
| Candidate binary SHA-256 | `4437597f7fc622c8ade1ebdd11bd09c6487efe1564f31714788873fdfde6ccb9` |
| `target/m39-workflow/nominal.json` SHA-256 | `41a9f98b3c482280250ab1a73e822dfbf25332c627403e25646bb742a1d14a12` |
| Installed data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| Steam build | `24825149` |
| Hardware | Apple M5 Pro, 24 GiB RAM |
| Operating system | macOS 27.0, build `26A428` |
| Compiler | `rustc 1.96.1 (31fca3adb 2026-06-26)` |

The candidate release rebuild completed before any pilot, using `cargo build --release -p gd-cli`.
This removed the stale compiled temporary diagnostics. The build took 81 seconds and emitted existing warnings.
The main binary was already built clean, as recorded in `main-workflow-pilot.md`. Its worktree remained clean.
Both use optimization level 3, fat LTO, one codegen unit, and `target-cpu=native`.

All runs used one unchanged input, including its skills, devotions, attributes, equipment, and target.
This is the earlier nominal import, not exact-owned acceptance.
No `--only`, confidence bypass, proc-credit disable, or altered change-cost policy was supplied.
The logs report zero target resistances, DA 0, armor 0, absorption 0, pack size 1, and radius 6.

## Protocol and commands

The plan was two successful warm pilots, then three ABBA blocks with 20-second search budgets (six matched pairs).
The runner stops before those blocks if either pilot fails. Both pilots failed.
An initial manual pilot pair preceded the runner pair and produced the same error.

```sh
export GAME_DIR='/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn'
uv run scripts/m39-search-comparison.py \
  --main /Volumes/Projects/gd/gdmm-worktrees/m39-baseline/target/release/gd-cli \
  --candidate target/release/gd-cli \
  --spec target/m39-workflow/nominal.json \
  --seconds 20 \
  --out target/m39-search-comparison-20260916
```

The output directory must not already exist. Each subprocess uses:

```sh
/usr/bin/time -p "$BINARY" improve "$SPEC" \
  --single-objective --seconds 20 --execution-profile practical --front "$OUTPUT"
```

Source inspection establishes seed 42 in `crates/gd-cli/src/main.rs:5732`.
This route calls `EvaluationSession::improve_with_options`, not the standalone build command.
The CLI passes `budget_evals: None`. Its fixed-work portfolio flag conflicts with `--single-objective`.
No production flag was added. The requested budget is fixed time, not fixed work.

`SearchEngine` enables the existing evaluator work meter in both versions (`crates/gd-search/src/search.rs:1764`).
No work-meter timing environment knob was found in the current crates. No `GDMM_*`, `RAYON_*`, or `RUST*` environment override was present.
The failed CLI path does not print raw work counters.

All runs reported the same warm store-cache hit:
`/Users/mycsina/Library/Caches/gdmm/store-65112f4563ec5faeebdc0dcf97ff9da41728d6d834e7a20d1f6f06e6363283e0.bin`.
Each subprocess rebuilt the typed model in approximately 1.6 seconds.
Build and search workloads did not overlap. Process snapshots showed ordinary desktop activity, but no competing compiler or search.
Ghostty and WindowServer reached approximately 18% CPU each in the retained snapshots.

## Actual results and limits

| Pair | Binary | Process wall seconds | User CPU seconds | System CPU seconds | Exit code |
| --- | --- | ---: | ---: | ---: | ---: |
| Manual pilot | Main | 8.73 | 8.30 | 0.34 | 1 |
| Manual pilot | Candidate | 8.88 | 8.28 | 0.27 | 1 |
| Runner pilot | Main | 8.57 | 8.28 | 0.27 | 1 |
| Runner pilot | Candidate | 8.54 | 8.27 | 0.26 | 1 |

Every log contains:

```text
candidate rejected: frontier projection is unavailable
Error: mastery change is forbidden by the default change-cost policy
```

The runner logs are byte-identical except for the final three process-timing lines.
They report identical provenance, execution assumptions, policy, and unsupported baseline confidence.
This is diagnostic parity only. It does not establish numerical candidate parity, front parity, or deterministic search parity.
No completed work count, returned quality metric, or usable front is available.
The opposite timing directions across two failed pairs do not establish gain above noise.

Actual counts: four failed pilot requests, zero completed workflow results, zero ABBA blocks, and zero completed-search comparisons.
No repeated accepted search workload exists to profile. No macOS sample was taken, and no next hotspot is claimed.
The executor stopped rather than change mechanics, policy, confidence, or the input to obtain a passing benchmark.
No support diagnosis followed the error.

## Artifacts and disposition

Raw owner-data logs remain local and uncommitted:

- `target/m39-workflow/search-rebuild.log`
- `target/m39-workflow/search-pilot-main.log` and `search-pilot-candidate.log`
- `target/m39-search-comparison-20260916/manifest.json`
- `target/m39-search-comparison-20260916/pilot-{main,candidate}.log`
- `target/m39-search-comparison-20260916/pilot-{main,candidate}-load.txt`

The manifest retains exact commands, binary/input hashes, environment, exit codes, and monotonic process durations.
The runner is committed at `scripts/m39-search-comparison.py`. Prior evidence and untracked `HANDOFF.md` remain unchanged.

This evidence-only change preserves evaluator identity, signatures, legality, policy, ranking, coverage rules, and persisted schemas.
No fixture moved. The benchmark runner is new and does not repin an existing benchmark.
Relevant invariants are `INV-EVAL-01`, `INV-EPI-02/03`, and `INV-ENG-01–04`.
Focused gates: the runner executed two pilots and correctly stopped on failure. Python syntax and `git diff --check` passed.

Recommendation: `WAITING_FOR_EVIDENCE`. Do not merge the production optimization on this evidence.
A completed full-scope search comparison remains necessary. Default GUI/portfolio gains remain unmeasured.
Confidence investigation is parked outside M39. This report does not authorize a semantic gate bypass or a support fix.
