# M38 player-facing import and search UX

Implementation evidence for the save-derived skill picker, runtime skill icons,
player-language search controls, and typed baseline-confidence error handling.
This change preserves the shared search, policy, and evaluator semantics.

## Implemented behavior

- Save reading runs in a background worker. The GUI lists only invested skills
  whose mastery requirement is met; the player selects a localized name, icon,
  mastery, and hard rank before the Import action becomes available. The
  canonical skill path remains internal to the search request.
- Skill icons come from the configured installation's expansion/base
  `resources/UI.arc` archives. The GUI reads the raw `skillUpBitmapName`, strips
  the leading `ui/`, and resolves the lower-case ARC entry through `ArcIndex`.
  No game artwork is copied into the repository. Native textures are cached per
  session. Unsupported or absent images use the labeled generic fallback.
- The TEX decoder accepts only TEX v2 / DDSR, the exact audited RGB pixel flag,
  zero FourCC, 32x32 dimensions, 24- or 32-bit pixels, a matching declared file
  length, and exact uncompressed pixel length. It converts BGR24 to opaque RGBA
  and the audited 32-bit Grim Dawn layout to RGBA. Corrupt dimensions and
  compressed/unsupported declarations are rejected before pixel conversion.
- Damage aggregation options have readable labels and descriptions. The
  selected encounter is explicitly identified as the survival value shown in
  the Results plot.
- Advanced selectors use a multiline editor, grammar-derived suggestions,
  plain descriptions, inline validation, and an Apply action below the editor.
  Singular domain prefixes can find canonical plural suggestions. The shortcut
  is Ctrl+Space on non-Mac platforms and Command+Space on Mac.
- Required-item locks use rows and autocomplete from localized,
  player-usable base-item names. Counts and current equipped name matches are
  shown. Preview and explanatory copy follow the existing `LockSpec` substring
  matching behavior; no new exact-path lock semantics were introduced.
- The Relic-only cell is labeled “Relic completion bonus” and explains its
  scope. Summary and lock copy describe build parts and unchanged slots without
  “editable layer” or “frozen slot” jargon.
- Successful freshness checks are quiet. Changed/unreadable save states give a
  direct instruction to inspect and import the current save again. The bounded
  five-preference explanation appears in Results.
- `gd-app` returns a typed unsupported-baseline-effect error with effect names,
  relevance, record, and reason. The GUI shows player-facing copy and keeps
  technical record/reason details behind disclosure; error handling does not
  parse arbitrary diagnostic strings.

## Verification

- `cargo check -p gd-gui`: passed.
- `cargo test -p gd-gui -p gd-app`: 46 GUI tests and 27 application tests
  passed; no failures.
- `cargo clippy -p gd-gui -p gd-app --all-targets`: passed with existing
  workspace warnings; no errors.
- `cargo fmt --all -- --check` and `git diff --check`: passed.
- Focused cases cover two-stage import, mastery unlock/rank listing, raw DBR
  icon mapping, ARC path normalization, generated BGRA32/BGR24 decode bytes,
  malformed texture rejection, selector suggestion grammar, scope copy, item
  match preview, save invalidation copy, and typed confidence-error disclosure.

The inherited icon audit at
`/Volumes/Projects/gd/gdmm-worktrees/m38-player-acceptance/evidence/m38/skill-icons.md`
records the installed-data identity, Grenado DBR-to-ARC mapping, a real 32-bit
texture header, and the 1,391-icon format census. It reports 1,099 BGRA32 and
292 BGR24 files. The real Grenado header has `DDPF_RGB` (`0x40`) and zero
channel masks; the decoder therefore uses the observed Grim Dawn byte layout
rather than requiring standard DDS channel masks. A raw BGR24 texture was not
available in that audit work area; BGR24 conversion is covered with generated
bytes and the corpus census.

## Remaining acceptance

No live character import/search or visual wide/narrow-window acceptance was
performed for this implementation. The existing task still requires an
interactive import-to-Results check against the configured Grim Dawn install.
`ArcIndex::get` materializes a named local archive entry before the TEX decoder
checks its exact size; this is scoped to the user-selected installed game data
directory and was not changed in the shared archive reader.

## M38 player-review blocker follow-up

This follow-up supersedes the aggregation, main-skill, selector-shortcut,
item-lock, owned-item-source, and confidence-copy bullets above:

- The aggregation heading and all five choices describe survival across
  encounters. The selected-encounter description states that other encounter
  floors still apply, and the Results plot note says it shows the selected
  encounter individually.
- The import picker admits only invested, unlocked, active attack templates
  with nonzero damage data in the loaded DBR record. Mastery bars, passive and
  modifier nodes, toggles, buffs, pet summons, and other nonattack skills are
  excluded. An active attack without verifiable DBR damage appears in a
  separate unavailable group with a reason. Available choices are grouped by
  mastery.
- The selector editor has a visible `Browse selectors` button that opens the
  complete grammar catalog. Ctrl+Space opens that list while the editor is
  focused; the platform-specific Command shortcut copy was removed.
- Required-item rows are validated before the Run control is enabled. An
  incomplete row shows its inline reason and blocks Search until it is fixed or
  removed.
- Hypothetical item autocomplete uses the player-usable catalog. Owned mode
  asynchronously collects the selected save, transfer, GDIA, and envelope
  sources, then derives suggestions and match counts only from those rows.
  Unreadable, unresolved, or empty selected sources show a validation state;
  source reads stay on the worker thread. Owned lock counts preserve the
  existing case-insensitive substring rule.
- Unsupported-effect player copy resolves known records to localized skill or
  item names and says that gdmm does not calculate the effect yet. Raw record
  paths, mechanics, and reasons remain in Technical details.

Focused follow-up coverage includes exact survival labels and descriptions,
attack filtering and unavailable classification, complete selector-catalog
availability, invalid-row Run gating, owned catalog substring counts and
asynchronous source-error state, and localized confidence copy. See the
follow-up commit's gate output for the passing test count: 50 GUI tests and 27
application tests passed; Clippy, formatting, and diff checks passed with
existing workspace warnings. No live character import/search or visual
wide/narrow-window acceptance was performed.

## BGR24 sample update

The review after the initial implementation commit located a real BGR24 icon
in the installed base `resources/UI.arc`:
`skills/icons/class01/skillicon_blitz1_down.tex`. It is 3,212 bytes with a
3,200-byte TEX payload. Its header matches the real BGRA32 sample: 32x32,
DDSR header size 124, pixel-format size 32, RGB flag `0x40`, zero FourCC, and
zero R/G/B/A masks. Its bit depth is 24. This supersedes the earlier statement
that no raw BGR24 sample was available. The decoder now rejects nonzero channel
masks, and the adversarial test covers that rejection. The installed archive
was inspected read-only; no asset was copied into the repository.

## Final player-review follow-up

This follow-up supersedes the prior confidence-presentation, selector-browser,
selected-encounter scoring/tooltip, and owned-catalog freshness descriptions
above:

- Results now show one plain reliability label (`Supported`, `Approximate`, or
  `Unable to verify`) with a short player-facing reason. Raw absolute/relative
  labels, capture classifications, mechanics, record paths, relevance, and
  internal reasons appear only under `Technical details`. Unsupported baseline
  effects retain localized names, state that gdmm cannot calculate the effect
  yet, and suggest trying another character/build or waiting for support.
- `Browse selectors` opens a bounded, searchable palette with its own filter
  and scroll area. Entries are generated from the shared subsystem/part/slot
  enums and accepted only when the shared parser accepts them. Descriptions
  identify changed layers: `gear` covers base items, prefixes, suffixes, and
  the completion bonus on Relics while excluding Ascended bonuses, components, and augments;
  bare slots follow the parser's base/prefix/suffix/Ascended behavior, with the
  relic bonus added only for Relic.
- The selected-encounter tooltip says that the selected encounter supplies the
  survival score and that its optional minimum applies only to that encounter.
- Owned catalog refresh records SHA-256 content stamps for the selected source
  files. Search entry and the visible refresh action perform collection on a
  worker. Before an owned search, a worker rechecks source hashes: unchanged
  sources proceed without recollecting inventory; changed sources refresh the
  suggestions and revalidate locks before the Run button is available again.
  Source read failures remain visible validation errors.
- The GUI's collapsible nested `if let` was replaced with a let-chain.

Verification: `cargo test -p gd-gui` passed all 52 GUI tests. Strict package
Clippy passed with `cargo clippy -p gd-gui --no-deps -- -D warnings`; the
all-targets strict check also passed with the existing test-only
`field_reassign_with_default` lint allowed. `cargo fmt --all -- --check` and
`git diff --check` passed. No live import/search or visual acceptance was run.

## Results energy copy follow-up

Results show `Can sustain this skill: Yes/No` prominently, then report energy
cost in energy per second and recovery time in seconds. The UI does not expose
the raw internal feasibility boolean. The focused copy test covers both
feasibility labels and the units. `cargo test -p gd-gui` passed all 53 tests;
formatting passed.

## Integrated M38 checkpoint

The player-facing implementation is merged on `main` through `2f0fb9b`
(`redesign native GUI workflow`), `2d48011` (`extend M38 player UX acceptance`),
and `b2f6269` (`make M38 controls player-facing`). Follow-up implementation
commits include `4dc2c9b`, `70e50d2`, `2026a47`, and `ea023de`. The current
scope copy says that the search may change the build; it omits equipment-cell
counts. Reviews of the integrated changes were approved.

Final engineering gates passed: workspace release nextest reported 1,320
passed and 69 skipped; the focused integration run reported 656 passed and 52
skipped. Focused GUI/application gates reported 53 GUI tests and 27 application
tests before merge. Workspace release check, formatting, documentation, and
Clippy passed. The verified skill-icon mapping and installed-archive runtime
implementation are recorded in `skill-icons.md`.

The release GUI binary builds and launches. Live interaction acceptance remains
pending because `@oai/sky` Computer Use requires `NODE_REPL_TRUSTED_SERVICES`,
which is unavailable in the current environment. Thus import, improve,
responsive layout, result inspection, settings restart, and JSON-save
interaction have not been accepted through the live GUI in this checkpoint.
This is an environment/tooling blocker, not evidence that those paths passed.

The exact current save also remains unsupported by the separate
`prefixunique`/Waist Woven Cord import applicability issue documented in
`live-import-blocker.md`. Do not change M38 GUI semantics to bypass it. Current
status: `IMPLEMENTED / ACCEPTANCE-PENDING`; complete live acceptance against a
known-supported save when Computer Use is available, then rerun the exact save
after the separate `MODEL`/`LEGALITY` work.
