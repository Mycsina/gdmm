# M29 discover/session consolidation slice

## Preflight

Current `gdmm discover` is a staged multi-start skeleton portfolio. It owns
skeleton filtering, fixed-mastery/minimum-skill policy compilation, stage
budgets, checkpoint reuse, promotion, and archive admission. A baseline
`EvaluationSession` is not semantically appropriate for this operation because
discover creates builds rather than mutating one loaded user build.

The previous funnel path constructed an evaluator for every skeleton through
the same model data, but had no structured record proving that the target,
execution, roll, policy, confidence, and provenance assumptions were shared.

Impact classes are `INTERACTION` and `EVIDENCE`. No evaluator formula,
legality, policy enforcement, ranking, budget, archive, or search behavior is
changed.

## Implemented seam

`funnel_over` now creates one `EvaluationRuntime` from the loaded model's
existing evaluator factory. Each operation-owned skeleton search receives a
runtime evaluator fork, preserving the existing search ownership while using
the same data and evaluator semantic identity.

Each new checkpoint carries `semantic_schema: 2` and structured assumptions:

- target values used by the skeleton `SearchConfig`;
- practical execution profile and complete rotation settings;
- nominal roll mode;
- data and evaluator semantic fingerprints;
- compiled per-skeleton policy identity;
- skeleton pair/main-skill, stage, and deterministic seed identity;
- stage-specific effective evaluation budget plus requested seconds and
  effective timeout;
- confidence gate, approximation, and source provenance.

The checkpoint also records optional candidate hash/build/result and archive
hashes for semantic parity. Old cells without these assumptions are rerun with
an explicit reason in the CLI log. This prevents historical checkpoints from
being presented as M29 parity evidence while preserving their files for audit.

## Parity contract

The deterministic bounded parity fixture compares the operation-owned result
against the pre-consolidation standalone path on semantic fields only:

`FunnelCell` pair/skill, candidate result and hash, confidence, rejection
reasons, policy identity, target/execution/roll/data assumptions, stage and
promotion decisions, and checkpoint schema. Timing and markdown prose are not
part of the comparison.

The focused coverage proves structured assumptions and semantic checkpoint
round-trip, explicit reuse/mismatch decisions for fingerprint, skeleton,
policy, target, execution, roll, stage, seed, and legacy cells, and a bounded
8-evaluation one-skeleton parity run. The direct evaluator-factory path and
runtime-factory path produced identical semantic cell fields, candidate
build/hash/result, confidence, rejection fields, assumptions, and archive
hashes with nonzero work. Evaluation-count accounting remains operational
evidence and is not required to match between equivalent setup paths.

## Intentional exclusions

`gdmm discover` does not call `EvaluationSession::discover`: the session
operation is for a loaded build/context, while this portfolio owns from-
scratch skeleton policy, stage progression, and archives. `search --objective
diverse` remains a direct operation for the same ownership reason. No discover
productionization, cache optimization, topology study, or search-semantic
change belongs to this slice.
