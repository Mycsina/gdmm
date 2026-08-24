# M23 Wave 7 — discovery: skeletons, funnel, discover

Status: F1-F4 merged. The full acceptance run (513 skeletons) is
executing; numbers land here when it completes.

## What shipped

| item | surface | notes |
|---|---|---|
| F1 skeleton generator | `gdmm dev skeletons` -> gdmm-skeletons-v1 | 513 skeletons over all 45 mastery pairs; playstyles attacker/caster/pet/channel; weapon requirements honest `unknown` until weapon-mode fields parse |
| F2 staged funnel | `gdmm dev funnel` | three stages with evaluation-count budgets (defaults 50k/250k/1M), warm-started survivors, per-cell checkpoints with resume, markdown summary |
| F3 discovery policy | `gdmm discover --style --no-pets --class-pair` | one command from filters to funnel; damage-type and button-limit filters arrive after discovery results carry those metrics |
| F4 confidence gate | ranking rule + `--allow-approximate` | `unsupported` candidates rank below validated ones; labels always visible |

## Evaluation-count budgets

`SearchConfig.budget_evals` stops every run mode when the engine's own
evaluation counter reaches the value. Wall-clock timeouts stay
independent. Granularity: ALNS initialisation blocks are atomic between
checks (measured overshoot ~20k evaluations on a 30-budget synthetic);
funnel stages start at 30k+, so the slack stays proportionally small.

## Method for the acceptance run

- sweep: every skeleton at 30k evaluations, fixed seed per skeleton index
- survivors: top 24 re-run at 60k, warm-started from their saved specs
- finals: top 12 re-run at 120k into the global summary
- confidence labels carried through every stage; gate active by default

## Results

PENDING — filled from `evidence/m23/discovery/funnel.md` and cell
checkpoints when the run completes.

## Known limits carried forward

- Discovery confidence is dominated by `unsupported` labels today, so
  the gate's ordering effect grows as mechanics get modelled.
- Stage-3 cells can report zero DPS at small budgets while stage-4
  reruns produce large values (late first-feasible, the P3 finding).
- Checkpoint resume does not re-rank previously promoted stages after a
  gate-setting change.
- Weapon requirements are `unknown` on every skeleton until weapon-mode
  fields are parsed onto skills.
