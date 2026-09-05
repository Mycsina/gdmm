# M31 — Installed-data drift reconciliation

Status: WAITING_FOR_EVIDENCE

## Why now

The installed Grim Dawn data is Steam build `24825149`, but the repository's
fixtures and strict live-data registry are pinned to older builds. M30 used
the installed data for its bounded retry and recorded one missing skeleton as
separate drift evidence. That observation is not a reviewed fixture refresh.

`gdmm` is unreleased. Obsolete fixture formats therefore need no compatibility
path or migration. Their historical evidence must remain readable and
unchanged.

## Decision/question

Can the installed `24825149` data be reconciled with the pinned fixtures as a
reviewed data refresh, and which failures are data drift, mutable-fixture
drift, semantic-output drift, or still unknown?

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
- `fixtures/registry.json`, fixture manifests, and
  `fixtures/repin-diff.md`;
- the `gd-data` census/registry path, `gd-model` import and transfer paths,
  and the focused live-data tests named by the drift preflight.

## Write set

Expected M31 writes are limited to:

- `evidence/m31/installed-data-drift-reconciliation.md`;
- a prospective, isolated `24825149` registry/archetype/capture diff, if the
  inputs are attributable and stable;
- a current control-plane pointer if the accepted disposition changes.

Do not rewrite `fixtures/`, old evidence, evaluator code, search code,
study outputs, or historical provenance. A wider write set is a stop/replan
event.

## Preflight facts

The current installed identity is:

| Field | Value |
|---|---|
| Steam build | `24825149` |
| executable SHA-256 | `5385c7a8b597df6d8cad64660c4aa4f41c27f1224585ff8603203cb78152e40e` |
| loaded-data fingerprint | `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a` |
| source | CrossOver Steam install, `steam-manifest` |

The repository pins are:

| Steam build | Data fingerprint |
|---|---|
| `24512838` | `1e81a1e4ec18809dde00e90a06ba7b1852f9da34e60fac2b3615af60dfc4aaf1` |
| `24619876` | `d53bac8537502b14add4cc7be727b118bb8d7b4774b8468aaea7c600f29eb04d` |

Relative to the latest pin, the installed census differs by `+11/+0/+0/+149`
records and `+27/+2/+4/+338` strings for root/gdx1/gdx2/gdx3. This is an
observed data-identity difference, not permission to repin.

The current failure inventory also contains mutable save/transfer inputs and
inherited semantic-output or owner-evidence gaps. It does not prove that any
evaluator number changed because of build `24825149`.

## Inputs/evidence

Preserve and cite:

- the installed Steam manifest, executable hash, loaded-data fingerprint,
  ARZ/ARC hashes, and direct census;
- all existing `24512838` and `24619876` registry, archetype, capture, save,
  transfer, and report identities;
- M26-C and M26-D failure inventories;
- M30's installed-build bounded retry and its missing-skeleton observation;
- fresh save, transfer, tooltip, and roll captures only when their build and
  fingerprint are recorded and the source input is stable;
- owner evidence only when the owner supplies it. Missing owner observations
  remain missing.

## Typed dispositions

Every changed fixture or failure must receive one disposition. Do not collapse
these into an unqualified “data drift” label:

- `DataIdentityDrift` — installed build/fingerprint is not a registered pin.
- `ConfirmedDataDrift` — the same attributable input changes under a
  prospective `24825149` identity, with parser/model cause isolated.
- `HistoricalFixtureIdentityMismatch` — an old fixture is correctly rejected
  because its recorded build/fingerprint differs; retain it unchanged.
- `MutableFixtureDrift` — a save or transfer input changed, or its provenance
  is not stable enough to attribute the failure to game data.
- `SemanticOutputDrift` — output wording or a modeled-support classification
  changed without causal proof of a data-record change.
- `OwnerEvidenceGap` — the required live observation is absent; do not infer
  it from installed data or test output.
- `UnresolvedCausalAttribution` — evidence is insufficient to choose among
  data, fixture, parser, model, and inherited-output causes; fail closed.

`ConfirmedDataDrift` is the only disposition that can support a prospective
248 fixture refresh. A refresh remains a separate owner decision and must not
rewrite old evidence.

## Scope

1. Freeze the current installed identity and mutable-input hashes in an
   isolated evidence workspace.
2. Generate a prospective `24825149` registry and archetype/capture diff.
   Keep `24512838` and `24619876` fixtures and provenance unchanged.
3. Obtain fresh attributable save, transfer, tooltip, and roll captures where
   the existing failure cannot distinguish data drift from mutable input
   drift.
4. Re-run the identity, parser, import, transfer, and semantic smoke gates.
   Record each observation with one typed disposition and its causal basis.
5. Report observations, derived results, decisions, and remaining unknowns in
   the M31 evidence artifact. Mark any changed claim as superseding the old
   claim without editing the old report.

No step may alter evaluator/search semantics. No blind repin is allowed.

## Causal proof requirements

Attribute a failure to build `24825149` only when all of these hold:

- the input save, transfer, capture, or record identity is stable and its
  source build/fingerprint is recorded;
- the installed and pinned identities are measured from the same canonical
  input or record;
- the changed record or field is isolated from parser, model, evaluator,
  owner-capture, and mutable-file causes;
- the focused gate reproduces the difference and a control on the pinned
  identity behaves as expected; and
- the report states the causal chain and its limits.

If any condition is missing, use `MutableFixtureDrift` or
`UnresolvedCausalAttribution`, as appropriate. Do not infer a data cause from
an identity-gate failure alone.

## Acceptance

- The report records the exact installed identity and all relevant pinned
  identities.
- Every observed failure has a typed disposition and a causal-proof status.
- Old fixture formats and historical reports remain unchanged and readable.
- No fixture is repinned without a reviewed decision backed by
  `ConfirmedDataDrift` evidence.
- No evaluator, search, ranking, legality, policy, or confidence semantics
  change is made.
- The report states whether a prospective 248 refresh is supported, rejected,
  or waiting for owner evidence. “Unknown” is an accepted result.
- Because `gdmm` is unreleased, obsolete fixture formats require no fallback
  or migration path; the old artifacts remain historical evidence only.

## Stop conditions

Stop and return `WAITING_FOR_EVIDENCE` if:

- any input changes during capture or cannot be tied to a build/fingerprint;
- a prospective registry or fixture cannot preserve old provenance;
- causal proof cannot separate data drift from mutable fixture, parser, model,
  semantic-output, or owner-evidence causes;
- the work requires a blind repin, an evaluator/search change, a study-output
  rewrite, or an undeclared impact class;
- an owner capture is the only remaining discriminator;
- a focused or full gate fails for a reason not covered by a typed disposition;
  or
- a compatibility fallback or migration path is proposed for unreleased
  historical formats.

A known identity mismatch is evidence to classify, not a reason to weaken a
  strict gate.

## Gates

Do not run live tests as part of task drafting. The M31 implementer should run
focused gates first, serially and with exact counts:

- installed `gd-cli dev census` and registry identity checks;
- `gd-data` identity/registry tests;
- `gd-model` import, roll-validation, and transfer tests;
- `gd-cli` capture/import protocol tests;
- `gd-search` live-data confidence/search smoke tests; and
- parser/semantic smoke tests for every prospective changed record.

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
- exact installed and pinned identities
- typed dispositions and causal proof
- unchanged fixture provenance
- focused and full gate counts
- evaluator/search semantic disposition: unchanged
- limitations and remaining owner evidence
- `MERGE`, `DO_NOT_MERGE`, or `WAITING_FOR_EVIDENCE`
