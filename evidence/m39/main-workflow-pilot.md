# Main-workflow pilot stops before search

Status: BLOCKED. No product speedup is established.

## Inputs and builds

Both executables were rebuilt sequentially with `cargo build --release -p gd-cli`.
Main uses detached source `98cff42` in `gdmm-worktrees/m39-baseline`.
The candidate uses source `7d7dc3e` in `gdmm-worktrees/m39-cohesion`.
The candidate production change is the devotion signature transformation in `b1fffbf`.

Input save:

```text
/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/userdata/182501360/219990/remote/save/main/_bate em mim/player.gdc
```

The main executable successfully imported this exact save with main skill `records/skills/playerclass02/grenado1.dbr`.
The nominal pilot removed only the imported `rolls` map from the resulting JSON.
This explicitly selects hypothetical nominal evaluation. It is not an exact-owned acceptance run.
No skills, devotions, equipment, or confidence rules were changed.

Both versions received the same JSON, game directory, 120-second timeout, and total portfolio budget of 100 evaluator requests.
No `--only` restriction was supplied. The default five-preference improve workflow remained selected.

## Outcome

Both versions returned exit code 1 before search:

```text
Error: baseline headline confidence is unsupported; product result is withheld
```

| Executable | Process wall seconds | User CPU seconds | System CPU seconds |
| --- | ---: | ---: | ---: |
| Main | 2.73 | 2.45 | 0.26 |
| Candidate | 2.70 | 2.45 | 0.23 |

These timings measure a rejected request, not completed improve work. The difference is not an optimization result.
Neither run produced a front. There is no evidence of an import crash.
A synthetic save would not resolve this acceptance blocker and would not represent the owner workflow.

## Artifacts and next decision

Local artifacts remain under the candidate worktree at `target/m39-workflow/`:
`imported.json`, `nominal.json`, `import.log`, `pilot-main.log`, and `pilot-candidate.log`.
They contain owner data and are not committed.

The signature change remains unmerged. Recommendation: `WAITING_FOR_EVIDENCE`.
Next requires either an owner-selected supported benchmark build or investigation of the confidence blocker.
Changing confidence behavior requires a separate scope decision. No bypass is authorized by this performance task.

## Confidence investigation

Owner authorized diagnosis after the pilot. The diagnostic command was:

```sh
gd-cli --game-dir "$GAME_DIR" build target/m39-workflow/nominal.json --execution-profile practical --rotation --scenarios all
```

The command did not include `--no-filler`. The logged rotation configuration explicitly reports `use_filler: true`.
The save import succeeded. The rotation action log contains no filler attacks.
Three weapon-pool grants receive unsupported headline confidence:

- `records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr`
- `records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr`
- `records/skills/itemskills/legendary/item_duelist.dbr`

Their reason includes `--no-filler disables it`. That parenthetical describes an option, not the actual invocation.

A temporary environment-gated diagnostic on the unmodified simulator established the mechanism.
A temporary diagnostic build printed, per evaluation: plan `mix_rows=4`, and `filler_attacks` of 0, 18, and 8 across the requested evaluations.
The temporary diagnostics were removed before this commit. Committed source contains no diagnostic code.
The first evaluation is the baseline inspection: it builds a valid 4-row filler plan yet executes zero filler swings, so the grant outcomes never carry a filler entry and the grants report unsupported.

Source findings:

- `gd-rotation/src/lib.rs:1929` maps absent filler state and zero attacks to the same zero rate.
- `gd-rotation/src/lib.rs:2222` publishes filler grant outcomes only for a positive rate.
- `gd-evaluator/src/build.rs:2782` classifies an absent filler outcome as unsupported for a non-WPS main.
- `gd-app/src/product.rs:607` rejects unsupported baseline confidence before search.

Paths above are relative to `crates/`. The diagnostic log is `target/m39-workflow/confidence.log`.
The zero-attack baseline stream is the cause, not a missing plan: a valid plan exists and the simulator returns zero attacks.
The scheduler weaves filler swings only through idle windows that fully fit before the next event (`gd-rotation/src/lib.rs:1090`).
A saturation-style priority sequence with back-to-back 0.667-second casts plus movement pauses leaves no such window.
Modeling that stream as empty is defensible; reporting it as unavailable is the confidence bug.

Whether the current build has a valid filler plan needs a focused fixture before any confidence reclassification.
No gate or command was changed. A test that requires positive filler attacks for every WPS grant is invalid for saturated rotations.
A separate `CONFIDENCE` preflight and owner approval are required to change this distinction.
