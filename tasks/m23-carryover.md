# M23 carry-over registry

Items from the previous plan (tasks/model-save-plan.md) that the M23 spec
does not name. They stay on the list. Each entry names the wave where the
item must land.

| Item | Why it matters | Must land before |
|---|---|---|
| `--save` writes nothing under the archive-balanced objective | `gdmm improve` must save results | Wave 3, C1 |
| Spec shape: `devotions` and `devotion_stars` cannot both exist | Warm-start legalization must accept one canonical shape | Wave 2, B2 |
| Simple English for all CLI text + a gate test | The owner's standing rule; `gdmm improve` adds new help text | Wave 3, C1 |
| Dedup targets: celestial preset, TYPE_NAMES, Objective::name | Reduces drift between crates | Any quiet slot |
| Repo hygiene: .DS_Store, evidence bloat | Keeps the tree clean | Any quiet slot |
| Rotation-mode sheet line prints 0.0 | Small evaluator fix | Wave 1, A2 |

## Mapping from the superseded plan

| Old task | Now |
|---|---|
| T1 granted skills | Wave 1, A1 |
| T2 display deltas | Wave 1, A2 |
| T3 attribute requirements | Wave 2, B1/B2 |
| T4 spec I/O fixes | Carry-over table above |
| T5 archive life dimension | Wave 5, E1 (optional dimension, not permanent) |
| T6 STE scrub | Carry-over table above |
| T7 dedup and hygiene | Carry-over table above |
| T8 gd-save crate | Wave 9, H1 (deferred by design) |
| T9 evaluation cache backbone | Wave 8, G1/G2, correctness first in P0-C |

## Rules that carry over

- All user-facing text is Simple English.
- One agent per crate at a time.
- One build at a time in the shared target directory, or one target
  directory per worktree.
- Report actual test counts. Never gate against an old hardcoded number.
