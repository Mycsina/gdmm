# M33 Ascended gear and survival semantics

Status: accepted implementation evidence; raw owner live-save E2E and live
calibration remain unavailable.

## Identity and source evidence

- Operational data: Steam build `24825149`, fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`.
- The v11 character-save item layout contains one `ascended_name` field. The
  canonical build therefore stores one dedicated Ascended record per slot.
- Transfer-stash parsing also preserves `ascended_2h_name`. No character-save
  field, nonempty local item, or game-backed selector establishes how to use
  it. Gear advice rejects a nonempty value instead of evaluating it.
- Installed data contains 167 ascending tables and 989 reachable Ascended
  leaves: 640 Common-tier, 283 Rare/Epic/Legendary-tier, and 66 regular
  offense/defense leaves. Their jitter is zero.
- The current eight-character Steam Cloud corpus was parsed from the installed
  v11 saves on 2026-09-09; all equipped `ascended` fields were empty. It is
  therefore parser/import evidence, not evidence of a nonempty live equipped
  Ascended item. No current Steam Cloud save has equipped Ascended, so raw
  owner live-save E2E is unavailable and no live calibration is claimed.
- Deterministic nonempty evaluation is covered with the installed-data fixture
  `fixtures/acceptance/m33-ascended-live.json`: the Legendary
  `d013_head.dbr` base accepts regular armor leaf `ad301a.dbr`. `gd-cli build`
  succeeds against build `24825149` and fingerprint
  `689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`; the
  same fixture without the dedicated field is in
  `fixtures/acceptance/m33-ascended-live-baseline.json`. The Ascended build
  raises the modeled head DA from 1916 to 1956 while preserving the other
  reported DPS value (776), proving the dedicated source reaches evaluation.
- A prior installed-data pair using `ao308a` on the same base also evaluated
  successfully (DPS 222142 -> 222394; target-specific leech 1.3 -> 1.7/s).
  The previously attempted `ao308c` injection is excluded: it is a
  weapon1h-offense leaf and central validation correctly rejects it on Head.

## Accepted semantics

The canonical item composition is:

```text
base + ordinary prefix + ordinary suffix + dedicated Ascended + addons
```

Ascended is a fixed zero-jitter source. Imported roll reconstruction continues
to consume only base, prefix, and suffix randomness. Additive stats, skill
levels, target-scoped skill modifiers, pet stats, grants, conversions, and
life leech enter their existing evaluator paths. Build hashes use a distinct
source tag, so a prior build with no Ascended field retains its old structural
hash while an Ascended selection changes identity.

Central validation requires a known reachable ascending-table leaf, the
correct item family/tier, a compatible slot, and a level-valid record. An
Ascended leaf placed in the ordinary prefix or suffix field is invalid.
Ordinary search excludes Ascended leaves and only preserves imported selections.

## Survival and resistance audit

The survival optimizer is lexicographic:

1. six no-heal TTW values, sorted weakest first;
2. six `life regen + target-specific ADCTH` values, sorted weakest first;
3. the normal feasible rank, ending in DPS.

No-heal TTW intentionally removes sustain while retaining mitigation, health,
armor, absorption, and circuit breakers. The accepted Grenado runs had all
sustain TTW values capped at 300 seconds, so no-heal TTW provided the useful
primary separation. This explains the large DPS sacrifice: any strict
improvement in the weakest no-heal vector outranks DPS, which is only the final
tie-break. M33 repairs the prior zeroed DPS tie field; it does not change this
objective order.

The four accepted optimizer runs enforced 80% on the nine nonphysical
resistances after Ascendant/Ultimate penalties. Every final report had zero
constraint violations. Scopes 1, 2, and 4 ended at effective values
`86,86,86,96,106,132,172,92,83`; scope 3 ended at
`120,120,120,99,100,106,112,114,83` in fire, cold, lightning, poison, pierce,
aether, chaos, vitality, and bleeding order. No overcap floor was requested.

Static survival previously read only main-skill leech. It now consumes the
same per-target evaluator result as the allocator and includes modeled item and
devotion proc healing. Permanent granted toggle/passive records also retain
their authored ADCTH chance pairing.

## Explicit limits

- Direct life-restoration skills and healing-received modifiers remain an
  unsupported channel: `characterHealIncreasePercent`, `skillLifeBonus`, and
  `skillLifePercent` families are registered as unsupported.
- Target life-leech resistance is not modeled because `TargetProfile` has no
  evidenced value.
- DoT and pet damage remain explicit zero-healing sources. Retaliation leech
  eligibility and ADCTH above 100% are not live-validated.
- The Grenado comparisons establish evaluator behavior and local search
  improvements. They do not establish global optimality or live-game survival
  calibration.

## Semantic disposition

- Identical builds with no Ascended record keep their Ascended contribution at
  zero; builds with the new field now evaluate that source.
- Static survival numbers can rise where modeled proc healing exists.
- Equal survival vectors can now select higher DPS.
- Legal/policy-feasible identity and persistence include the dedicated field.
- Evaluator semantic identity is `gd-evaluator-semantics-2026-09-09-v11`.

## Verification

- Focused legality, folding, skill-modifier, skill-level, ADCTH, hash,
  persistence, policy, kernel, session, gear-advice, proc-healing, and ranking
  tests.
- `cargo test -p gd-model save_v11_round_trip_parses_the_writer_output`:
  passed; `cargo test -p gd-model parses_v11_fields_theme_and_unknown_raw_value`:
  passed; `cargo test -p gd-model ascended_tables_classify_tiers_and_gate_item_eligibility`:
  passed. The live CrossOver transfer parser test also passed with
  `GDMM_REAL_TEST=1`.
- The focused sustain/ranking checks passed: five evaluator leech tests,
  `gd-survival::source_aware_leech_input_extends_survival`, and the two
  `OptimizeRank` ordering tests (sorted no-heal maximin before the DPS tie).
- `cargo fmt --check`: passed.
- `cargo clippy --workspace --all-targets --all-features`: passed.
- `cargo nextest run --release --profile fast`: 1184 passed, 68 skipped, 2
  slow.
- `cargo nextest run --release --profile full`: 1246 passed, 6 skipped, 10
  slow.
- Workspace doctests: 9 bins, 0 tests, 0 failures.
- Raw owner live-save E2E is unavailable because no current Steam Cloud save
  has equipped Ascended; no live calibration is claimed.
