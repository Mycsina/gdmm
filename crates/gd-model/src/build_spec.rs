//! The build specification: the user's character definition (skills,
//! devotions, gear) plus the optimizer's main-skill hint. Pure data — the
//! evaluation of a `Build` lives in `crate::build`.

use std::collections::{BTreeMap, HashMap};

use crate::items::Slot;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillPoints {
    /// skill path -> hard points invested
    pub points: HashMap<String, u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DevotionSet {
    /// Fully selected constellations, used by optimizer-generated builds.
    pub constellations: Vec<String>,
    /// Exact selected devotion star skill paths, used by imported/manual
    /// builds. This representation is mutually exclusive with
    /// `constellations`; validation rejects builds that populate both.
    pub stars: Vec<String>,
    /// Points spent (defaults to the selected star count if 0).
    pub points_spent: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GearChoice {
    /// base item path per slot
    pub items: HashMap<Slot, String>,
    /// prefix/suffix affix paths per slot
    pub prefix: HashMap<Slot, String>,
    pub suffix: HashMap<Slot, String>,
    /// GDX3 Ascended bonus record per slot. This is a separate item layer,
    /// not a prefix or suffix, and does not consume the item roll stream.
    pub ascended: HashMap<Slot, String>,
    /// augment path per slot
    pub augment: HashMap<Slot, String>,
    /// component path per slot
    pub component: HashMap<Slot, String>,
    /// Selected relic completion-bonus LootRandomizer leaf.
    pub relic_bonus: Option<String>,
}

/// Per-slot roll seeds from an imported save (`import-save` attaches them
/// under the spec's `"rolls"` object). The seed engine replays the
/// item seed over the slot's base/prefix/suffix records to reconstruct the
/// exact in-game stat values ([`imported_slot_rolls`]); a slot without
/// seeds (hand-written specs) folds at the nominal values.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SlotRollSeeds {
    pub item_seed: u32,
    pub component_seed: u32,
    pub augment_seed: u32,
    pub seed_rerolls: u32,
    pub affix_rerolls: u32,
}

/// Character-specific total point ceilings, including spent and unspent points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PointBudgets {
    pub skills: u32,
    pub attributes: u32,
    pub devotions: u32,
}

impl PointBudgets {
    /// Hypothetical maximum, assuming all permanent quest rewards are earned.
    pub fn maximum(level: u32) -> Self {
        Self {
            skills: crate::charsheet::skill_points_total(level),
            attributes: crate::charsheet::attribute_points_total(level),
            devotions: crate::devotions::DEVOTION_POINT_BUDGET,
        }
    }

    /// Reject ceilings that exceed the modeled game maximum at this level.
    pub fn validate_for_level(self, level: u32) -> Result<(), String> {
        let maximum = Self::maximum(level);
        for (name, value, limit) in [
            ("skill", self.skills, maximum.skills),
            ("attribute", self.attributes, maximum.attributes),
            ("devotion", self.devotions, maximum.devotions),
        ] {
            if value > limit {
                return Err(format!(
                    "{name} point budget {value} exceeds maximum {limit} at level {level}"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Build {
    pub level: u32,
    /// None assumes the hypothetical maximum, including all quest rewards.
    pub point_budgets: Option<PointBudgets>,
    pub classes: [u8; 2],
    pub mastery: [u16; 2],
    pub attributes: [u16; 3], // physique, cunning, spirit
    pub skills: SkillPoints,
    pub devotions: DevotionSet,
    pub gear: GearChoice,
    /// Explicit main skill path (used by the search engine).
    pub main_skill: Option<String>,
    /// Roll seeds per slot (keyed by slot name, e.g. `"Chest"`), present on
    /// imported builds.
    pub rolls: std::collections::BTreeMap<String, SlotRollSeeds>,
}

impl Build {
    /// Resolve explicit ceilings against modeled maxima; validation separately
    /// rejects invalid explicit metadata instead of silently accepting it.
    pub fn resolved_point_budgets(&self) -> PointBudgets {
        let maximum = PointBudgets::maximum(self.level);
        match self.point_budgets {
            Some(budget) => PointBudgets {
                skills: budget.skills.min(maximum.skills),
                attributes: budget.attributes.min(maximum.attributes),
                devotions: budget.devotions.min(maximum.devotions),
            },
            None => maximum,
        }
    }
}

/// A complete search candidate: the canonical build plus the physical rows
/// that supplied its equipped gear.  Ordinary/hypothetical candidates leave
/// `owned_items` and `source_fingerprints` empty, preserving the existing
/// `Build`-only path.  Owned rows are keyed by their destination slot so a
/// duplicate physical copy remains distinguishable even when all structural
/// build fields are equal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CandidateBuild {
    pub build: Build,
    pub owned_items: BTreeMap<Slot, crate::inventory::OwnedItemInstance>,
    pub source_fingerprints: BTreeMap<String, String>,
}

/// Serializable sidecar for a candidate.  `Build` intentionally remains a
/// pure structural value, so archives and checkpoints can persist this sidecar
/// without changing the legacy build-spec format.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CandidateProvenance {
    pub source_fingerprints: BTreeMap<String, String>,
    pub owned_items: BTreeMap<String, crate::inventory::OwnedItemInstance>,
}

impl CandidateProvenance {
    /// Reattach a persisted sidecar to its canonical build. Unknown or
    /// duplicate slot names fail closed instead of silently dropping rows.
    pub fn into_candidate(self, build: Build) -> Result<CandidateBuild, String> {
        let mut owned_items = BTreeMap::new();
        for (name, item) in self.owned_items {
            let Some(slot) = crate::items::SLOTS
                .iter()
                .copied()
                .find(|slot| slot.name() == name)
            else {
                return Err(format!("unknown candidate provenance slot {name:?}"));
            };
            if owned_items.insert(slot, item).is_some() {
                return Err(format!("duplicate candidate provenance slot {name:?}"));
            }
        }
        CandidateBuild::from_owned(build, owned_items, self.source_fingerprints)
    }
}

impl CandidateBuild {
    /// Wrap a structural build without changing its legacy semantics.
    pub fn new(build: Build) -> Self {
        Self {
            build,
            ..Self::default()
        }
    }

    /// Build a candidate from exact physical equipped rows.  Every row must
    /// agree with the canonical gear layers for its slot; otherwise callers
    /// could evaluate a row's rolls against a different item.
    pub fn from_owned(
        build: Build,
        owned_items: BTreeMap<Slot, crate::inventory::OwnedItemInstance>,
        source_fingerprints: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let candidate = Self {
            build,
            owned_items,
            source_fingerprints,
        };
        candidate.validate()?;
        Ok(candidate)
    }

    /// Build an owned candidate for a source-constrained search. Every
    /// equipped base slot must have one distinct physical row; callers may
    /// use [`from_owned`] for partial provenance while transporting a
    /// mutation, but a source-constrained score must use this complete form.
    pub fn from_owned_complete(
        build: Build,
        owned_items: BTreeMap<Slot, crate::inventory::OwnedItemInstance>,
        source_fingerprints: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let candidate = Self::from_owned(build.clone(), owned_items, source_fingerprints)?;
        for slot in crate::items::SLOTS {
            if build.gear.items.contains_key(slot) && !candidate.owned_items.contains_key(slot) {
                return Err(format!(
                    "owned candidate is missing a physical row for {}",
                    slot.name()
                ));
            }
        }
        Ok(candidate)
    }

    /// Validate source identity and the physical row's complete equipped
    /// layer.  Empty rows are valid for slots with no equipped base.
    pub fn validate(&self) -> Result<(), String> {
        if !self.owned_items.is_empty() && self.source_fingerprints.is_empty() {
            return Err("owned candidate requires source fingerprints".to_string());
        }
        let mut instance_ids = std::collections::BTreeSet::new();
        for (slot, item) in &self.owned_items {
            item.validate_identity()?;
            if !instance_ids.insert(&item.instance_id) {
                return Err(format!(
                    "owned candidate reuses physical instance {} across slots",
                    item.instance_id
                ));
            }
            if !item.is_exact_physical() {
                return Err(format!(
                    "owned candidate row {} is not an exact physical instance",
                    item.instance_id
                ));
            }
            let source_key = item.source.fingerprint_key();
            let Some(fingerprint) = self.source_fingerprints.get(source_key) else {
                return Err(format!(
                    "owned candidate row {} has no {} source fingerprint",
                    item.instance_id, source_key
                ));
            };
            if fingerprint.is_empty() || fingerprint != item.source.fingerprint() {
                return Err(format!(
                    "owned candidate row {} source fingerprint does not match {}",
                    item.instance_id, source_key
                ));
            }
            if !item.ascended_affix_2h_record.is_empty() {
                return Err(format!(
                    "owned item {} carries unsupported second two-handed Ascended metadata",
                    item.instance_id
                ));
            }
            // Relic save rows may retain cosmetic/legacy fields; their
            // gameplay completion bonus is checked against the canonical layer below.
            if *slot != Slot::Relic
                && (!item.modifier_record.is_empty() || !item.transmute_record.is_empty())
            {
                return Err(format!(
                    "owned item {} carries modifier/transmute data that Build cannot represent",
                    item.instance_id
                ));
            }
            if item.base_record != self.build.gear.items.get(slot).map_or("", String::as_str)
                || item.prefix_record != self.build.gear.prefix.get(slot).map_or("", String::as_str)
                || item.suffix_record != self.build.gear.suffix.get(slot).map_or("", String::as_str)
                || item.component_record
                    != self
                        .build
                        .gear
                        .component
                        .get(slot)
                        .map_or("", String::as_str)
                || item.augment_record
                    != self.build.gear.augment.get(slot).map_or("", String::as_str)
                || item.ascended_affix_record
                    != self
                        .build
                        .gear
                        .ascended
                        .get(slot)
                        .map_or("", String::as_str)
                || item.relic_completion_bonus_record
                    != if *slot == Slot::Relic {
                        self.build.gear.relic_bonus.as_deref().unwrap_or("")
                    } else {
                        ""
                    }
            {
                return Err(format!(
                    "owned item {} does not match canonical gear at {}",
                    item.instance_id,
                    slot.name()
                ));
            }
        }
        Ok(())
    }

    /// Return the exact per-slot seed projection consumed by the existing
    /// imported-roll evaluator.  The canonical build's explicit seeds remain
    /// the fallback when no physical row is attached for a slot.
    pub fn roll_seeds(&self) -> BTreeMap<String, SlotRollSeeds> {
        let mut rolls = self.build.rolls.clone();
        for (slot, item) in &self.owned_items {
            rolls.insert(
                slot.name().to_string(),
                SlotRollSeeds {
                    item_seed: item.item_seed,
                    component_seed: item.component_seed,
                    augment_seed: item.augment_seed,
                    seed_rerolls: item.seed_rerolls,
                    affix_rerolls: item.affix_rerolls,
                },
            );
        }
        rolls
    }

    /// Stable, exact candidate identity for cache/archive layers.  This is
    /// intentionally separate from the structural `Build` hash: source,
    /// layers, and seeds can differ while the canonical build is equal.
    pub fn provenance_identity(&self) -> String {
        serde_json::to_string(&self.provenance()).expect("candidate provenance is serializable")
    }

    pub fn provenance(&self) -> CandidateProvenance {
        CandidateProvenance {
            source_fingerprints: self.source_fingerprints.clone(),
            owned_items: self
                .owned_items
                .iter()
                .map(|(slot, item)| (slot.name().to_string(), item.clone()))
                .collect(),
        }
    }

    /// Stable non-cryptographic key for in-process candidate maps.  The
    /// source fingerprint itself remains available for persisted provenance.
    pub fn provenance_hash(&self) -> u64 {
        self.provenance_identity()
            .bytes()
            .fold(0xcbf29ce484222325u64, |hash, byte| {
                hash.wrapping_mul(0x100000001b3) ^ u64::from(byte)
            })
    }

    pub fn is_owned(&self) -> bool {
        !self.owned_items.is_empty()
    }

    /// Compare the candidate's source identity with the source currently
    /// loaded by a caller.  Search/session boundaries should call this before
    /// evaluating a persisted candidate so stale inventory is rejected.
    pub fn validate_source_fingerprints(
        &self,
        expected: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        for (name, fingerprint) in &self.source_fingerprints {
            if expected.get(name) != Some(fingerprint) {
                return Err(format!(
                    "candidate source fingerprint {name:?} does not match loaded source"
                ));
            }
        }
        Ok(())
    }

    /// Carry a mutation forward while dropping physical provenance for every
    /// gear slot whose represented layer changed. Non-gear mutations retain
    /// all selected physical rows.
    pub fn with_mutated_build(&self, build: Build) -> Result<Self, String> {
        let mut candidate = self.clone();
        for slot in crate::items::SLOTS {
            let physical_gear_changed = self.build.gear.items.get(slot)
                != build.gear.items.get(slot)
                || self.build.gear.prefix.get(slot) != build.gear.prefix.get(slot)
                || self.build.gear.suffix.get(slot) != build.gear.suffix.get(slot)
                || self.build.gear.ascended.get(slot) != build.gear.ascended.get(slot)
                || self.build.gear.component.get(slot) != build.gear.component.get(slot)
                || self.build.gear.augment.get(slot) != build.gear.augment.get(slot)
                || (self.build.gear.relic_bonus != build.gear.relic_bonus && *slot == Slot::Relic);
            let roll_changed = self.owned_items.contains_key(slot)
                && self.build.rolls.get(slot.name()) != build.rolls.get(slot.name());
            if physical_gear_changed || roll_changed {
                candidate.owned_items.remove(slot);
            }
        }
        candidate.build = build;
        for slot in crate::items::SLOTS {
            let physical_gear_changed = self.build.gear.items.get(slot)
                != candidate.build.gear.items.get(slot)
                || self.build.gear.prefix.get(slot) != candidate.build.gear.prefix.get(slot)
                || self.build.gear.suffix.get(slot) != candidate.build.gear.suffix.get(slot)
                || self.build.gear.ascended.get(slot) != candidate.build.gear.ascended.get(slot)
                || self.build.gear.component.get(slot) != candidate.build.gear.component.get(slot)
                || self.build.gear.augment.get(slot) != candidate.build.gear.augment.get(slot)
                || (self.build.gear.relic_bonus != candidate.build.gear.relic_bonus
                    && *slot == Slot::Relic);
            if physical_gear_changed {
                candidate
                    .build
                    .rolls
                    .retain(|name, _| !slot.name().eq_ignore_ascii_case(name));
            }
        }
        candidate.validate()?;
        Ok(candidate)
    }

    /// Attach a replacement physical row to one slot after a gear mutation.
    pub fn with_owned_item(
        &self,
        slot: Slot,
        item: crate::inventory::OwnedItemInstance,
    ) -> Result<Self, String> {
        let mut candidate = self.clone();
        candidate.owned_items.insert(slot, item);
        candidate.validate()?;
        Ok(candidate)
    }
}

/// Reconstruct the exact in-game stat values of every seeded slot: the
/// seed engine replays the slot's item seed over its base/prefix/suffix
/// records, returning the merged per-field values keyed by vocab index.
/// Slots whose records the engine cannot model are refused with an error
/// (never silently replaced by nominal values).
pub fn imported_slot_rolls(
    items: &crate::items::ItemDb,
    vocab: &crate::vocab::StatVocab,
    build: &Build,
) -> Result<HashMap<Slot, HashMap<u16, f32>>, Vec<(Slot, String)>> {
    let mut out = HashMap::new();
    let mut problems: Vec<(Slot, String)> = Vec::new();
    for slot in crate::items::SLOTS {
        let seeds = match build
            .rolls
            .iter()
            .find(|(name, _)| slot.name().eq_ignore_ascii_case(name))
        {
            Some((_, s)) => *s,
            None => continue,
        };
        let Some(item) = build
            .gear
            .items
            .get(slot)
            .and_then(|p| find_item(&items.items, p))
        else {
            continue;
        };
        let prefix = build
            .gear
            .prefix
            .get(slot)
            .and_then(|p| find_item(&items.prefixes, p));
        let suffix = build
            .gear
            .suffix
            .get(slot)
            .and_then(|p| find_item(&items.suffixes, p));
        let base = record_inputs(item, vocab, true);
        let prefix = prefix.map(|p| record_inputs(p, vocab, false));
        let suffix = suffix.map(|s| record_inputs(s, vocab, false));
        match crate::rollengine::roll_item(
            &base,
            seeds.item_seed,
            prefix.as_deref(),
            suffix.as_deref(),
        ) {
            Ok(values) => {
                let mut by_idx: HashMap<u16, f32> = HashMap::new();
                for (stat, value) in values {
                    if let Some(idx) = vocab.get(&stat) {
                        by_idx.insert(idx, value as f32);
                    }
                }
                out.insert(*slot, by_idx);
            }
            Err(crate::rollengine::Unmodeled(fields)) => {
                problems.push((*slot, format!("fields {} not modeled", fields.join(", "))));
            }
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// Resolve a record path in one of the item database pools (exact path or
/// path-suffix match, mirroring the CLI's path resolution).
fn find_item<'a>(db: &'a [crate::items::Item], path: &'a str) -> Option<&'a crate::items::Item> {
    db.iter().find(|i| {
        i.path == path
            || match i.path.strip_suffix(".dbr") {
                // `/{path}.dbr` suffix match without formatting a needle per
                // record: the scan runs per equipped slot on every candidate
                // evaluation.
                Some(head) => {
                    head.len() > path.len()
                        && head.ends_with(path)
                        && head.as_bytes()[head.len() - path.len() - 1] == b'/'
                }
                None => false,
            }
    })
}

/// The seed engine's input list for one item record: every numeric
/// stat plus the game's stream markers (`Class` on base records,
/// `lootRandomizerJitter` on affix records).
fn record_inputs<'a>(
    record: &'a crate::items::Item,
    vocab: &'a crate::vocab::StatVocab,
    is_base: bool,
) -> Vec<crate::rollengine::InputStat<'a>> {
    let mut stats: Vec<crate::rollengine::InputStat> = record
        .stats
        .iter()
        .map(|&(idx, v)| crate::rollengine::InputStat {
            stat: vocab.name(idx),
            text: "",
            value: f64::from(v),
        })
        .collect();
    if is_base {
        stats.push(crate::rollengine::InputStat {
            stat: "Class",
            text: record.type_name.as_str(),
            value: 0.0,
        });
    } else {
        stats.push(crate::rollengine::InputStat {
            stat: "lootRandomizerJitter",
            text: "",
            value: f64::from(record.jitter),
        });
    }
    stats
}

#[cfg(test)]
mod candidate_tests {
    use super::*;
    use crate::inventory::{InventorySource, OwnedItemInstance};

    fn owned(base: &str, seed: u32) -> OwnedItemInstance {
        let source = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: i64::from(seed),
        };
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base.into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed: seed,
            component_seed: seed + 1,
            augment_seed: seed + 2,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
            is_hardcore: None,
            mod_name: None,
        }
    }

    #[test]
    fn candidate_preserves_owned_rolls_and_exact_identity() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        let row = owned("head", 41);
        let mut rows = BTreeMap::new();
        rows.insert(Slot::Head, row.clone());
        let candidate = CandidateBuild::from_owned(
            build,
            rows,
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        assert!(candidate.is_owned());
        assert_eq!(candidate.roll_seeds()["Head"].item_seed, 41);
        assert!(
            candidate
                .validate_source_fingerprints(&BTreeMap::from([(
                    String::from("gdia"),
                    String::from("db"),
                )]))
                .is_ok()
        );
        assert!(
            candidate
                .validate_source_fingerprints(&BTreeMap::from([(
                    String::from("gdia"),
                    String::from("stale"),
                )]))
                .is_err()
        );
        let first = candidate.provenance_identity();
        let restored: CandidateProvenance =
            serde_json::from_str(&first).expect("provenance round trip");
        assert_eq!(restored, candidate.provenance());

        let mut changed = row;
        changed.item_seed = 42;
        let mut rows = BTreeMap::new();
        rows.insert(Slot::Head, changed);
        let changed = CandidateBuild::from_owned(
            candidate.build.clone(),
            rows,
            candidate.source_fingerprints.clone(),
        )
        .unwrap();
        assert_ne!(first, changed.provenance_identity());
        assert_ne!(candidate.provenance_hash(), changed.provenance_hash());

        let mut duplicate_row = owned("head", 43);
        duplicate_row.item_seed = 41;
        let duplicate = CandidateBuild::from_owned(
            candidate.build.clone(),
            BTreeMap::from([(Slot::Head, duplicate_row)]),
            candidate.source_fingerprints.clone(),
        )
        .unwrap();
        assert_ne!(first, duplicate.provenance_identity());
    }

    #[test]
    fn candidate_rejects_missing_fingerprint_and_layer_mismatch() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        let mut legacy = owned("head", 1);
        legacy.source = InventorySource::LegacyPool {
            pool_id: "pool".into(),
            index: 0,
        };
        legacy.instance_id = legacy.source.instance_id();
        assert!(
            CandidateBuild::from_owned(
                build.clone(),
                BTreeMap::from([(Slot::Head, legacy)]),
                BTreeMap::from([(String::from("legacy"), String::from("pool"))]),
            )
            .unwrap_err()
            .contains("not an exact physical")
        );
        let mut rows = BTreeMap::new();
        rows.insert(Slot::Head, owned("other", 1));
        assert!(CandidateBuild::from_owned(build.clone(), rows.clone(), BTreeMap::new()).is_err());
        assert!(
            CandidateBuild::from_owned(
                build,
                rows,
                BTreeMap::from([(String::from("gdia"), String::from("db"))]),
            )
            .unwrap_err()
            .contains("does not match canonical gear")
        );
    }

    #[test]
    fn candidate_rejects_reusing_one_physical_copy_in_two_slots() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        build.gear.items.insert(Slot::Shoulders, "head".into());
        let row = owned("head", 1);
        let error = CandidateBuild::from_owned(
            build,
            BTreeMap::from([(Slot::Head, row.clone()), (Slot::Shoulders, row)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap_err();
        assert!(error.contains("reuses physical instance"));
    }

    #[test]
    fn complete_owned_candidate_allocates_identical_rows_to_distinct_slots() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        build.gear.items.insert(Slot::Shoulders, "head".into());
        let first = owned("head", 1);
        let second = owned("head", 2);
        let candidate = CandidateBuild::from_owned_complete(
            build,
            BTreeMap::from([
                (Slot::Head, first.clone()),
                (Slot::Shoulders, second.clone()),
            ]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();
        assert_ne!(
            candidate.owned_items[&Slot::Head].instance_id,
            candidate.owned_items[&Slot::Shoulders].instance_id
        );
    }

    #[test]
    fn complete_owned_candidate_rejects_missing_equipped_row() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        build.gear.items.insert(Slot::Shoulders, "shoulders".into());
        let error = CandidateBuild::from_owned_complete(
            build,
            BTreeMap::from([(Slot::Head, owned("head", 1))]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap_err();
        assert!(error.contains("Shoulders"));
    }

    #[test]
    fn candidate_rejects_unrepresented_physical_layers() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        let mut row = owned("head", 1);
        row.ascended_affix_2h_record = "second-2h".into();
        let error = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Head, row)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap_err();
        assert!(error.contains("second two-handed"));

        let mut row = owned("head", 1);
        row.modifier_record = "modifier".into();
        let error = CandidateBuild::from_owned(
            build,
            BTreeMap::from([(Slot::Head, row)]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap_err();
        assert!(error.contains("modifier/transmute"));
    }

    #[test]
    fn candidate_mutation_retains_non_gear_rows_and_clears_changed_gear() {
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".into());
        build.rolls.insert(
            "Head".into(),
            SlotRollSeeds {
                item_seed: 77,
                ..Default::default()
            },
        );
        let candidate = CandidateBuild::from_owned(
            build.clone(),
            BTreeMap::from([(Slot::Head, owned("head", 1))]),
            BTreeMap::from([(String::from("gdia"), String::from("db"))]),
        )
        .unwrap();

        let mut non_gear = build.clone();
        non_gear.attributes[0] = 1;
        let retained = candidate.with_mutated_build(non_gear).unwrap();
        assert!(retained.owned_items.contains_key(&Slot::Head));

        let mut rerolled = build.clone();
        rerolled.rolls.insert(
            "Head".into(),
            SlotRollSeeds {
                item_seed: 78,
                ..Default::default()
            },
        );
        let rerolled = candidate.with_mutated_build(rerolled).unwrap();
        assert!(rerolled.owned_items.is_empty());
        assert_eq!(rerolled.build.rolls["Head"].item_seed, 78);

        let mut gear = build;
        gear.gear.items.insert(Slot::Head, "other".into());
        let cleared = candidate.with_mutated_build(gear).unwrap();
        assert!(cleared.owned_items.is_empty());
        assert!(cleared.build.rolls.is_empty());
    }
}
