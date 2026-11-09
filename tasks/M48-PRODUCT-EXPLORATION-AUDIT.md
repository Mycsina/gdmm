# M48 — GUI, CLI, and build-diversity audit

Storage update (2026-11-08): the owner removed the evidence collection after
consolidation into the [existing GD wiki](../../knowledge/README.md). Original
output paths inside historical command blocks are obsolete. Do not recreate
them; update the relevant wiki topic instead.

Status: COMPLETE, 2026-10-01

Result: [root product audit](../../knowledge/09-gdmm-architecture.md#dated-gui-and-cli-acceptance-limits-m37m48). Evidence
collection covered live GUI use, serial CLI execution, current-game pet data,
and public-build/GD Stash intake. Blocked/untested cases are explicit. No
production semantics or game saves changed; generated audit scratch was cleaned.

## Scope and preflight

Current main is `cf66fb9`. GUI and CLI compose the shared application/session
boundary. Prior evidence emphasizes Grenado Sorcerer and Commando; current
visual acceptance, diverse class combinations, and pet accuracy have gaps.

This task is `EVIDENCE` only. Relevant modules are `gd-gui`, `gd-cli`, `gd-app`,
`gd-session`, the canonical model, evaluator/confidence, and search/archive.
Relevant invariants: `INV-SEM-05`, `INV-EVAL-04`, `INV-EVAL-05`,
`INV-SRCH-01`, and `INV-SRCH-04`.

Inputs: current code, STATE/SYSTEM/INVARIANTS, existing current evidence,
installed game data, copied save inputs, and attributed public build sources.
Writes: this brief, STATE audit index, and [the GD wiki](../../knowledge/09-gdmm-architecture.md#current-scope-and-workflow-2026-11-08).
No production edits, live save writes, fabricated captures, or new mechanics.

## Evidence collection

- GUI: real screenshots and interaction observations for configuration,
  import/blank editing, equipment layers/locks, skill picker, search/results,
  tooltips, resize behavior, and deliberate user-input errors.
- CLI: actual command/exit/output/timing observations for import, validation,
  evaluation, confidence, comparison, bounded improve and failure cases.
- Diversity: public builds and local fixtures selected across mastery pairs
  and mechanic families, including pet and player-scaled summons; record
  original source/version and each conversion's fidelity/loss.
- Pets: record parsing/evaluation/search contributions and confidence;
  identify independently observable expectations and unverified assumptions.

Workers return observations and artifacts, not product conclusions or ranked
recommendations. Root interprets evidence, reproduces critical cases, and
prioritizes limitations, pain points, and demonstrated successes.

## Resource and acceptance rules

One build owner; heavy searches run serially without competing builds.
Use existing release binaries after verifying source identity. Keep an explicit
case manifest, raw logs, command lines, timing/budget/termination reason, and
baseline/candidate identities. Never call budget-limited outcomes optimal.
No unit-suite pass count substitutes for current end-to-end observations.

If GUI access, external data, or conversion blocks a case, report the exact
block and continue independent cases. Stop and ask before a production change
or game-save mutation. Preserve owner files and M39 worktrees.

Completion: root report links to a compact coverage matrix and reproducible
raw evidence, distinguishes implementation facts from game accuracy, and
states tested/untested class and mechanic families.
