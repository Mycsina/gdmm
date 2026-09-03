# M27 bounded real-start preflight

Status: **three starts materialized**. This is a preflight and start-materialization
artifact. No `SearchEngine::run`, `run_diverse_search`, or LNS cell was run.

## Fixed study identity

The three ordinary `Build` values were loaded against the installed current
data. The recorded data provenance is
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` (the
requested `689bba...` fingerprint), with numeric evaluator fingerprint
`2866015982123520430`.

All starts use:

- level 100, classes `[2, 5]`, main skill
  `records/skills/playerclass02/grenado1.dbr`;
- one unbounded compiled policy: fixed mastery classes `[2,5]`, main-skill
  minimum rank 1, no baseline, no baseline-relative change budget;
- full player-usable `ItemDb` candidate domains, loaded from the same store;
- nominal roll mode;
- the `full-scale-grenado` celestial target (`60` enemy resists, DA `3000`,
  armor `4000`, absorption `100`, freeze ineligible);
- the `practical` execution profile;
- the accepted M26-C `BuildConstraints::ultimate()` nine-resistance hard-floor
  set;
- uniform compatible-action scheduling, one worker, product limits of 60,000
  ms, 2,000 full evaluator requests, and 20,000 allocator probes;
- study seeds `17, 29, 41, 73`.

`Build` remains target-independent; target and execution are study context, not
alternate build semantics.

## Materialized starts

| Start | Source | Canonical hash | Structural | Policy | Loadout | Requirements | Hard floors |
| --- | --- | ---: | --- | --- | --- | --- | --- |
| `owner` | `fixtures/import/owner_60420b38.gdc`, normal `gd-cli import-save` | `8949771906268911992` | pass | pass | pass | pass | pass |
| `survivalist` | `evidence/grenado-showcase/specs/survivalist.json` | `7766727270167650193` | pass | pass | pass | pass | pass |
| `high-dps` | `evidence/grenado-showcase/specs/high-dps.json` plus bounded repair | `7869614929133657701` | pass | pass | pass | pass | pass |

The hashes are pairwise distinct. The persisted specs are ordinary serialized
build specs, not owner-derived synthetic transitions. Their SHA-256 values are:

| Artifact | SHA-256 |
| --- | --- |
| `owner.json` | `3327a19d1bc5f8164bfe098ca217118085efd21a15eb96573ea138fe35fe91e5` |
| `survivalist.json` | `752119793be87f2749b85ef521ec17fa1e9693281e20068cfd129fbd8c3e114d` |
| `high-dps.json` | `49da15dce84fd3d28818b138edc014a4408961f82ba31580d7473675b2e1c477` |
| `manifest.json` | `aa629eea98592aebe0309d335ddd297d1468a024056b5438e8c9ee867e934970` |

## Repair provenance

The high-DPS source needed the accepted composed gear repair path to meet the
shared hard floors. The request exposed only `Head`, `Chest`, `Medal`, and
`Ring 1`, allowed one to four base changes, and authorized the existing addon,
attribute, and skill stages. It changed one base item (`Head`) and did not
change classes, mastery bars, main skill, devotion layout, or attributes; the
structural-family check therefore remained unchanged.

Every observed repair mutation is recorded in `manifest.json`. In compact form:

- base item: `Head`, `d205_head.dbr` -> `awakened/c116_head.dbr`;
- attachments: Head component and augment changed; Chest component and augment
  changed; Medal augment changed; Ring 1 component and augment changed;
- skills: `playerclass02/passive2` rank 10 -> `passive1` rank 10, and
  `playerclass05/chillingsurge2` rank 5 -> `playerclass02/thermitemines2_petmod`
  rank 5;
- attributes: unchanged;
- classes, mastery, main skill, devotion nodes: unchanged.

The repaired result then passed the complete final boundary: structural
validator, compiled policy, loadout legality, item requirements, constraint
report, canonical hash, and ordinary serialization. A repair that changed the
family key or a base slot outside the declared scope would have failed closed.

## Structural distance

Distances are Hamming/set distances over the persisted ordinary builds. Base
distance counts differing equipped item records; attachment distance counts
prefix/suffix/component/augment fields; skill distance counts differing skill
assignments; devotion distance is the symmetric difference of all devotion
nodes; attribute distance counts differing allocation components.

| Pair | Base slots | Attachments | Skills | Devotion nodes | Attributes | Family key same |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| owner / survivalist | 14 | 31 | 29 | 68 | 3 | no |
| owner / high-dps | 14 | 34 | 22 | 68 | 3 | no |
| survivalist / high-dps | 10 | 24 | 25 | 18 | 2 | no |

The pairwise distances are materially nonzero across base gear, skills, and
devotions. `owner` and `survivalist` are not synthetic transitions; they are
independent real sources. `high-dps` is a real showcase source with one
bounded, recorded repair and an unchanged family key.

The full per-field repair record, candidate counts for every player-usable slot,
gate reports, target, policy shape, seeds, budgets, and hashes are in
[`manifest.json`](real-starts/manifest.json). The three study inputs are
[`owner.json`](real-starts/owner.json),
[`survivalist.json`](real-starts/survivalist.json), and
[`high-dps.json`](real-starts/high-dps.json).

## Minimal matched study matrix

Run the same constrained `improve` route for each of the three starts at each
of the four seeds: `3 starts x 4 seeds = 12 cells`, one worker per cell, with
the fixed limits above. Preserve each initial build exactly and do not compare
cells with different policy, target, execution, domain, roll, or resource
identity. Persist cell status even when a cap stops it.

Record, per cell: completion/stop reason; initial and final canonical hashes;
initial and final objective under `practical`; accepted and distinct proposal
counts; improvement count and best gain; frontier size and pairwise
epsilon-front coverage; evaluator requests, allocator probes, and wall time;
and the first failing centralized gate, if any. Summarize per start by median
and interquartile range over the four seeds, then compare worst-start to
best-start medians.

Use these predeclared outcome rules, with `RESOURCE-LIMITED` taking precedence:

- **BROAD-ENOUGH:** all 12 cells complete under the declared limits; every
  start improves in at least 3/4 seeds; worst-start median final objective is
  at least 0.85 of the best-start median; and every pair has at least 0.50
  epsilon-front coverage in one direction or the other.
- **LOCAL-ONLY:** all 12 cells complete and each start has at least one
  improving seed, but at least one start's median is below 0.70 of the best
  start or a pair has below 0.25 bidirectional frontier overlap. This is basin
  sensitivity, not a controller failure.
- **RESOURCE-LIMITED:** fewer than 12/12 cells complete, any start has fewer
  than 3/4 completed seeds, or more than one cell is censored by a shared
  product cap. Do not infer basin behavior from this result; preserve the
  partial artifacts and report the active resource boundary.

These are study thresholds, not claims about the optimizer before the cells
run. The preflight itself establishes only that three honest, feasible,
current-fingerprint starts exist.

## Reproduction

The owner source was first produced through the normal import path:

```text
cargo run --release -p gd-cli -- --game-dir "$GAME" import-save \
  fixtures/import/owner_60420b38.gdc --main-skill grenado \
  --output /private/tmp/gdmm-m27-owner-import.json
```

The study-only materializer then loaded the current store and serialized the
three specs:

```text
cargo run --release --manifest-path tools/prototypes/Cargo.toml \
  --bin m27-prepare-starts -- "$GAME" evidence/m27/real-starts \
  /private/tmp/gdmm-m27-owner-import.json
```

Focused preflight gate: `cargo check --release --manifest-path
tools/prototypes/Cargo.toml --bin m27-prepare-starts` passed. No production
semantic code was changed.

The committed JSON files and manifest are the authoritative study inputs. A
fresh materializer process can choose a different equally ranked component or
augment because the production addon pool is iterated through unordered data;
the independent reruns observed this only in attachment choices. Each emitted
candidate still goes through the same centralized gates and family check. Do
not overwrite these persisted inputs when reproducing the LNS study; rerunning
the materializer is a new start-materialization observation and must receive a
new manifest/hash record.

## Invariants and disposition

This artifact exercises `INV-SEM-02`, `INV-SEM-03`, `INV-EVAL-01`,
`INV-SRCH-01`, `INV-SRCH-07`, `INV-SRCH-08`, `INV-SRCH-09`, `INV-SRCH-10`,
`INV-INT-03`, `INV-EPI-02`, `INV-EPI-03`, `INV-ENG-01`, and `INV-ENG-02`.
The materializer is study-only (`EVIDENCE` with bounded `SEARCH_COVERAGE`
diagnostics); it does not alter evaluator numbers, legality, policy,
ranking, persistence semantics, or production search behavior.
