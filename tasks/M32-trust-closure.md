# M32 — Discover trust closure

Status: IMPLEMENTED — current-target evidence accepted; historical M27 target is
recorded as a separate source context.

## Scope

Close the production discover admission gap without changing evaluator
formulas, archive dominance, or numeric ranking. Every production archive entry
now carries the shared evaluator confidence report. Entries whose absolute
confidence is `unsupported` are rejected before pooled archive replay;
approximate entries remain eligible and retain their component reasons.

Checkpoint schema and entry identities include the report. Fresh and resumed
operations therefore use the same fail-closed admission contract.

## Impact and non-goals

Impact classes: `CONFIDENCE`, `PERSISTENCE`, `EVIDENCE`.

The existing `Confidence::is_blocking` rule is reused. No new confidence level,
numeric rank key, evaluator formula, search strategy, or archive predicate is
introduced. Local `top_n=1` remains unchanged: filtering before pooled replay
prevents an unsupported local finalist from dominating trusted pooled entries,
but cannot recover a trusted candidate that local top-N already discarded.

## Evidence obligation

Re-evaluate the 11 retained M27 builds under the recorded configured target and
under practical and relaxed execution. Record report components, DPS, rank
changes, and the limitation that this is a finalist sensitivity diagnostic,
not a rerun of the M30 search/archive.

## Diagnostic preflight and source disposition

The retained source is `evidence/m27/discover-portfolio/lns.json`. Its 11 pooled
`build_spec` records contain empty `devotions` and `devotion_stars` arrays and
`devotion_points_spent: 0`; the 30 start records in `starts.json` have the same
shape. This is observed source state, not an invitation to invent a devotion
layout. Restoration therefore uses the canonical
`gd_search::archive::build_from_spec_json` inverse and checks canonical
`build_spec_json` round-trip parity, including all devotion fields, before any
evaluation. The prior comparison output is superseded because it did not
establish historical level restoration and its temporary devotion interpretation
was rejected.

The retained specs omit `level`, which the canonical inverse defaults to zero.
The M27 start factory and report support historical level 100, so the diagnostic
restores that level and verifies all 11 historical archive hashes. The current
production configured target is the primary comparison target. The source
archive's `boss` context (30 resistances, DA 2200, armor 1500, literal absorption
0.7, i.e. 0.7 percentage points under the current 0–100 contract) is recorded
separately without normalization; this evidence makes no claim that the current-target
comparison is an exact replay of the M27 boss-target evaluation.
