# Capture protocol — live-game validation

Current operational identity: Steam build `24825149`, data fingerprint
`689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a`, evaluator
`gd-evaluator-semantics-2026-09-20-v12`. The reported installed Game.dll
SHA-256 is
`07775a297050e84a846af1182731700614fb8b7bb41cca46b37fd24c90529387`.
No current owner sheet/tooltip capture exists. The old `160,642` sheet anchor
and `125,914` v9 model result are historical values from a different capture
and data identity, not a current parity measurement. This protocol describes
the controlled capture bundle needed for a current comparison.

## Rules for every capture

1. **State discipline**: disable all temporary buffs and procs unless the
   capture IS about that buff. Record toggles/forms/difficulty explicitly.
2. **Capture order per state** (do this once per state, in this order):
   - Export the save file (`player.gdc`) — needed for `gdmm import-save`.
   - Screenshot the complete character sheet (all tabs; resist list must be
     fully visible).
   - Screenshot the main-skill tooltip (full damage breakdown, min/max per
     type, cooldown, energy, cast time, weapon-damage %).
   - Screenshot every equipped item tooltip with advanced roll ranges shown
     (v1.3 UI: "12 Fire damage [8-14]").
   - Screenshot the skill tree page for the main skill + modifiers.
   - Record a one-line state note (what is equipped/toggled beyond the base).
3. **One change at a time**: repeat the full state capture after changing
   exactly one controlled input (the list below). Between captures, keep
   everything else identical — same gear, same points, same toggles.
4. **Naming**: `captures/<character>/<state>/` per state folder; files
   numbered; a `manifest.json` (template below) in the character folder
   describing all states.

## The controlled captures (minimum decisive set first)

Primary character: the level-100 Sorcerer (acceptance fixture basis).

| # | State | Change vs previous | Question it answers |
|---|-------|--------------------|----------------------|
| 1 | naked | unequip everything, zero spirit into skills | raw skill damage per level |
| 2 | equipped | full gear on | full tooltip vs ledger |
| 3 | +lightning | equip ONE item with +% lightning (record the exact item) | is %-type pool the 354-pt gap? |
| 4 | +alldmg | swap to ONE +% all-damage item | total-damage multiplier path |
| 5 | +spirit | +X spirit increments (2-3 steps) | Spirit contribution |
| 6 | +skill | ONE +skill item (e.g. +1 Grenado) | effective-level tooltip jump |
| 7 | +flatmod | ONE flat skill-modifier item | flat-pool path |
| 8 | +conv-global | ONE global conversion source item | conversion order |
| 9 | +conv-local | ONE local (transmuter/modifier) conversion | local conversion path |
| 10 | toggle-off / on | Vindictive Flame (or similar) off vs on | toggle stat leak |
| 11 | form-off / on | a shapeshift form off vs on (if available) | form state stats |

## manifest.json template

```json
{
  "schema": "gdmm-capture-set-v1",
  "character": "sorcerer-lvl100",
  "game_fingerprint": "d53bac85...",
  "game_version": "steam-build-24619876",
  "difficulty": "ascendant",
  "level": 100,
  "states": [
    {
      "name": "naked",
      "save_path": "captures/sorcerer-lvl100/naked/player.gdc",
      "screenshots": ["captures/sorcerer-lvl100/naked/sheet.png",
                      "captures/sorcerer-lvl100/naked/tooltip.png",
                      "captures/sorcerer-lvl100/naked/items/*.png"],
      "toggles": {"vindictive_flame": false},
      "form": null,
      "notes": ""
    }
  ],
  "rolls_observed": [
    {"item": "Amulet of X", "slot": "neck", "stat": "fire_damage",
     "nominal": 12, "min": 8, "max": 14, "observed": 11}
  ]
}
```

## Comparison flow (run by the tooling)

1. `gdmm import-save captures/<char>/<state>/player.gdc` → spec with rolls.
2. `gdmm dev ledger <spec>` → model terms (zero internal residual by contract).
3. `gdmm dev compare-capture <manifest.json>` → per-term table:

```
term                              model       game-derived       difference
raw skill damage                  ...
flat modifier pool                ...
converted lightning               ...
lightning percentage pool         2253        2607               +354
total-damage multiplier           ...
final tooltip minimum             ...
final tooltip maximum             ...
```

4. **No constant fitting.** Every unresolved difference must be traced to a
   named record field, engine behavior, or state-dependent rule — or the
   ledger decomposition must be extended. A difference that survives with
   no explanation is a bug report, not a fudge.

## Tooling additions (M21a Track A — `compare-capture`, `capture-rolls`, `mechanics-matrix`)

The tooling accepts ONLY the `gdmm-capture-set-v1` schema; any other schema
version is rejected with a clear error. All validation is fail-closed:
unsupplied fields render **pending** and are never inferred.

**Added optional manifest fields** (the template above stays valid):

- `main_skill` (top level): the record path or name fragment of the skill
  the tooltip comparison targets. `compare-capture` requires it to run the
  ledger and errors without it.
- `game_derived` (per state, optional object): the owner's recorded game
  values keyed by term key (below). A missing key renders "pending".
  Values must be numbers. A key that matches neither a term nor a ledger
  line is reported as an error (typo, or a term the skill does not have).

**Term keys** (the stable identities `game_derived` keys into; `{type}` is
the lowercase display name: `physical`, `fire`, `lightning`, ...):

| key | model value |
|---|---|
| `raw_skill_damage.{type}` | the skill + tree modifiers' own flat damage at the effective level (average) |
| `flat_modifier_pool.{type}` | item skill modifiers + global (non-weapon) flat damage |
| `converted_{src}_to_{type}` | flat damage converted into the type (one row per nonzero source) |
| `pct_pool.{type}` | the effective % damage pool (offensive{Type}Modifier + elemental + global + skill-side terms) |
| `total_damage_multiplier` | offensiveDamageMultModifier + offensiveTotalDamageModifier |
| `final_tooltip_min.{type}` / `final_tooltip_max.{type}` | the tooltip's displayed per-hit range (post-% pool, pre-resist/pre-crit) |

Every ledger line is appended as a row too ("+ any ledger terms"). The
model's final-tooltip min/max are the pipeline's min/max sides carried
through conversions and the % pool; in the unclamped case they average
exactly to the ledger's per-type hit.

**Save-derived life/energy are BASE inputs, not final-sheet truth.** The
save's block-2 health/energy are the naked (pre-gear) quantities (energy =
250 + 2×(spirit−50) exactly; health's formula is still open — the naked
captures arbitrate). `compare-capture` prints them labeled "BASE, pre-gear".

**Roll observations** (`rolls_observed`): each entry needs `item`, `slot`
(friendly: `neck`, `ring 1`, `main hand`, ...), `stat` (`fire_damage`,
`fire_percent`, or the exact data field name such as
`characterDefensiveAbility`), `nominal`, `min`, `max`, and `observed`.
`observed` and `nominal` must lie inside `[min, max]`. `capture-rolls`
attaches each observation to the corpus triple it uniquely describes (same
canonical slot/stat, range within half a unit of the data range); unmatched
or ambiguous observations fail the run — nothing is dropped silently.
With >= 100 observed rolls the four-question analysis (uniformity via KS,
quantization, same-item cross-stat correlation, seed-dependence) runs and
writes the verdict document; below that the run reports
"insufficient — need N more" and makes no inference.

## Update robustness (re-pin)

The manifest's `game_fingerprint`/`game_version` pin the capture to one game
build; every live-data fixture is governed by the build registry
(`fixtures/registry.json`, see `gd_data::registry`). When the installed game
build changes, `compare-capture`/`capture-rolls` fail with the actionable
`gdmm dev repin` message instead of an assertion diff. Re-pinning is
deliberate and reviewable: `gdmm dev repin --plan` writes the
old-pinned vs new-value diff to `fixtures/repin-diff.md`, and
`gdmm dev repin --yes` applies it (the commit of the diff is the review
step). Rows marked unresolved in the fixtures abort the re-pin loudly.

## Acceptance (M21a)

- A capture bundle exists: manifest + saves + screenshots, fingerprint-valid.
- `compare-capture` output table shows the multiplier gap resolved OR
  reduced to a precisely bounded, named-cause explanation.
- 100-300 observed rolls recorded (see rolls section in the brief).
- The mechanics/confidence matrix (M21a deliverable 8) updated from results.
