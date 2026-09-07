# M32 trust closure evidence

Status: complete for the current configured-target retained-finalist diagnostic.
The historical M27 boss target is recorded separately and is not claimed as the
target for these rows.

The diagnostic loaded the installed model once and restored all 11 pooled
entries from `evidence/m27/discover-portfolio/lns.json`. The installed identity
was Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.

The current production configured target used was: zero resistances, DA 3000, armor 4000,
absorption 100, freeze-ineligible, single target, radius 6. The two existing
execution profiles were `practical` and `relaxed`. This diagnostic did not call
the M30 search or archive replay.

The retained specs omit `level`, so canonical restoration would default to 0.
The M27 start factory and report support historical level 100; restoring that
level makes all 11 current restored hashes match the recorded archive hashes.
The source archive target label is `boss`, with embedded context 30 resistances,
DA 2200, armor 1500, and literal absorption 0.7 (0.7 percentage points under
the current 0–100 contract; it is not normalized). The current production target
above is therefore a deliberate current-state comparison, not an exact M27
boss-target replay. The earlier level-0 diagnostic is superseded and remains
rejected.

## Restoration validity

The source `lns.json` has empty `devotions` and `devotion_stars` arrays and
`devotion_points_spent: 0` in all 11 pooled entries. The 30 start records in
`starts.json` have the same source shape. No devotion layout was manufactured.

Each entry was restored with the canonical
`gd_search::archive::build_from_spec_json` inverse and reserialized through
`build_spec_json`. After removing only target-context metadata, all 11 source
specifications matched their canonical serialization, including devotion
constellations, exact stars, and points. The JSON artifact records this as
`restoration.canonical_round_trip: true` and preserves the per-row devotion
fields in both execution reports.

The old level-0 comparison output is superseded and rejected. It used an
incomplete restoration and produced different evaluation numbers. The source
archive hashes are retained and all 11 match after historical level 100
restoration. The source was produced at code commit
`af0539b98d1ccf39630b0c5fa89b21e0920c9f72`; the hash match establishes build
restoration parity despite that historical producer identity.

## Finalist comparison

All 11 finalists were `approximate` absolute and relative confidence under
both executions. None was `unsupported`, so the trusted-finalist gate retains
all 11 on confidence alone. The archive predicate and numeric ordering remain
separate.

| row | retained hash prefix | practical DPS | relaxed DPS | delta | practical rank | relaxed rank |
|---:|---|---:|---:|---:|---:|---:|
| 0 | `7aac0c2b` | 1213.04 | 1213.04 | 0.00 | 7 | 6 |
| 1 | `2d209a81` | 495.77 | 492.15 | -3.62 | 10 | 10 |
| 2 | `15c8c03a` | 2064.91 | 1738.68 | -326.22 | 4 | 4 |
| 3 | `d83375f2` | 2069.52 | 2069.52 | 0.00 | 3 | 3 |
| 4 | `436b6625` | 1128.69 | 1128.69 | 0.00 | 8 | 8 |
| 5 | `488bf856` | 1566.65 | 1202.60 | -364.05 | 6 | 7 |
| 6 | `7c977902` | 304.14 | 299.88 | -4.26 | 11 | 11 |
| 7 | `9efd9608` | 3341.14 | 2696.72 | -644.42 | 1 | 1 |
| 8 | `cf8d0790` | 3184.99 | 2570.41 | -614.57 | 2 | 2 |
| 9 | `7b38f30e` | 1055.54 | 977.13 | -78.41 | 9 | 9 |
| 10 | `72454b98` | 1989.95 | 1694.12 | -295.83 | 5 | 5 |

Relaxed execution changed two ranks: rows 0 and 5 exchanged positions. The
top-two and rows 2, 3, 4, 6, 7, 8, 9, and 10 retained their relative order. No
trusted/blocked transition occurred.

## Confidence component coverage

The JSON artifact retains every component and reason for every report. The
recurring approximate components were headline auto-cast proc streams (`on
attack` or `when hit`), idle-window default attacks where present, supporting
life/DA/armor magnitudes, and supporting stat-window uptime assumptions.

The reports also retain modeled, rule-validated, and capture-validated
components, including stream scheduling, evaluated toggles/pressables/passives,
damage conversion order, and main-skill charge rules where applicable. No
unsupported component occurred in this cohort.

## Admission and coverage disposition

Production schema v2 persists confidence reports and includes them in entry
identity hashes. Unsupported entries are rejected before authoritative pooled
replay using `Confidence::is_blocking`; approximate entries remain eligible
with visible reasons. Fresh and resumed records use the same current-schema
identity checks.

The local search still uses `top_n=1`. The gate prevents an unsupported local
finalist from dominating trusted pooled entries, but it cannot recover a
trusted local candidate already discarded by that top-N selection. This
diagnostic closes the pooled trusted-admission gap, not local candidate
coverage.

Semantic disposition: `CONFIDENCE`, `PERSISTENCE`, and `EVIDENCE` only. No
evaluator number, archive predicate, numeric ranking rule, legality, policy, or
search strategy was changed. This is a finalist sensitivity diagnostic, not a
rerun of the M30 search/archive.
