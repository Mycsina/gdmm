# M49 Package A — canonical character level and import census

## Result

New save imports now emit a canonical integer `level` from the decoded
`SaveCharacter`, while retaining the same value as `source.level` metadata.
The parser assigns that one value to `Build.level` and `CharConfig.level`, and
uses it for attribute-budget validation. An explicit top-level value is
authoritative even when it differs from retained `source.level` metadata.
Source-neutral specs with no level continue to mean level 100; CLI output names
that assumption. A legacy save-derived spec with only `source.level` fails
closed and asks for reimport or an explicit canonical level. The GUI shows when
the editable level differs from retained imported metadata.

`parse_attributes(spec)` keeps its public signature and calls the same private
canonical resolver as `parse_build_spec`; there is no second level rule.
The caller audit also found and corrected two propagation gaps: optimize's
`SearchConfig.level` changed from hardcoded 100 to the parsed Build's level;
generic search changed from hardcoded 100 to `--init-build.level` when supplied
and remains 100 when unseeded. The shared `search_config_level` seam supplies
these two fields. The discovery-skeleton helper, static study-runner configs,
and `SearchConfig::default()` also use 100; each is unseeded and source-neutral.

## Field path and callers

`gd-app::character_spec` emits decoded save level → JSON top-level `level` and
`source.level` → `parse_build_spec` assigns `Build.level` and
`CharConfig.level`. Attribute budget validation uses `Build`'s canonical
level. Central validation and item-level requirements consume `Build.level`;
`EvaluationSession` reconstructs its `CharConfig` using the build's level.
CLI build passes the parser's returned `CharConfig` to its engine. CLI optimize
configuration takes its level from the parsed build. Generic CLI search takes
the level from `--init-build` when present and otherwise keeps its
source-neutral level-100 default. The product search configuration in
`gd-app` takes the build level. Canonical serialization in
`gd-search::archive::build_spec_json` already writes the build's level. The GUI imported-level view reads the parsed `Build.level` and
compares it with retained source metadata. No caller-specific budget override
was required.

## Parser integrity cases

One parameterized unit test exercises 12 cases: source-neutral omitted level
defaults to 100; source-only legacy level errors; explicit 47 overrides source
33; malformed values (0, 101, -1, 1.5, string, null) error; level 1 accepts
10 attribute points and rejects 11; and level 100 rejects 110. A second parser
test checks omitted-level Build/CharConfig equality at 100, explicit level 33
against source level 42, and save-derived source-only rejection. An import unit
test checks decoded level 33 is written to both canonical and source fields.

Live CLI smoke runs used existing Steam Cloud copies, read-only, with selected
main skills to exercise an evaluation path:

| Save | Input SHA-256 | Imported canonical/source level | CLI result level |
|---|---|---:|---:|
| Eric Cantona | `9fbd9da795d4502d8f31f28ef75134542f73574d9df8eca717a53e81db034750` | 33 / 33 | 33 |
| CCarlos | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` | 42 / 42 | 42 |
| Messi | `41bb93793f8d61d9e0f98eb6bf318eacca023f610ce408501775a15d8019b70a` | 24 / 24 | 24 |

The historical CLI output from commit `1acc23d` was `build level: N (specs
without top-level level default to 100)`. The follow-up code in
`501d65f` narrows that label to `build level: N (source-neutral specs default
to 100)`. The previous CLI capture is retained as historical evidence; it was
not rewritten or rerun to claim the newer wording. The source-neutral `{}` run
printed level 100 under the historical wording.
The DPS values from the three save runs are reproductions only, not expected
correctness values. Source-file hashes matched M48's `save-copies.tsv` before
and after the read-only runs.

## Independent raw-save level cross-check

The raw-save level claim is now independently cross-validated. The committed
[`A2-independent-decoder.md`](A2-independent-decoder.md) records the primary
current-format reader source and schema, exact input hashes, and structural
decode method; its [results](a2_decode_results.json) and
[manifest](a2_run_manifest.py) cover all nine indexed original Steam Cloud
copies. The independent reader decoded GDCX header v2 and archive v8, and the
header level equaled Block2 `BioLevel` for all nine files. In particular,
Eric=33, CCarlos=42, and Messi=24 match the values emitted by the gdmm importer
and the canonical levels in the M49 CLI reproductions. All nine originals
matched their indexed hashes before and after decoding.

This closes only the independent structural save-level claim. It does not
establish visible in-game level calibration, full allocation/gear conservation,
physical UID or seed parity, quest-owned point totals, or player usability of
the story-sign gear. Those claims remain open below.

## Seven-save M48 census (parser-produced artifacts)

This is a conservation inventory of fields present in the M48 parser-produced
specs, not proof that gdmm decoded every field correctly. The full per-slot
item/affix/component/augment/relic paths and all skill record/rank pairs are
retained in the linked JSON artifacts. `roll slots` counts serialized roll
records containing a schema field named `item_seed` (including zero values);
it does not establish physical item UID conservation. M48 emitted no main skill for these imports,
and warned that DPS would be zero until a main skill was selected. Current
live reruns selected skills only for Eric, CCarlos, and Messi.

| Save | Source metadata level* | Classes | Mastery | Attributes (phys/cun/spi) | Skill records | Gear layers present | Roll slots | Noted loss/unknown |
|---|---:|---|---|---|---:|---|---:|---|
| ASD | 52 | 1/4 | 6/50 | 38/8/6 | 18 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Relic, Ring 1, Ring 2, Shoulders, Waist | 13 | No physical item UID field in M48 spec; all imported seed values need independent comparison |
| Bate em mim | 100 | 2/5 | 50/50 | 94/15/0 | 21 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Off Hand, Relic, Ring 1, Ring 2, Shoulders, Waist | 14 | Same UID/seed comparison limit |
| CCarlos | 42 | 1/2 | 31/20 | 5/40/0 | 16 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Ring 1, Ring 2, Shoulders, Waist | 12 | `Head` is `records/storyelements/signs/signh.dbr`; its bytes/type/slot are not resolved in A |
| DamWin | 68 | 3/6 | 50/40 | 58/0/13 | 14 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Relic, Ring 1, Ring 2, Shoulders, Waist | 13 | No physical item UID field; seeds not independently compared |
| Eric Cantona | 33 | 1/6 | 20/15 | 6/29/0 | 16 | Amulet, Hands, Legs, Main Hand, Medal, Relic, Ring 1, Ring 2, Waist | 9 | No physical item UID field; seeds not independently compared |
| Messi | 24 | 1/9 | 10/11 | 23/0/0 | 12 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Off Hand, Ring 1, Ring 2, Shoulders, Waist | 13 | No physical item UID field; seeds not independently compared |
| Sabrina Carpenter | 35 | 3/10 | 15/40 | 19/13/1 | 12 | Amulet, Chest, Feet, Hands, Head, Legs, Main Hand, Medal, Off Hand, Relic, Ring 1, Ring 2, Shoulders, Waist | 14 | No physical item UID field; seeds not independently compared |

*The M48 source levels above are gdmm's own decoder output. Eric, CCarlos, and
Messi now also have canonical top-level values in the M49 import reproduction.
The independent structural level cross-check is recorded separately above;
this table itself remains a gdmm-produced census and is not an independent
decoder oracle.

The M48 import outcome file separately records two classInfo failures (`__asd`
and `_ggg`); these are rejected imports, not members of this seven-save
decoded census. A2 is independently reviewing the classInfo and story-item
shapes. The CCarlos story sign remains an explicit unresolved item mapping;
this level repair does not substitute a guessed helmet.

The skill and attribute point helpers include all permanent quest rewards:
13 skill points and 10 attribute points at every level. This is a maximum
budget assumption. No claim is made about points owned by these individual
saves without quest-completion evidence.

## Semantic disposition and limits

The change affects model representation, legality budgets, evaluation context,
interaction/output, and search coverage when candidate level budgets differ
(MODEL, LEGALITY, EVALUATION, INTERACTION, SEARCH_COVERAGE). Builds at
levels below 100 can now receive different level-sensitive requirements,
character stats, and point-budget checks than the old hardcoded level-100
interpretation; that is the intended correction. Ranking and reachable search
coverage may consequently change for such builds. No evaluator formula changed.
For identical resolved Build/context numbers, evaluator semantics are
unchanged. The existing resolved-build level is already part of the hashed
identity and is honored by evaluation, so this repair does not require a
formula identity bump. Canonical imported JSON gains a top-level `level` key;
this is an intentional input-schema addition. Existing M48 specs containing
only `source.level` now require reimport or manual explicit level; no migration
is performed.

Still unproved here: visible in-game level calibration; physical UID/seed
parity; whether M48's full allocations and gear correspond to copied save
bytes; player usability/game legality of the CCarlos story signs; and actual
quest-owned point budgets. These do not change the canonical mapping result,
but must stay open as evidence claims.

## Focused checks

- `cargo test -p gd-app level`: 3 passed, 28 filtered.
- `cargo test -p gd-cli parse_attributes_validates_shape_and_budget`: 1 passed, 0 failed (other binaries reported 0 filtered matches).
- `cargo test -p gd-cli search_config_preserves_seed_level_and_uses_that_level_for_budgets`: 1 passed (other binaries reported 0 filtered matches). The direct `SearchConfig` oracle checks level 33 gives 109 skill points / 42 attribute points; the source-neutral config stays at level 100 with 250 / 109.
- `cargo check -p gd-gui --tests`: passed; existing dead-code warnings only.
- `cargo fmt --all -- --check`: passed after follow-up edits.
- `git diff --check`: passed after follow-up edits.
