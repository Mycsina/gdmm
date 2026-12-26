use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use gd_inventory::sqlite::GdiaRow;
use gd_model::inventory::{InventorySource, OwnedItemInstance, normalize_mod_label};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::identity::hash;
use crate::protocol::canonical_json;

pub(crate) const DESCRIPTOR_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalDescriptor {
    pub base_record: Option<String>,
    pub prefix_record: Option<String>,
    pub suffix_record: Option<String>,
    pub modifier_record: Option<String>,
    pub transmute_record: Option<String>,
    pub component_record: Option<String>,
    pub relic_completion_bonus_record: Option<String>,
    pub augment_record: Option<String>,
    pub ascendant_record: Option<String>,
    pub ascendant_2h_record: Option<String>,
    pub item_seed: Option<u32>,
    pub component_seed: Option<u32>,
    pub augment_seed: Option<u32>,
    pub seed_rerolls: Option<u32>,
    pub affix_rerolls: Option<u32>,
    pub raw_item_seed: Option<i64>,
    pub raw_component_seed: Option<i64>,
    pub raw_augment_seed: Option<i64>,
    pub stack_count: Option<u32>,
    pub materia_combines: Option<i64>,
    pub enchantment_level: Option<i64>,
    pub legacy_unknown: Option<i64>,
    pub hardcore: Option<bool>,
    pub mod_name: Option<String>,
    /// Canonical field names that were represented by the source. A present
    /// field with a null value differs from a field missing from this set.
    pub field_availability: BTreeSet<String>,
}

impl PhysicalDescriptor {
    pub(crate) fn from_gdia(row: &GdiaRow, raw: &Value) -> Self {
        let state = &row.state;
        let field_availability = [
            ("baserecord", "base_record"),
            ("prefixrecord", "prefix_record"),
            ("suffixrecord", "suffix_record"),
            ("modifierrecord", "modifier_record"),
            ("transmuterecord", "transmute_record"),
            ("materiarecord", "component_record"),
            (
                "reliccompletionbonusrecord",
                "relic_completion_bonus_record",
            ),
            ("enchantmentrecord", "augment_record"),
            ("ascendantaffixnamerecord", "ascendant_record"),
            ("ascendantaffix2hnamerecord", "ascendant_2h_record"),
            ("seed", "item_seed"),
            ("relicseed", "component_seed"),
            ("enchantmentseed", "augment_seed"),
            ("rerollsused", "seed_rerolls"),
            ("affixrerollsused", "affix_rerolls"),
            ("stackcount", "stack_count"),
            ("materiacombines", "materia_combines"),
            ("enchantmentlevel", "enchantment_level"),
            ("unknown", "legacy_unknown"),
            ("ishardcore", "hardcore"),
            ("mod", "mod_name"),
        ]
        .into_iter()
        .filter(|(legacy, _)| raw.get(legacy).is_some())
        .map(|(_, field)| field.to_owned())
        .collect();
        Self {
            base_record: state.base.clone(),
            prefix_record: state.prefix.clone(),
            suffix_record: state.suffix.clone(),
            modifier_record: state.modifier.clone(),
            transmute_record: state.transmute.clone(),
            component_record: state.component.clone(),
            relic_completion_bonus_record: state.completion_bonus.clone(),
            augment_record: state.augment.clone(),
            ascendant_record: state.ascendant.clone(),
            ascendant_2h_record: state.ascendant_2h.clone(),
            item_seed: state.item_seed,
            component_seed: state.component_seed,
            augment_seed: state.augment_seed,
            seed_rerolls: state.seed_rerolls,
            affix_rerolls: state.affix_rerolls,
            raw_item_seed: row.raw_seeds.item,
            raw_component_seed: row.raw_seeds.component,
            raw_augment_seed: row.raw_seeds.augment,
            stack_count: state.stack_count,
            materia_combines: state.materia_combines,
            enchantment_level: raw.get("enchantmentlevel").and_then(Value::as_i64),
            legacy_unknown: state.unknown,
            hardcore: state.is_hardcore,
            mod_name: state.mod_label.clone(),
            field_availability,
        }
    }

    pub fn content_hash(&self) -> Result<[u8; 32]> {
        let value = serde_json::json!({"version": DESCRIPTOR_VERSION, "descriptor": self});
        Ok(hash(canonical_json(&value)?))
    }

    pub(crate) fn validate_for_transfer(&self) -> Result<()> {
        ensure!(
            self.stack_count == Some(1),
            "ITEM_UNSUPPORTED: expected one item"
        );
        ensure!(
            self.hardcore.is_some()
                && self
                    .base_record
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                && self.item_seed.is_some(),
            "REPLICA_INCOMPLETE: physical identity or scope is missing"
        );
        ensure!(
            self.missing_roll_fields().is_none(),
            "REPLICA_INCOMPLETE: source omitted physical roll fields"
        );
        for (record, seed) in [
            (&self.component_record, self.component_seed),
            (&self.augment_record, self.augment_seed),
        ] {
            ensure!(
                record.as_deref().is_none_or(str::is_empty) || seed.is_some(),
                "REPLICA_INCOMPLETE: missing addon seed"
            );
        }
        for (raw, normalized) in [
            (self.raw_item_seed, self.item_seed),
            (self.raw_component_seed, self.component_seed),
            (self.raw_augment_seed, self.augment_seed),
        ] {
            ensure!(
                raw.is_none_or(|raw| gd_inventory::fingerprint::normalize_seed(raw)
                    .is_some_and(|seed| Some(seed) == normalized)),
                "REPLICA_INCOMPLETE: a raw seed disagrees with its normalized value"
            );
        }
        Ok(())
    }

    pub(crate) fn missing_roll_fields(&self) -> Option<&'static str> {
        [
            "ascendant_record",
            "ascendant_2h_record",
            "seed_rerolls",
            "affix_rerolls",
        ]
        .into_iter()
        .any(|field| !self.field_availability.contains(field))
        .then_some("source omits physical roll fields")
    }

    pub(crate) fn normalized_mod(&self) -> String {
        normalize_mod_label(self.mod_name.as_deref()).to_ascii_lowercase()
    }

    pub(crate) fn owned(&self, source: InventorySource) -> OwnedItemInstance {
        OwnedItemInstance {
            instance_id: source.instance_id(),
            source,
            position: None,
            base_record: self.base_record.clone().unwrap_or_default(),
            prefix_record: self.prefix_record.clone().unwrap_or_default(),
            suffix_record: self.suffix_record.clone().unwrap_or_default(),
            modifier_record: self.modifier_record.clone().unwrap_or_default(),
            transmute_record: self.transmute_record.clone().unwrap_or_default(),
            component_record: self.component_record.clone().unwrap_or_default(),
            relic_completion_bonus_record: self
                .relic_completion_bonus_record
                .clone()
                .unwrap_or_default(),
            augment_record: self.augment_record.clone().unwrap_or_default(),
            ascended_affix_record: self.ascendant_record.clone().unwrap_or_default(),
            ascended_affix_2h_record: self.ascendant_2h_record.clone().unwrap_or_default(),
            item_seed: self.item_seed.unwrap_or_default(),
            component_seed: self.component_seed.unwrap_or_default(),
            augment_seed: self.augment_seed.unwrap_or_default(),
            seed_rerolls: self.seed_rerolls.unwrap_or_default(),
            affix_rerolls: self.affix_rerolls.unwrap_or_default(),
            stack_count: self.stack_count.unwrap_or_default(),
            is_hardcore: self.hardcore,
            mod_name: Some(self.normalized_mod()),
        }
    }
}

macro_rules! sqlite_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name { $(#[serde(rename = $text)] $variant),+ }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(rusqlite::types::FromSqlError::InvalidType),
                }
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
    };
}

pub(crate) use sqlite_enum;

sqlite_enum! {
    ItemState {
        Available => "available",
        Reserved => "reserved",
        IncomingPending => "incoming_pending",
        GamePending => "game_pending",
        GameOwned => "game_owned",
        Quarantined => "quarantined",
        Retired => "retired",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VaultItem {
    pub item_id: String,
    pub revision: u64,
    pub descriptor: PhysicalDescriptor,
    pub content_hash: [u8; 32],
    pub state: ItemState,
    pub display_name: Option<String>,
    pub rarity: Option<String>,
    pub level_requirement: Option<f64>,
    pub unresolved_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl VaultItem {
    pub(crate) fn new(
        item_id: String,
        descriptor: PhysicalDescriptor,
        state: ItemState,
        now: i64,
    ) -> Result<Self> {
        Ok(Self {
            item_id,
            revision: 1,
            content_hash: descriptor.content_hash()?,
            descriptor,
            state,
            display_name: None,
            rarity: None,
            level_requirement: None,
            unresolved_reason: None,
            created_at: now,
            updated_at: now,
        })
    }
}
