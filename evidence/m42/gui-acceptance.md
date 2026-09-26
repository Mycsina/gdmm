# M42 GUI acceptance and accounting evidence

Status: `PARTIAL`; live workflow evidence for the supported fixture. Raw
screenshots, JSON exports, and CLI replay files remain in the ignored
`target/m38-gui-acceptance/m42-20260926/` directory.

## Observations

On `d892e3282405a88f4571648c55d7e9505ee3e268`,
`cargo build --release -p gd-gui` passed in 56.23 s with existing `gd-search`
dead-code warnings. The app launched through the task-owned wrapper. Installed
Steam build `24825149` and data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` loaded;
the supported `fixtures/import/sorcerer_fixture.gdc` imported and exposed
Canister Bomb, Flashbang, and Grenado. Canister Bomb 3/12 was selected.

The request used hypothetical items and nominal rolls. All GUI-exposed
subsystems and item layers were enabled with no additional slot/item locks;
the preset kept the imported class pair `[2, 5]` and left rotation outside the
selected search subsystems. It used Sustained Boss, practical execution, the
selected encounter as the only survival score, 128 candidate evaluations, and
a 30 s timeout. The GUI has no seed control; the saved front records seed 42.
Two GUI runs each completed with one retained alternative. The selected alternative
could be inspected; clicking the baseline point showed its coordinates but did
not change the selection. Clicking the Damage recommendation, Alternative 1
plot point, and table row resolved to that same sole alternative, so distinct
candidate transition consistency remains untested.

The first run showed 144,485.3 practical DPS (+21,700.2), 300.0 s survival,
and a Head change from Stormserpent Mask to Outcast's Secret, with Canister
Bomb 3 to 6. Burst, recovery, sustain, confidence, and comparison details were
visible. Hovering both old and new Head names showed level, rarity,
requirements, component, and augment. The run saved both the complete front
and selected build JSON; `jq empty` accepted both. The front reports one
improvement, seed 42, 138 actual candidate evaluations against the 128 soft
target, and a 10-evaluation overrun.

Settings restart restored the game path, character path, and `Any legal item`
preference. Runtime model/import/results cleared. Main-skill choices were off
after restart, as M38 does not persist them. Search and Results stacked and
remained scrollable at 961x769. Exact 960x640 was not reached: the host capture
was 961x769 and Sky exposed no direct size control.

## Accounting and replay

The persisted GUI front records `accounting_version: 2`. For GUI run 1:

| Counter | Value | Meaning |
|---|---:|---|
| `search_evals` / `actual_evals` | 138 | Complete-build candidate evaluations across the five chains |
| `baseline_evals` + `postprocess_evals` | 2 + 1 | Candidate evaluations outside the search chains |
| `total_evals` | 141 | Baseline + search + postprocess candidate evaluations |
| `total_evaluator_requests` | 422 | Categorized full evaluator API requests across the product operation |
| sum of legacy chain `evals` | 106 | Legacy outcome-work counter; not candidate evaluations or evaluator requests |

The initial CLI replay matched the visible scope, seed, 128 soft target, and
30 s wall-time limit but omitted `--only`. Without it, the CLI takes a broader
unscoped gear-beam/farmability/rotation path, so it is not a valid GUI parity
reference. It completed 96 search candidate evaluations, 99 candidate
evaluations including baseline/postprocess, and 4,523 full evaluator requests.
Its legacy chain `evals` sum was 9,820. The GUI run and this CLI replay each
retained one alternative.

A controlled CLI replay then used the explicit selector list shown in the GUI
and saved in `target/m38-gui-acceptance/m42-20260926/parity/command.txt` and
`command-run2.txt`. Both controlled runs reproduced the GUI work counts:
138 search candidate evaluations, 414 search full evaluator requests, and
per-chain candidate counts `[28, 28, 28, 27, 27]` with full-request counts
`[84, 84, 84, 81, 81]`. Each total operation reports 422 full requests and 41
allocator probes. These counts match the GUI; the initial CLI command's
broader route explains why it was not a valid GUI reference.

The two exact-selector CLI repeats used the same seed and work counts but
retained different canonical candidate hashes (`7c103f1e3e31bacf` and
`afd6f6c5a12d6f7d`) and projected-front hashes (`9bf1b0bda7d82c58` and
`ab393636f271d5ce`). This is the observed result-reproducibility limit for
wall-time search. Hash equality is not required as a parity condition for this
run. This evidence does not support a backend defect claim and is not
fixed-work parity proof.

The raw report previously compared unlike hash fields. GUI front hash
`0457aad9e1f2385e` and CLI front hash `9e7bc12ea2a2c7a2` are projected-front
hashes. CLI `candidate_hash` `56f44f575ee414c3` is the canonical build hash.
These values are not directly comparable across hash kinds. The repeated
controlled CLI result hashes differ as recorded above; matching work counts
do not imply identical candidate outcomes under the wall-time timeout.

`d892e32` changes the soft budget to count complete-build candidate
evaluations, permits atomic steps to overshoot, reports categorized full
evaluator requests separately, and versions the product accounting metadata
at 2. The outer improvement-file format remains v1. The commit adds focused
tests for counter separation, soft-budget overshoot, and serialized accounting
metadata. This documentation checkpoint did not rerun those unit tests; the
live replay and saved outputs are the available runtime evidence.

## Limits and disposition

M38 is not fully accepted. This run does not test exact 960x640, transitions
among multiple retained alternatives, or live hover coverage for every item
layer. Exact-current-save import/legality and exact-owned inventory remain
separate blockers. M41's live Head-preview path is accepted for the observed
base Head old/new previews; other item layers and narrower viewport wrapping
remain pending. No evaluator, legality, policy, ranking, search coverage, or
semantic identity conclusion follows from the UI run.

Raw acceptance report: `target/m38-gui-acceptance/m42-20260926/acceptance-report.md`.
