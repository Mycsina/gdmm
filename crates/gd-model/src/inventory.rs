//! Physical inventory identity, kept as a sidecar to the structural build.
//!
//! A structural build deliberately identifies gear by its equipped records.
//! This module carries the source and exact state of each owned physical copy
//! for ownership-aware search and reporting.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::save::{SaveCharacter, SaveItem};

/// Stable serialized envelope for a complete inventory union.
pub const INVENTORY_SCHEMA: &str = "gdmm-inventory-v1";

/// Where one physical item came from. Transfer variants are the boundary for
/// the separate transfer-file parser; this module does not parse those files.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InventorySource {
    Equipped {
        save_sha256: String,
        slot: String,
    },
    SaveStash {
        save_sha256: String,
        tab: usize,
        index: usize,
    },
    SaveInventory {
        save_sha256: String,
        bag: usize,
        index: usize,
    },
    SharedTransfer {
        transfer_sha256: String,
        file_kind: String,
        tab: usize,
        index: usize,
    },
    Gdia {
        db_sha256: String,
        gdia_id: i64,
    },
    /// Native gd-stash SQLite vault item with a stable physical UUID.
    Vault {
        vault_id: String,
        item_id: String,
    },
    /// A legacy path-only pool entry, not an exact physical owned copy.
    LegacyPool {
        pool_id: String,
        index: usize,
    },
}

/// Grid position within a bag or stash tab. Equipped items have no position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InventoryPosition {
    pub x: f32,
    pub y: f32,
}

impl InventorySource {
    /// Stable, human-readable identity for reports and persistence.
    pub fn instance_id(&self) -> String {
        match self {
            Self::Equipped { save_sha256, slot } => format!("save:{save_sha256}:equipped:{slot}"),
            Self::SaveStash {
                save_sha256,
                tab,
                index,
            } => {
                format!("save:{save_sha256}:stash:{tab}:{index}")
            }
            Self::SaveInventory {
                save_sha256,
                bag,
                index,
            } => {
                format!("save:{save_sha256}:inventory:{bag}:{index}")
            }
            Self::SharedTransfer {
                transfer_sha256,
                file_kind,
                tab,
                index,
            } => {
                format!("transfer:{transfer_sha256}:{file_kind}:{tab}:{index}")
            }
            Self::Gdia { db_sha256, gdia_id } => format!("gdia:{db_sha256}:{gdia_id}"),
            Self::Vault { vault_id, item_id } => format!("vault:{vault_id}:{item_id}"),
            Self::LegacyPool { pool_id, index } => format!("legacy:{pool_id}:{index}"),
        }
    }

    /// Source-fingerprint key used by inventory envelopes and candidate
    /// validation. The key names match the producers in this module and the
    /// transfer/GDIA importers.
    pub fn fingerprint_key(&self) -> &str {
        match self {
            Self::Equipped { .. } | Self::SaveStash { .. } | Self::SaveInventory { .. } => {
                "player.gdc"
            }
            Self::SharedTransfer { file_kind, .. } => file_kind,
            Self::Gdia { .. } => "gdia",
            Self::Vault { .. } => "vault",
            Self::LegacyPool { .. } => "legacy",
        }
    }

    /// The source hash embedded in this typed physical identity.
    pub fn fingerprint(&self) -> &str {
        match self {
            Self::Equipped { save_sha256, .. }
            | Self::SaveStash { save_sha256, .. }
            | Self::SaveInventory { save_sha256, .. } => save_sha256,
            Self::SharedTransfer {
                transfer_sha256, ..
            } => transfer_sha256,
            Self::Gdia { db_sha256, .. } => db_sha256,
            Self::Vault { vault_id, .. } => vault_id,
            Self::LegacyPool { pool_id, .. } => pool_id,
        }
    }
}

/// One exact physical copy, including the roll inputs stored by Grim Dawn or
/// GDIA. Empty records mean that the corresponding addon is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnedItemInstance {
    pub instance_id: String,
    pub source: InventorySource,
    pub position: Option<InventoryPosition>,
    pub base_record: String,
    pub prefix_record: String,
    pub suffix_record: String,
    pub modifier_record: String,
    pub transmute_record: String,
    pub component_record: String,
    pub relic_completion_bonus_record: String,
    pub augment_record: String,
    pub ascended_affix_record: String,
    pub ascended_affix_2h_record: String,
    pub item_seed: u32,
    pub component_seed: u32,
    pub augment_seed: u32,
    pub seed_rerolls: u32,
    pub affix_rerolls: u32,
    pub stack_count: u32,
    #[serde(default)]
    pub is_hardcore: Option<bool>,
    #[serde(default)]
    pub mod_name: Option<String>,
}

/// Normalize a Grim Dawn mod label for scope matching: `None`, empty, and
/// whitespace-only labels all represent the base/vanilla game.
pub fn normalize_mod_label(label: Option<&str>) -> &str {
    label.map(str::trim).unwrap_or("")
}

impl OwnedItemInstance {
    /// Attach character-mode and mod compatibility metadata to this copy.
    pub fn with_scope(mut self, is_hardcore: Option<bool>, mod_name: Option<String>) -> Self {
        self.is_hardcore = is_hardcore;
        self.mod_name = mod_name;
        self
    }

    /// Whether this physical copy is accessible to a character in the given
    /// hardcore mode and mod namespace. Unknown item metadata stays compatible
    /// only when the caller does not require an incompatible scope; known
    /// mismatches are always rejected.
    pub fn is_compatible_with_scope(
        &self,
        character_hardcore: Option<bool>,
        character_mod: Option<&str>,
    ) -> bool {
        if let (Some(char_hc), Some(item_hc)) = (character_hardcore, self.is_hardcore)
            && char_hc != item_hc
        {
            return false;
        }
        if let Some(char_mod) = character_mod
            && let Some(item_mod) = self.mod_name.as_deref()
            && !normalize_mod_label(Some(char_mod))
                .eq_ignore_ascii_case(normalize_mod_label(Some(item_mod)))
        {
            return false;
        }
        true
    }

    /// Whether this source identifies a concrete owned copy rather than a
    /// legacy base-path-only candidate.
    pub fn is_exact_physical(&self) -> bool {
        !matches!(self.source, InventorySource::LegacyPool { .. })
    }

    /// Reject a serialized row whose explicit ID does not match its typed
    /// source identity.
    pub fn validate_identity(&self) -> Result<(), String> {
        let source_instance_id = self.source.instance_id();
        if self.instance_id != source_instance_id {
            return Err(format!(
                "instance ID {:?} does not match typed source ID {:?}",
                self.instance_id, source_instance_id
            ));
        }
        Ok(())
    }

    pub fn from_save(item: &SaveItem, source: InventorySource) -> Self {
        Self::from_save_at(item, source, None)
    }

    pub fn from_save_at(
        item: &SaveItem,
        source: InventorySource,
        position: Option<InventoryPosition>,
    ) -> Self {
        let instance_id = source.instance_id();
        Self {
            instance_id,
            source,
            position,
            base_record: item.base_name.clone(),
            prefix_record: item.prefix_name.clone(),
            suffix_record: item.suffix_name.clone(),
            modifier_record: item.modifier_name.clone(),
            transmute_record: item.transmute_name.clone(),
            component_record: item.component_name.clone(),
            relic_completion_bonus_record: item.relic_bonus.clone(),
            augment_record: item.augment_name.clone(),
            ascended_affix_record: item.ascended_name.clone(),
            ascended_affix_2h_record: item.ascended_2h_name.clone(),
            item_seed: item.seed,
            component_seed: item.component_seed,
            augment_seed: item.augment_seed,
            seed_rerolls: item.seed_rerolls,
            affix_rerolls: item.affix_rerolls,
            stack_count: item.stack_size,
            is_hardcore: None,
            mod_name: None,
        }
    }
}

/// A row that could not be resolved to a usable base record. It remains in
/// the snapshot so callers can report data loss instead of treating it as an
/// empty pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedItem {
    pub source: Option<InventorySource>,
    pub base_record: String,
    pub reason: String,
}

/// The ownership sidecar for a build. Structural build hashes do not include
/// this value; changing inventory must not invalidate a structural build.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InventorySnapshot {
    pub source_fingerprints: BTreeMap<String, String>,
    pub items: Vec<OwnedItemInstance>,
    pub unresolved: Vec<UnresolvedItem>,
}

/// A versioned, self-describing serialization of an [`InventorySnapshot`].
/// The `items` array contains exact physical rows, while `unresolved` retains
/// rows that could not be mapped to a game record. A legacy path-only row is
/// represented by an item whose source is [`InventorySource::LegacyPool`]; it
/// does not acquire ownership semantics by being placed in this envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InventoryEnvelope {
    pub schema: String,
    pub source_fingerprints: BTreeMap<String, String>,
    pub items: Vec<OwnedItemInstance>,
    pub unresolved: Vec<UnresolvedItem>,
}

impl InventoryEnvelope {
    /// Construct the stable envelope for a snapshot.
    pub fn from_snapshot(snapshot: &InventorySnapshot) -> Self {
        snapshot.to_envelope()
    }

    /// Consume the envelope after checking its schema identifier.
    pub fn into_snapshot(self) -> Result<InventorySnapshot, String> {
        InventorySnapshot::from_envelope(self)
    }
}

/// Information about identical physical rows removed by a checked merge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InventoryMergeReport {
    /// Instance IDs that appeared more than once and were retained once.
    pub deduplicated_instance_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryMergeError {
    /// The same fingerprint name referred to different source bytes.
    ConflictingSourceFingerprint {
        source_name: String,
        existing: String,
        incoming: String,
    },
    /// The same instance ID carried different physical item data.
    ConflictingInstance { instance_id: String },
    /// An item's serialized identity did not agree with its typed source.
    InvalidInstanceIdentity {
        instance_id: String,
        source_instance_id: String,
    },
}

impl std::fmt::Display for InventoryMergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConflictingSourceFingerprint {
                source_name,
                existing,
                incoming,
            } => write!(
                f,
                "source fingerprint {source_name:?} conflicts ({existing:?} vs {incoming:?})"
            ),
            Self::ConflictingInstance { instance_id } => {
                write!(f, "physical instance {instance_id:?} has conflicting data")
            }
            Self::InvalidInstanceIdentity {
                instance_id,
                source_instance_id,
            } => write!(
                f,
                "instance ID {instance_id:?} does not match typed source ID {source_instance_id:?}"
            ),
        }
    }
}

impl std::error::Error for InventoryMergeError {}

impl InventorySnapshot {
    /// Add a source fingerprint and preserve every physical instance. The
    /// caller is responsible for resolving the source format before adding it.
    pub fn add_source(&mut self, source_name: impl Into<String>, sha256: impl Into<String>) {
        self.source_fingerprints
            .insert(source_name.into(), sha256.into());
    }

    pub fn add_item(&mut self, item: OwnedItemInstance) {
        self.items.push(item);
    }

    pub fn add_unresolved(&mut self, item: UnresolvedItem) {
        self.unresolved.push(item);
    }

    /// Return this snapshot in the stable `gdmm-inventory-v1` envelope.
    pub fn to_envelope(&self) -> InventoryEnvelope {
        InventoryEnvelope {
            schema: INVENTORY_SCHEMA.to_string(),
            source_fingerprints: self.source_fingerprints.clone(),
            items: self.items.clone(),
            unresolved: self.unresolved.clone(),
        }
    }

    /// Decode a versioned envelope and reject unknown schema versions.
    pub fn from_envelope(envelope: InventoryEnvelope) -> Result<Self, String> {
        if envelope.schema != INVENTORY_SCHEMA {
            return Err(format!(
                "unknown inventory schema {:?} (expected {:?})",
                envelope.schema, INVENTORY_SCHEMA
            ));
        }
        let snapshot = Self {
            source_fingerprints: envelope.source_fingerprints,
            items: envelope.items,
            unresolved: envelope.unresolved,
        };
        snapshot
            .normalized()
            .map_err(|error| format!("invalid inventory envelope: {error}"))
    }

    /// Serialize this snapshot as the stable inventory envelope.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.to_envelope())
    }

    /// Deserialize the stable inventory envelope.
    pub fn from_json(raw: &str) -> Result<Self, String> {
        let envelope: InventoryEnvelope =
            serde_json::from_str(raw).map_err(|e| format!("invalid inventory envelope: {e}"))?;
        Self::from_envelope(envelope)
    }

    /// Merge two snapshots without mutating either input. Equal duplicate
    /// rows are retained once; conflicting instance IDs fail closed.
    pub fn try_merge(
        &self,
        other: &InventorySnapshot,
    ) -> Result<(Self, InventoryMergeReport), InventoryMergeError> {
        let mut merged = self.clone();
        let report = merged.try_extend(other)?;
        Ok((merged, report))
    }

    /// Checked, transactional extension of this snapshot. The receiver is
    /// unchanged when a fingerprint or physical identity conflict occurs.
    pub fn try_extend(
        &mut self,
        other: &InventorySnapshot,
    ) -> Result<InventoryMergeReport, InventoryMergeError> {
        let mut candidate = self.clone();
        let mut duplicate_ids = std::collections::BTreeSet::new();

        for (name, fingerprint) in &other.source_fingerprints {
            if let Some(existing) = candidate.source_fingerprints.get(name) {
                if existing != fingerprint {
                    return Err(InventoryMergeError::ConflictingSourceFingerprint {
                        source_name: name.clone(),
                        existing: existing.clone(),
                        incoming: fingerprint.clone(),
                    });
                }
            } else {
                candidate
                    .source_fingerprints
                    .insert(name.clone(), fingerprint.clone());
            }
        }

        let existing_items = std::mem::take(&mut candidate.items);
        let mut positions = std::collections::HashMap::new();
        for item in existing_items {
            validate_instance_identity(&item)?;
            if let Some(&previous) = positions.get(&item.instance_id) {
                if candidate.items[previous] == item {
                    duplicate_ids.insert(item.instance_id.clone());
                } else {
                    return Err(InventoryMergeError::ConflictingInstance {
                        instance_id: item.instance_id.clone(),
                    });
                }
            } else {
                positions.insert(item.instance_id.clone(), candidate.items.len());
                candidate.items.push(item);
            }
        }
        for item in &other.items {
            validate_instance_identity(item)?;
            if let Some(&previous) = positions.get(&item.instance_id) {
                if candidate.items[previous] == *item {
                    duplicate_ids.insert(item.instance_id.clone());
                    continue;
                }
                return Err(InventoryMergeError::ConflictingInstance {
                    instance_id: item.instance_id.clone(),
                });
            }
            positions.insert(item.instance_id.clone(), candidate.items.len());
            candidate.items.push(item.clone());
        }
        candidate
            .unresolved
            .extend(other.unresolved.iter().cloned());
        *self = candidate;
        Ok(InventoryMergeReport {
            deduplicated_instance_ids: duplicate_ids.into_iter().collect(),
        })
    }

    fn normalized(&self) -> Result<Self, InventoryMergeError> {
        let mut normalized = Self {
            source_fingerprints: self.source_fingerprints.clone(),
            ..Default::default()
        };
        normalized.try_extend(self)?;
        Ok(normalized)
    }

    /// Return a filtered snapshot containing only physical copies compatible
    /// with the character's hardcore mode and mod namespace, plus the count of
    /// excluded scope-mismatched rows.
    pub fn filter_compatible_scope(
        &self,
        character_hardcore: Option<bool>,
        character_mod: Option<&str>,
    ) -> (Self, usize) {
        let mut compatible = Vec::with_capacity(self.items.len());
        let mut excluded = 0usize;
        for item in &self.items {
            if item.is_compatible_with_scope(character_hardcore, character_mod) {
                compatible.push(item.clone());
            } else {
                excluded += 1;
            }
        }
        (
            Self {
                source_fingerprints: self.source_fingerprints.clone(),
                items: compatible,
                unresolved: self.unresolved.clone(),
            },
            excluded,
        )
    }

    pub fn from_save(save: &SaveCharacter, save_sha256: impl Into<String>) -> Self {
        let save_sha256 = save_sha256.into();
        let mut snapshot = Self::default();
        snapshot
            .source_fingerprints
            .insert("player.gdc".into(), save_sha256.clone());
        let hc = Some(save.hardcore);
        for (slot, entry) in crate::save::SAVE_SLOT_ORDER.iter().zip(&save.equipment) {
            if entry.used && !entry.item.base_name.is_empty() {
                snapshot.items.push(
                    OwnedItemInstance::from_save(
                        &entry.item,
                        InventorySource::Equipped {
                            save_sha256: save_sha256.clone(),
                            slot: (*slot).into(),
                        },
                    )
                    .with_scope(hc, None),
                );
            }
        }
        for (set_name, entries) in [("primary", &save.weapons1), ("alternate", &save.weapons2)] {
            for (index, entry) in entries.iter().enumerate() {
                if entry.used && !entry.item.base_name.is_empty() {
                    snapshot.items.push(
                        OwnedItemInstance::from_save(
                            &entry.item,
                            InventorySource::Equipped {
                                save_sha256: save_sha256.clone(),
                                slot: format!("{set_name} weapon {index}"),
                            },
                        )
                        .with_scope(hc, None),
                    );
                }
            }
        }
        for bag in &save.inventory_bags {
            for entry in &bag.items {
                if !entry.item.base_name.is_empty() {
                    snapshot.items.push(
                        OwnedItemInstance::from_save_at(
                            &entry.item,
                            InventorySource::SaveInventory {
                                save_sha256: save_sha256.clone(),
                                bag: bag.bag,
                                index: entry.index,
                            },
                            Some(InventoryPosition {
                                x: entry.x as f32,
                                y: entry.y as f32,
                            }),
                        )
                        .with_scope(hc, None),
                    );
                }
            }
        }
        for tab in &save.stash_tabs {
            for entry in &tab.items {
                if !entry.item.base_name.is_empty() {
                    snapshot.items.push(
                        OwnedItemInstance::from_save_at(
                            &entry.item,
                            InventorySource::SaveStash {
                                save_sha256: save_sha256.clone(),
                                tab: tab.tab,
                                index: entry.index,
                            },
                            Some(InventoryPosition {
                                x: entry.x,
                                y: entry.y,
                            }),
                        )
                        .with_scope(hc, None),
                    );
                }
            }
        }
        snapshot
    }
}

fn validate_instance_identity(item: &OwnedItemInstance) -> Result<(), InventoryMergeError> {
    let source_instance_id = item.source.instance_id();
    if item.instance_id != source_instance_id {
        return Err(InventoryMergeError::InvalidInstanceIdentity {
            instance_id: item.instance_id.clone(),
            source_instance_id,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(source: InventorySource, base_record: &str, item_seed: u32) -> OwnedItemInstance {
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: base_record.into(),
            prefix_record: String::new(),
            suffix_record: String::new(),
            modifier_record: String::new(),
            transmute_record: String::new(),
            component_record: String::new(),
            relic_completion_bonus_record: String::new(),
            augment_record: String::new(),
            ascended_affix_record: String::new(),
            ascended_affix_2h_record: String::new(),
            item_seed,
            component_seed: 0,
            augment_seed: 0,
            seed_rerolls: 0,
            affix_rerolls: 0,
            stack_count: 1,
            is_hardcore: None,
            mod_name: None,
        }
    }

    #[test]
    fn scope_filter_separates_hardcore_and_mod_items() {
        let mut snap = InventorySnapshot::default();
        snap.add_item(
            instance(
                InventorySource::Gdia {
                    db_sha256: "db".into(),
                    gdia_id: 1,
                },
                "sc-vanilla",
                1,
            )
            .with_scope(Some(false), Some(String::new())),
        );
        snap.add_item(
            instance(
                InventorySource::Gdia {
                    db_sha256: "db".into(),
                    gdia_id: 2,
                },
                "hc-vanilla",
                2,
            )
            .with_scope(Some(true), Some(String::new())),
        );
        snap.add_item(
            instance(
                InventorySource::Gdia {
                    db_sha256: "db".into(),
                    gdia_id: 3,
                },
                "sc-modded",
                3,
            )
            .with_scope(Some(false), Some("Grimarillion".into())),
        );
        let (sc_vanilla, excluded) = snap.filter_compatible_scope(Some(false), Some(""));
        assert_eq!(excluded, 2);
        assert_eq!(sc_vanilla.items.len(), 1);
        assert_eq!(sc_vanilla.items[0].base_record, "sc-vanilla");

        let (hc_vanilla, excluded_hc) = snap.filter_compatible_scope(Some(true), Some(""));
        assert_eq!(excluded_hc, 2);
        assert_eq!(hc_vanilla.items.len(), 1);
        assert_eq!(hc_vanilla.items[0].base_record, "hc-vanilla");
    }

    #[test]
    fn fixed_owner_fixture_keeps_all_character_items() {
        let bytes = include_bytes!("../../../fixtures/import/owner_60420b38.gdc");
        let save = crate::save::parse_save(bytes).expect("fixed owner save parses");
        assert_eq!(save.inventory_bags.len(), 6);
        assert_eq!(
            save.inventory_bags
                .iter()
                .map(|b| b.items.len())
                .sum::<usize>(),
            67
        );
        assert_eq!(save.stash_tabs.len(), 2);
        assert_eq!(
            save.stash_tabs.iter().map(|t| t.items.len()).sum::<usize>(),
            9
        );
        let snapshot = InventorySnapshot::from_save(&save, "60420b38");
        assert_eq!(snapshot.items.len(), 14 + 67 + 9);
        assert!(snapshot.items.iter().any(|i| matches!(
            i.source,
            InventorySource::SaveInventory {
                bag: 0,
                index: 0,
                ..
            }
        )));
        assert!(
            snapshot
                .items
                .iter()
                .any(|i| matches!(i.position, Some(InventoryPosition { .. })))
        );
        assert!(snapshot.items.iter().any(|i| matches!(
            i.source,
            InventorySource::SaveStash {
                tab: 1,
                index: 0,
                ..
            }
        )));
    }

    #[test]
    fn equipped_weapon_sets_have_non_colliding_source_coordinates() {
        let item = SaveItem {
            base_name: "records/items/same.dbr".into(),
            ..Default::default()
        };
        let equipped = crate::save::SaveEquipmentSlot {
            item: item.clone(),
            used: true,
        };
        let save = SaveCharacter {
            equipment: vec![equipped.clone()],
            weapons1: vec![equipped.clone()],
            weapons2: vec![equipped],
            ..Default::default()
        };
        let snapshot = InventorySnapshot::from_save(&save, "save");
        let ids: std::collections::HashSet<_> =
            snapshot.items.iter().map(|i| &i.instance_id).collect();
        assert_eq!(snapshot.items.len(), 3);
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn checked_merge_keeps_same_base_from_different_sources() {
        let mut save = InventorySnapshot::default();
        save.add_item(instance(
            InventorySource::SaveInventory {
                save_sha256: "save".into(),
                bag: 0,
                index: 0,
            },
            "records/items/a.dbr",
            1,
        ));
        let mut transfer = InventorySnapshot::default();
        transfer.add_item(instance(
            InventorySource::SharedTransfer {
                transfer_sha256: "transfer".into(),
                file_kind: "transfer.gst".into(),
                tab: 0,
                index: 0,
            },
            "records/items/a.dbr",
            2,
        ));
        let report = save.try_extend(&transfer).unwrap();
        assert!(report.deduplicated_instance_ids.is_empty());
        assert_eq!(save.items.len(), 2);
    }

    #[test]
    fn checked_merge_deduplicates_identical_identity_and_reports_it() {
        let item = instance(
            InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: 42,
            },
            "records/items/a.dbr",
            7,
        );
        let mut left = InventorySnapshot {
            items: vec![item.clone()],
            ..Default::default()
        };
        let right = InventorySnapshot {
            items: vec![item],
            ..Default::default()
        };
        let report = left.try_extend(&right).unwrap();
        assert_eq!(left.items.len(), 1);
        assert_eq!(report.deduplicated_instance_ids, vec!["gdia:db:42"]);
    }

    #[test]
    fn checked_merge_normalizes_identical_duplicates_already_in_receiver() {
        let item = instance(
            InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: 42,
            },
            "records/items/a.dbr",
            7,
        );
        let mut snapshot = InventorySnapshot {
            items: vec![item.clone(), item],
            ..Default::default()
        };
        let report = snapshot.try_extend(&InventorySnapshot::default()).unwrap();
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(report.deduplicated_instance_ids, vec!["gdia:db:42"]);
    }

    #[test]
    fn checked_merge_rejects_conflicting_identity_without_mutation() {
        let source = InventorySource::Gdia {
            db_sha256: "db".into(),
            gdia_id: 42,
        };
        let mut left = InventorySnapshot {
            items: vec![instance(source.clone(), "records/items/a.dbr", 1)],
            ..Default::default()
        };
        let right = InventorySnapshot {
            items: vec![instance(source, "records/items/a.dbr", 2)],
            ..Default::default()
        };
        let before = left.clone();
        assert!(matches!(
            left.try_extend(&right),
            Err(InventoryMergeError::ConflictingInstance { .. })
        ));
        assert_eq!(left, before);
    }
}
