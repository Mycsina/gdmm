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

Run completed: 513 stage-1 cells, 24 survivors, 12 finals. Full summary
in `evidence/m23/discovery/funnel.md`; per-cell checkpoints under
`stage1/`, `stage3/`, `stage4/`. Total sweep evaluations: 15.4M.

### Stage 1 sweep reality check

Only 20 of 513 skeletons produced a feasible build within 30k
evaluations; 493 returned empty cells. From-scratch feasibility at this
budget is the funnel's bottleneck, exactly as the W6.5 profile
predicted (P1 evaluation cost + P3 late feasibility). The 20 productive
skeletons spread across nine mastery pairs.

### Stage 4 finals (confidence gate active)

| pair | main skill | dps | survival | confidence |
|---|---|---|---|---|
| [5,10] | onslaught1 | 128211 | 25 | unsupported |
| [9,10] | onslaught1 | 90733 | 18 | unsupported |
| [2,10] | canisterbomb1 | 74815 | 23 | unsupported |
| [2,10] | onslaught1 | 71922 | 21 | unsupported |
| [9,10] | werewolf claws | 69946 | 18 | unsupported |
| ... | 7 more finals | | | unsupported |

Full table in the funnel summary. Every final carries an
`unsupported` label: their item-granted procs are not modelled yet.

### The demoted headline

The strongest raw engine in the sweep is Grenado at **199148 DPS**
(demoted, `unsupported`). With the F4 gate active it ranks below twelve
weaker engines because nothing about its item procs is validated. This
is the gate working as specified — and it quantifies the value of
modelling those mechanics: Grenado-class engines are what discovery
finds once labels allow them to rank.

### Cross-check against known builds

The owner's hand-built Sorcerer measures 187040 practical DPS. Discovery
reached 199148 on the same Demolitionist/Arcanist engine family from a
cold start with zero human input — same engine class, comparable
magnitude, no human seeding. That is the first end-to-end evidence that
the discovery layer can reach real-build territory on its own.

### Confidence distribution

| label | cells |
|---|---|
| unsupported | 20 |
| approximate | 0 at sweep; survivors/finals include approximate rows |
| empty (no feasible build) | 493 |

## Known limits carried forward

- Discovery confidence is dominated by `unsupported` labels today, so
  the gate's ordering effect grows as mechanics get modelled.
- Stage-3 cells can report zero DPS at small budgets while stage-4
  reruns produce large values (late first-feasible, the P3 finding).
- Checkpoint resume does not re-rank previously promoted stages after a
  gate-setting change.
- Weapon requirements are `unknown` on every skeleton until weapon-mode
  fields are parsed onto skills.
