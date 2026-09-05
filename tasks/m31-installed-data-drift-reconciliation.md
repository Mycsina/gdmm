# M31 — Installed-data drift reconciliation

Status: WAITING_FOR_EVIDENCE

## Why now

The repository now uses the installed Grim Dawn Steam build `24825149` as its
only operational data identity. The old registry pins, fixture sets, formats,
and active tests were removed. M30 used the same installed data for its
bounded retry; its old/current comparison remains a causal fact for the M31
report, not an operational fixture.

`gdmm` is unreleased. Obsolete fixture formats therefore need no compatibility
path or migration. No removed operational artifact may be restored.

## Decision/question

Does the latest-only `24825149` identity have a causal reconciliation for its
remaining failures, and which are data drift, mutable-fixture drift,
semantic-output drift, or still unknown?

## Impact classes

`DATA EVIDENCE`

No other impact class is authorized. In particular, this task must not change
evaluator formulas, evaluator semantic identity, search behavior, ranking,
legality, policy, or persisted fixture meaning.

## Invariants

- `INV-SEM-04` — no fitted truth.
- `INV-SEM-05` — owner evidence is never inferred.
- `INV-EVAL-01` — identical identity means identical evaluation.
- `INV-EVAL-04` — unsupported headline mechanics fail closed.
- `INV-EVAL-05` — confidence registration is part of correctness.
- `INV-EPI-01` through `INV-EPI-04` — preserve evidence, identify
  applicability, separate fact/inference/decision, and resolve supersession.
- `INV-ENG-03` — use the smallest sufficient gate.
- `INV-ENG-05` — scope expansion is explicit.

## Read set

Read these before any capture or fixture decision:

- `STATE.md`, `ROADMAP.md`, `SYSTEM.md`, and this task;
- `docs/INVARIANTS.md` and `docs/EPISTEMIC_PROTOCOL.md`;
- `tasks/m30-discover-portfolio-productionization.md` and
  `evidence/m30/discover-portfolio-productionization.md`;
- `evidence/m26d/data-drift-preflight.md` and
  `evidence/m26c/m26c-close-report.md`;
- `fixtures/registry.json`, current fixture manifests, and active test
  inputs;
- the `gd-data` census/registry path, `gd-model` import and transfer paths,
  and the focused live-data tests named by the drift preflight.

## Write set

Expected M31 writes are limited to:

- `evidence/m31/installed-data-drift-reconciliation.md`;
- a current control-plane pointer if the accepted disposition changes.

Do not restore removed registry pins, fixture sets, formats, or active tests.
Do not rewrite historical evidence, evaluator code, search code, or study
outputs. A wider write set is a stop/replan event.

## Preflight facts

The current installed identity is:

| Field | Value |
|---|---|
| Steam build | `24825149` |
| executable SHA-256 | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| loaded-data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| source | CrossOver Steam install, `steam-manifest` |

Historical comparison identities, which are not current operational pins, are:

| Steam build | Data fingerprint |
|---|---|
| `24512838` | `1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1` |
| `24619876` | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` |

The old/current census comparison differs by `+11/+0/+0/+149` records and
`+27/+2/+4/+338` strings for root/gdx1/gdx2/gdx3. This is a historical causal
fact for the report, not permission to reintroduce an old pin or to change the
current identity without proof.

The current failure inventory also contains mutable save/transfer inputs and
inherited semantic-output or owner-evidence gaps. It does not prove that any
evaluator number changed because of build `24825149`.

## Inputs/evidence

Record and cite:

- the installed Steam manifest, executable hash, loaded-data fingerprint,
  ARZ/ARC hashes, and direct census;
- current `24825149` registry, archetype, capture, save, and transfer
  identities;
- M26-C and M26-D failure inventories as historical causal evidence only;
- M30's installed-build bounded retry and its missing-skeleton observation;
- fresh save, transfer, tooltip, and roll captures only when their build and
  fingerprint are recorded and the source input is stable;
- owner evidence only when the owner supplies it. Missing owner observations
  remain missing.

## Typed dispositions

Every changed fixture or failure must receive one disposition. Do not collapse
these into an unqualified “data drift” label:

- `DataIdentityDrift` — an installed or historical comparison identity does
  not match the identity recorded for that evidence.
- `ConfirmedDataDrift` — the same attributable input changes between the
  current `24825149` identity and a historical comparison, with parser/model
  cause isolated.
- `HistoricalFixtureIdentityMismatch` — a removed old artifact is correctly
  rejected in historical evidence; it is not a current compatibility target.
- `MutableFixtureDrift` — a save or transfer input changed, or its provenance
  is not stable enough to attribute the failure to game data.
- `SemanticOutputDrift` — output wording or a modeled-support classification
  changed without causal proof of a data-record change.
- `OwnerEvidenceGap` — the required live observation is absent; do not infer
  it from installed data or test output.
- `UnresolvedCausalAttribution` — evidence is insufficient to choose among
  data, fixture, parser, model, and inherited-output causes; fail closed.

`ConfirmedDataDrift` is the only disposition that can support a change to the
current 248 identity or its active fixtures. It does not support restoring old
pins, formats, or tests. Any change remains a separate owner decision.

## Scope

1. Freeze the current installed identity and mutable-input hashes in an
   isolated evidence workspace.
2. Audit active registry, fixture, format, and test paths. Remove any stale
   pre-248 operational reference found by the audit; do not edit historical
   reports merely because they state old/current facts.
3. Obtain fresh attributable save, transfer, tooltip, and roll captures where
   the existing failure cannot distinguish data drift from mutable input
   drift.
4. Re-run the identity, parser, import, transfer, and semantic smoke gates
   against the current 248 identity.
   Record each observation with one typed disposition and its causal basis.
5. Report observations, derived results, decisions, and remaining unknowns in
   the M31 evidence artifact. The report may state old/current causal facts,
   but must not restore their operational artifacts.

No step may alter evaluator/search semantics. No blind repin is allowed.

## Causal proof requirements

Attribute a failure to build `24825149` only when all of these hold:

- the input save, transfer, capture, or record identity is stable and its
  source build/fingerprint is recorded;
- the current and historical comparison identities are measured from the same
  canonical input or record;
- the changed record or field is isolated from parser, model, evaluator,
  owner-capture, and mutable-file causes;
- the focused gate reproduces the current result and available historical
  evidence supplies a stable control; and
- the report states the causal chain and its limits.

If any condition is missing, use `MutableFixtureDrift` or
`UnresolvedCausalAttribution`, as appropriate. Do not infer a data cause from
an identity-gate failure alone.

## Acceptance

- The report records the exact current 248 identity and any historical
  comparison identities it uses.
- Every observed failure has a typed disposition and a causal-proof status.
- The active tree contains only the current 248 registry, fixture set, formats,
  and tests; removed old operational artifacts are not restored.
- No current identity or fixture is changed without a reviewed decision backed
  by `ConfirmedDataDrift` evidence.
- No evaluator, search, ranking, legality, policy, or confidence semantics
  change is made.
- The report states whether the current 248 identity is causally supported,
  rejected, or waiting for owner evidence. “Unknown” is an accepted result.
- Because `gdmm` is unreleased, obsolete fixture formats require no fallback
  or migration path; old/current facts may remain in evidence, but old
  operational artifacts do not.

## Stop conditions

Stop and return `WAITING_FOR_EVIDENCE` if:

- any input changes during capture or cannot be tied to a build/fingerprint;
- stale operational artifacts cannot be removed without an undeclared impact
  class;
- causal proof cannot separate data drift from mutable fixture, parser, model,
  semantic-output, or owner-evidence causes;
- the work requires a blind repin, an evaluator/search change, a study-output
  rewrite, or an undeclared impact class;
- an owner capture is the only remaining discriminator;
- a focused or full gate fails for a reason not covered by a typed disposition;
  or
- a compatibility fallback or migration path is proposed for removed formats.

A known identity mismatch is evidence to classify, not a reason to weaken a
strict gate.

## Gates

Do not run live tests as part of task drafting. The M31 implementer should run
focused gates first, serially and with exact counts:

- installed `gd-cli dev census` and registry identity checks;
- active-tree checks for stale pre-248 registry, fixture, format, and test
  references;
- `gd-data` identity/registry tests;
- `gd-model` import, roll-validation, and transfer tests;
- `gd-cli` capture/import protocol tests;
- `gd-search` live-data confidence/search smoke tests; and
- parser/semantic smoke tests for every changed current record.

At the integration boundary, run the accepted project gates:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features
cargo nextest run --release --profile fast
cargo nextest run --release --profile full --no-fail-fast
cargo test --doc --workspace
```

Record known identity, mutable-fixture, semantic-output, and owner-evidence
failures separately. Do not make a full gate green by changing fixtures or
production semantics.

## Evidence output

`evidence/m31/installed-data-drift-reconciliation.md`

The report must separate:

- observation;
- derived result;
- causal interpretation;
- product/fixture decision; and
- remaining unknown or owner dependency.

## Handoff

- SHA
- impact classes: `DATA`, `EVIDENCE`
- invariants
- exact current and historical comparison identities
- typed dispositions and causal proof
- latest-only 248 fixture and format identity
- focused and full gate counts
- evaluator/search semantic disposition: unchanged
- limitations and remaining owner evidence
- `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`
