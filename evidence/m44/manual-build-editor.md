# M44 manual build editor evidence

## Source-level implementation

- Added a Build page reachable after importing a character or starting a blank
  level-100 build with two distinct loaded masteries. Blank drafts allow empty
  allocations while the user edits; applying requires shared validation and an
  invested, verified attack as the main skill.
- The editor exposes level, both mastery bars, skill ranks, main attack,
  physique/cunning/spirit allocations, devotion stars, and all equipment
  layers. Applying a valid draft replaces the search baseline and invalidates
  the prior result context.
- Equipment choices use the existing item usability, slot-fit, affix-reach,
  Ascended, add-on, and Relic-bonus predicates. The picker includes localized
  item names, installed item icons where available, required levels, and
  record-level stats with a warning that they are not final rolled values.
  Choices above the draft level are visible with their requirement but disabled.
- Base replacement clears dependent affixes, Ascended, component, augment,
  Relic completion bonus when applicable, and the slot roll seed. Editing an
  imported build's gear requires an explicit transition to hypothetical
  nominal rolls; applying clears imported seeds and disables owned/imported
  modes. Non-gear edits preserve the imported roll mode.
- Per-slot layer checkboxes and global Skills/Devotions/Attributes checkboxes
  update the existing `ScopeMatrix` and canonical selector grammar. Lock all
  and Unlock all set the existing Clear and Everything presets. The existing
  whole-slot freeze control remains available for every slot.
- Equipment cards check layer availability through a shared-predicate visitor
  that stops at the first selectable result. They no longer materialize and
  sort candidate catalogs on each GUI frame; sorting occurs only after opening
  a picker. An already-equipped layer stays openable so it can be cleared.

## Verification

- `cargo fmt --all` completed successfully.
- `cargo fmt --all -- --check` passed.
- `cargo test -p gd-gui` passed: 63 passed, 0 failed.
- `cargo check -p gd-gui` passed.
- `cargo clippy -p gd-gui --all-targets` passed with existing workspace and
  test-style warnings.
- `git diff --check` passed.
- Tests cover dependent-layer and roll-seed clearing on base replacement,
  unchanged-base preservation, build-level picker gating, early-exit layer
  availability, imported-roll confirmation and clearing, exact-provenance
  preservation for non-gear edits, Apply baseline/result invalidation, invalid
  draft Apply/Search rejection, Lock all/Unlock all selector round-tripping,
  and the imported page transition.
- Interactive visual acceptance at wide and narrow window sizes was not run.

## Remaining integration note

The GUI picker prevents selecting an item above the draft's level. Existing
central build validation does not yet reject an already-imported over-level
base item. The parent owner has scoped that shared validator/search-parity fix
separately; M44 does not add GUI-only legality or claim that this validator gap
is fixed.

## Semantic disposition

This is an `INTERACTION` change. It composes `Build`, `BuildValidator`, item
eligibility helpers, and the existing `ScopeMatrix`. No evaluator, legality,
policy, ranking, search-coverage, persistence schema, or fingerprint code is
changed by M44.

## Requested behavior checklist

- [x] Start a blank draft or import a character into the Build editor.
- [x] Edit each equipment slot and select a base item through a searchable picker.
- [x] Offer empty Prefix/Suffix choices only where shared affix reachability finds
  applicable choices; offer the existing Component, Augment, Ascended, and Relic
  completion-bonus choices through their shared match predicates.
- [x] Edit level, both masteries, skill ranks, main attack, all three attributes,
  and devotion stars; keep incomplete blank drafts editable.
- [x] Show independent baseline-change controls for each supported equipment
  layer and for Skills, Devotions, and Attributes; Lock all and Unlock all map
  to the existing all-locked/all-editable scope presets.
- [x] Show localized names, available installed icons, level/requirements, and
  record-level stats; distinguish these values from final rolled build stats.
- [x] Apply or discard drafts; Search evaluates the applied baseline, and it is
  disabled while a draft differs from that baseline.
- [ ] Run live visual acceptance at wide and narrow sizes. The current
  environment did not provide an interactive GUI acceptance run.
