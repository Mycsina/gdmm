# M49 A2 — independent current-format save read

Status: independent structural decode succeeded on the authorized Steam Cloud
save originals. This confirms the bytes and typed record strings in the
header, character-level block, equipment block, and skill block. It does not
establish player usability for the story-sign records or verify game-side
class-selection rules.

## Reader and method

The source is `codeberg.org/alex-ilchukov/gdcx/v2`, tag `v2.0.0`, commit
`2fb9ed972547e8491d342908cfd50e2824e1f07ce6a466481186e334a972231d`
(annotated-tag object `eddfeefa8e59d6fa8b9f27b6069b17b381ee49eea60caefc6c410227c3f6ad10`).
Its README says it models all save/block versions used by Grim Dawn `1.2.1.6`
and `1.3.0.*`. Upstream `Decode` accepts archive version 8
(`upstream/decode.go:13–40`); `Header` explicitly supports versions 1 and 2
and its v2 fields are name, gender, raw `Tag`, level, hardcore, and expansion
(`upstream/header.go:8–17,27–53,60–101`). Archive v8 includes the ordered
versioned block sequence (`upstream/archive.go:92–108`). Block2 v8 carries
character level (`upstream/block2.go:96–110`); Block3 supports v4/v11 equipment
(`upstream/block3.go:8–10,192–230`); Block8 supports v5/v6/v8 skills
(`upstream/block8.go:8–10,53–139`); skill v2 carries raw skill-record names and
levels (`upstream/skill.go:91–103`).

SHA-256 fingerprints for the source files that define the reader/schema are:

| Upstream file | SHA-256 |
|---|---|
| `decode.go` | `e4e5bc732facce625dc511f51896c7c3188d28b892add36c8b766380329adace` |
| `header.go` | `1fe205d115f7a81c4c8aeccb5c1d4f329cdaa6b12e8429299be66733e323dd33` |
| `archive.go` | `bbb135dc8674656b72ab6ea42672cd9f1ce90d0aadcd0e5200a2030b6ea856c5` |
| `block2.go` | `4710f367898bcc615132896132d59576f06a917a55ddb7c06295aa11e1c46012` |
| `block3.go` | `0597b9bf8601659daa9455cdfe4839468cd0346e8852586f0eaaf3184b44a89c` |
| `block8.go` | `6b001e84643c3aa4debd6d9f4f8fbbc8e69257010a55ae32323f57c753dfef6a` |
| `skill.go` | `21a16ec6baf3b7734ebe26a66e09d16bc401933758f46b87a0898232af238f9b` |
| `context/new.go` | `953e29b70c061006743553ec5a26b9fb2b70d25a6c966e406e331a11cdce40b9` |
| `context/impl.go` | `831b7bb9c9594449746fce350628b30e4298b19644d67db0c73f143b8d23fb0d` |
| `pop/block.go` | `934df96defcba664f8c90a273ab874698d6ae016921e674a331611f87b8d2a2a` |
| `pop/state.go` | `879df0bac42d523cee54a647b5106c3659df91dc692ebfef6dfcd53df7ccf9d4` |

Go 1.25 is absent in this environment, so I translated only those upstream
schemas into [a read-only Python decoder](a2_decode_minimal.py). It accepts
only header v2/archive v8, bounds lengths and counts, checks each top-level
block kind and targeted block version, checks the complete body consumption of
decoded blocks, advances cipher state over skipped bodies, and rejects trailing
bytes. It does not modify saves. It does not decode skipped block contents.
The upstream source's cipher basis cites the old `gd-edit` implementation, so
the cipher routine itself is not claimed as independent derivation; the
versioned field schema and this implementation are independent of GDMM and
IAGrim. Upstream `pop.State` resets the state from the encoded marker rather
than comparing a checksum (`upstream/pop/state.go:7–20`), so this run does not
claim checksum validation.

The save-copy index preserves the exact original paths, byte counts, and
previously recorded SHA-256 values (`evidence/m48-product-audit/cli/save-copies.tsv`).
Before decoding, all nine originals existed and matched those recorded sizes
and hashes. After decoding, all nine still matched; no source save was written.
The script took the authorized original file paths as inputs, one file at a
time, without ARZ loading, compilation, uploads, or game capture.

## Results

All nine sources decoded with header v2 and archive v8. Header level matched
Block2 `BioLevel` in every source. The observed block versions and decoded
class tags were:

| Save folder label | SHA-256 (full) | Header tag | Header / BioLevel | Block3 / Block8 |
|---|---|---|---:|---|
| `_CCarlos` | `37c1286a69f3de196afdaea07a63896db0dfa158d88981f920194fd1a0859d6e` | `tagSkillClassName0102` | 42 / 42 | 11 / 8 |
| `_DamWin` | `8f883b63031544916f9e60dc8cb714e7736c489958ca901ef7212ec7ee11534b` | `tagSkillClassName0306` | 68 / 68 | 11 / 8 |
| `__asd` | `1bc373b6c4bb691bd51e78032cf32053556c6574fdb82133763b539a804aacb3` | `tagSkillClassName04` | 27 / 27 | 4 / 5 |
| `_asd` | `49ca0db96a1e3f6ad3b9b3d14b5caadcb9593a18691df8baf816ec10d71debc1` | `tagSkillClassName0104` | 52 / 52 | 4 / 6 |
| `_bate em mim` | `dd7980dc7d3fd3012a1d60d3a01857099cecf549dab9d7b2487df332c08995cf` | `tagSkillClassName0205` | 100 / 100 | 11 / 8 |
| `_eric cantona` | `9fbd9da795d4502d8f31f28ef75134542f73574d9df8eca717a53e81db034750` | `tagSkillClassName0106` | 33 / 33 | 11 / 8 |
| `_ggg` | `30bae4250906ba0f0ff8a18bdde81dea275b84b02ec9eff2e800fbd92dc920a3` | empty | 1 / 1 | 11 / 8 |
| `_messi` | `41bb93793f8d61d9e0f98eb6bf318eacca023f610ce408501775a15d8019b70a` | `tagSkillClassName0109` | 24 / 24 | 11 / 8 |
| `_sabrina carpenter` | `f004efdafb4f1b084e899521f95a2ef5575647388f4ba8c0a688d26c5042be34` | `tagSkillClassName0310` | 35 / 35 | 11 / 8 |

The exact per-source JSON summaries are in
[a2_decode_results.json](a2_decode_results.json). The runner below called the
independent reader on each of all nine indexed originals; it did not only hash
the six non-representative saves. Three representative field shapes explain
the previous import outcomes:

- `__asd` has the raw short header tag `tagSkillClassName04`, with Block8
  `MasteriesAllowed=2` and invested Block8 records under
  `records/skills/playerclass04/` (including `_classtraining_class04.dbr`,
  `eviscerate1.dbr`, and `wpattack0.dbr`). This shows a real single-class tag
  shape rather than an unreadable/missing field. Whether the game assigns that
  tag an exact localized display name remains a separate mapping question.
- `_ggg` has a genuinely empty header tag, header level 1 / Block2 level 1,
  `MasteriesAllowed=0`, and no allocated `playerclassNN` Block8 skill. Its
  Block3 equipment is ordinary gear paths. These bytes alone do not establish
  whether this is a valid pre-mastery character or an anomalous save; retain
  that distinction as unknown.
- `_CCarlos` has tag `tagSkillClassName0102`, Block8 masteries allowed 2, and
  invested skill records in both `records/skills/playerclass01/` and
  `records/skills/playerclass02/`. Independently decoded Block3 v11 equipment
  contains Head=`records/storyelements/signs/signh.dbr`,
  Torso=`.../signt.dbr`, Feet=`.../signf.dbr`, and
  Shoulders=`.../signs.dbr`.

The upstream library's equipment model identifies these as equipped-slot
record strings. The separately captured current 24825149 Store mapping resolves
them to the corresponding `ArmorProtective_Head/Chest/Feet/Shoulders` classes,
NPC tags, and armor templates. Together those observations rule out a save
decoder accidentally reading arbitrary bytes as those four equipped records.
They do **not** prove the records are player-usable: direct loot-bearing
references / `ItemDb::is_player_usable` membership remain unobserved. Keep the
four rows as `UNKNOWN_TYPED_GEAR_PLAYER_USABILITY`, as recorded in
`evidence/m49/C1-preflight.md`.

## Reproduction and limits

Run `python3 evidence/m49/a2_run_manifest.py`. It reads every exact original
path from the save-copy index, verifies the recorded size/hash before decode,
calls `Reader.decode()` on each file, rechecks size/hash after decode, and
writes the per-file summaries to [a2_decode_results.json](a2_decode_results.json).
All nine records therefore have both a complete targeted structural decode
and before/after hash evidence.

This is structural cross-validation on authentic current Steam Cloud files,
not a full independent semantic save import: non-target blocks are skipped by
their bounded framing, no evaluator is involved, and game-build ID was not
captured as part of this decoder run. No claims are made about the validity of
empty `Tag`, the localization of class tags, or player usability of story-sign
armor records.
