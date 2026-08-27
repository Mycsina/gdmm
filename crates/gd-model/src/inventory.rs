//! Physical inventory identity, kept as a sidecar to the structural build.
//!
//! A structural build deliberately identifies gear by its equipped records.
//! This module carries the source and exact state of each owned physical copy
//! for ownership-aware search and reporting.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::save::{SaveCharacter, SaveItem};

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
            Self::LegacyPool { pool_id, index } => format!("legacy:{pool_id}:{index}"),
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
}

impl OwnedItemInstance {
    /// Whether this source identifies a concrete owned copy rather than a
    /// legacy base-path-only candidate.
    pub fn is_exact_physical(&self) -> bool {
        !matches!(self.source, InventorySource::LegacyPool { .. })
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

    pub fn from_save(save: &SaveCharacter, save_sha256: impl Into<String>) -> Self {
        let save_sha256 = save_sha256.into();
        let mut snapshot = Self::default();
        snapshot
            .source_fingerprints
            .insert("player.gdc".into(), save_sha256.clone());
        for (slot, entry) in crate::save::SAVE_SLOT_ORDER.iter().zip(&save.equipment) {
            if entry.used && !entry.item.base_name.is_empty() {
                snapshot.items.push(OwnedItemInstance::from_save(
                    &entry.item,
                    InventorySource::Equipped {
                        save_sha256: save_sha256.clone(),
                        slot: (*slot).into(),
                    },
                ));
            }
        }
        for (set_name, entries) in [("primary", &save.weapons1), ("alternate", &save.weapons2)] {
            for (index, entry) in entries.iter().enumerate() {
                if entry.used && !entry.item.base_name.is_empty() {
                    snapshot.items.push(OwnedItemInstance::from_save(
                        &entry.item,
                        InventorySource::Equipped {
                            save_sha256: save_sha256.clone(),
                            slot: format!("{set_name} weapon {index}"),
                        },
                    ));
                }
            }
        }
        for bag in &save.inventory_bags {
            for entry in &bag.items {
                if !entry.item.base_name.is_empty() {
                    snapshot.items.push(OwnedItemInstance::from_save_at(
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
                    ));
                }
            }
        }
        for tab in &save.stash_tabs {
            for entry in &tab.items {
                if !entry.item.base_name.is_empty() {
                    snapshot.items.push(OwnedItemInstance::from_save_at(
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
                    ));
                }
            }
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
