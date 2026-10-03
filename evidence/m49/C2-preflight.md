# C2 exact-owned preflight

Status: read-only preflight; no C2 implementation or runtime gate has been run.

## Current evidence and boundary

The C2 task requires a complete physical row per equipped slot, distinct IDs,
exact layers/seeds, correct reassignment after a slot move, source freshness,
and archive/session replay. It explicitly excludes attachment stock
consumption from this proof (`tasks/M49-PRODUCT-CORRECTNESS-PLAN.md:356-393`).
Package 0 deferred stock-attachment mutation; C1 evidence must not be read as
proof of that separate contract.

`OwnedItemInstance` represents a physical copy with source ID, every layer,
all three seeds, both reroll counters, and `stack_count`
(`crates/gd-model/src/inventory.rs:102-149`). Its source identity includes the
player or transfer file hash and location; `LegacyPool` is explicitly only a
path-only candidate, not exact ownership (`inventory.rs:35-48,58-100`). C1's
current M48 census preserved 210 player-plus-transfer rows and their source
fingerprints with zero unresolved rows (`evidence/m49/C1-preflight.md`,
`evidence/m49/C-owned.md:16-27`).

Current CCarlos data contains two physical copies of the same ring base and
prefix but distinct item seeds, `1868884265` and `330638325`
(`evidence/m49/C1-preflight.md:58-59`). This is a real duplicate-copy identity
fixture; the two rows are not interchangeable when exact seeds are requested.
The independent current-format decoder also established that four story-sign
records are physically present as equipped records
(`evidence/m49/A2-independent-decoder.md:96-107`). Current ItemDb usability
does not independently establish that they are generally lootable
(`evidence/m49/C-owned.md:28-36`). C2 therefore proves “this exact as-held
source row”, not global loot legality.

Gear and its attached layers are selected as one row by
`SearchEngine::apply_owned_row`, which writes base, prefix, suffix, component,
augment, Ascended layer, relic completion bonus, and seeds together
(`crates/gd-search/src/search.rs:5822-5851`). By contrast,
`build_pools` restricts `item_pool` only for base items and fills addon pools
from all compatible ItemDb records (`search.rs:12479-12515`). The row's
`stack_count` is preserved but is not decremented by this candidate path.
Thus a changed component/augment is permitted only when represented by a
different complete owned gear row; this path does not consume a separately
owned attachment or enforce stock quantity. Do not claim stock consumption.

Fixed item/addon skill bonuses are parsed record fields
(`crates/gd-model/src/items.rs:625-649`, parser at `items.rs:808-829`); they
are not item roll seeds. The item roll engine reconstructs base/prefix/suffix
rolls from the slot's item seed (`crates/gd-model/src/build_spec.rs:376-438`,
`crates/gd-model/src/rolls.rs:5-23`). Component/augment seeds remain in
physical identity and provenance, but are not a license to mutate their
fixed record bonuses as randomized stats.

## Exact baseline resolver gap and minimum reuse

There are two baseline resolvers with different ambiguity behavior:

* `gd-app`'s private `resolve_owned_baseline_candidate` collects all complete
  layer/seed matches and errors when more than one row matches
  (`crates/gd-app/src/product.rs:1513-1565`). It uses
  `CandidateBuild::from_owned` after selecting unique rows.
* The CLI's duplicate helper uses `.find()` and returns the first match
  (`crates/gd-cli/src/main.rs:5379-5433`). If the build has no slot-roll
  entry, its `is_none_or` check admits every copy with the same base/layers;
  there is no ambiguity rejection. With roll entries, it checks all five
  stored roll fields, then still accepts the first match if duplicate rows
  remain identical on the represented fields.

Smallest reuse: expose the existing product resolver as
`pub(crate)`/`pub` in the already-public `gd_app::product` module (avoid
`lib.rs`, currently B1-owned), then make CLI delegate to it and remove the
duplicated resolver. Retain complete-layer matching and source fingerprints.
The shared helper should require exactly one unused exact physical row per
equipped slot and fail when zero or multiple rows match. Do not resolve by
arbitrary iteration order, base path alone, or `.find()`. If the resolver's
current duplicate behavior considers rows equivalent after all represented
fields, C2's exact-owned policy still requires failing ambiguity unless a
separate contract proves these copies interchangeable.

Relevant baseline entrypoints are the product resolver above and CLI
`Improve --item-pool` setup (`crates/gd-cli/src/main.rs:268-326`); CLI
`inventory-build` emits the inventory envelope (`main.rs:392-407,2906-2917`).
`OwnedSources::resolve_with_reader` fingerprints the files it reads and rejects
unresolved rows before owned improvement (`crates/gd-app/src/product.rs:145-180`).
The serialized envelope is a snapshot: CLI improvement reads its envelope
JSON, so it cannot independently detect that an underlying save/transfer
changed after envelope creation. For freshness proof, rebuild the envelope
from current files and pass the resulting fingerprints to replay; do not treat
the envelope's old hash as a live reread.

`CandidateBuild::roll_seeds` projects attached row seeds into the evaluation
build; provenance identity includes source fingerprints and full attached rows
(`crates/gd-model/src/build_spec.rs:247-293`). Source-fingerprint validation
fails when an expected source is missing or changed (`build_spec.rs:299-313`).
Persisted archive rows expose `candidate_against` for current-source
validation; `ImprovementFile::reconstruct_archive` uses it before inserting
owned rows (`crates/gd-search/src/archive.rs:1735-1757,2242-2295`).
`EvaluationSession::improve_candidate_with_source` performs a stricter complete
fingerprint-map comparison (`crates/gd-session/src/session.rs:1711-1752`).
There is no current CLI archive-replay command; a CLI saved Build spec alone
does not carry the physical row sidecar. Archive/session replay should be
proved through the current API/tests or a specifically implemented CLI path,
not inferred from `--save` output.

Existing focused tests cover seeded duplicate-copy selection and mismatched
roll rejection (`gd-cli/src/main.rs:14235-14294`), owned archive provenance
round-trip/stale-source rejection (`gd-search/src/archive.rs:2870-2931`), and
session stale-fingerprint rejection (`gd-session/src/lib.rs:3150-3187`). They do
not yet establish the real copied player-plus-transfer C2 workflow or the
ambiguous unseeded duplicate rejection in both app and CLI paths.

## Minimum C2 acceptance proof after release

Use the copied M48 CCarlos player and transfer sources already indexed in
`evidence/m49/C1-preflight.md`; record current source hashes before and after
the read-only workflow. Run `gd-cli inventory-build` over player plus all
three transfer inputs, then owned `improve --item-pool` with the real imported
baseline. Check the emitted candidate sidecar and archive against the
independently enumerated source rows, including the two CCarlos ring seeds.

For a small exact-assignment oracle, enumerate physical row assignments for
the changed slots. Require every equipped slot to map to exactly one unused
row whose base, every represented layer, all seeds, and reroll counters match;
compare unchanged slots byte-for-byte as rows. Include (1) moving a compatible
row while clearing its old slot, (2) filling a new slot with a different
instance ID, (3) the same-base/different-seed rings, (4) missing-source and
changed-source negatives, and (5) ambiguous same-base/layer rows with omitted
slot rolls, which must fail closed. Reconstruct the owned archive/session
against current fingerprints and verify identity survives; repeat against a
changed or missing contributing fingerprint and require rejection.

The primary independent oracle is row-by-row physical source identity plus
source-file hashes, not optimizer score or collector success. Minimal touched
production files if implementation is released: `crates/gd-app/src/product.rs`
for the shared exact resolver and `crates/gd-cli/src/main.rs` for delegation
and focused CLI tests. No model schema, source matcher, archive format, or
stock-consumption changes are indicated by this preflight.
