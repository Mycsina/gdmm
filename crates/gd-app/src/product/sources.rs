//! Exact physical sources for a Grim Dawn improvement request.

use crate::LoadedModel;
use anyhow::{Context, Result, bail};
use gd_model::build_spec::{Build, CandidateBuild};
use gd_model::inventory::InventorySnapshot;
use gd_model::items::Slot;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// All physical sources accepted by the product operation.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct OwnedSources {
    pub envelope: Option<String>,
    /// Deferred file input, mutually exclusive with `envelope`. Application-only
    /// intent: this field does not change the serialized OwnedSources contract.
    #[serde(skip)]
    pub envelope_path: Option<PathBuf>,
    pub player: Option<PathBuf>,
    pub transfers: Vec<PathBuf>,
    pub gdia: Option<PathBuf>,
}

/// Extract the character's hardcore mode and mod label from import provenance
/// metadata (checking both top-level and nested `character` objects).
pub(super) fn character_scope_from_metadata(
    source_metadata: Option<&serde_json::Value>,
) -> (Option<bool>, Option<String>) {
    let Some(meta) = source_metadata else {
        return (None, None);
    };
    let candidate = meta
        .get("character")
        .filter(|value| value.is_object())
        .unwrap_or(meta);
    let hardcore = candidate
        .get("hardcore")
        .or_else(|| candidate.get("is_hardcore"))
        .and_then(serde_json::Value::as_bool);
    let mod_name = candidate
        .get("mod")
        .or_else(|| candidate.get("mod_name"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    (hardcore, mod_name)
}

/// Resolve the current physical inventory, including an optional native Vault.
pub fn resolve_owned_sources_with_vault(
    model: &LoadedModel,
    sources: &OwnedSources,
    vault_path: Option<&Path>,
    source_metadata: Option<&serde_json::Value>,
) -> Result<ResolvedOwnedSources> {
    let (hardcore, mod_name) = character_scope_from_metadata(source_metadata);
    sources.resolve_with_reader_and_vault(
        model,
        hardcore,
        mod_name.as_deref(),
        vault_path,
        &mut |path| std::fs::read(path),
    )
}

/// Compare a product result's source fingerprints against freshly resolved inputs.
pub fn verify_owned_sources_with_vault(
    model: &LoadedModel,
    sources: &OwnedSources,
    vault_path: Option<&Path>,
    source_metadata: Option<&serde_json::Value>,
    expected: &BTreeMap<String, String>,
) -> Result<bool> {
    let current = resolve_owned_sources_with_vault(model, sources, vault_path, source_metadata)?;
    Ok(&current.snapshot.source_fingerprints == expected)
}

impl OwnedSources {
    pub(super) fn resolve_with_reader(
        &self,
        model: &LoadedModel,
        character_hardcore: Option<bool>,
        character_mod: Option<&str>,
        read: &mut impl FnMut(&std::path::Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<ResolvedOwnedSources> {
        self.resolve_with_reader_and_vault(model, character_hardcore, character_mod, None, read)
    }

    pub(super) fn resolve_with_reader_and_vault(
        &self,
        model: &LoadedModel,
        character_hardcore: Option<bool>,
        character_mod: Option<&str>,
        vault_path: Option<&Path>,
        read: &mut impl FnMut(&Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<ResolvedOwnedSources> {
        if self.envelope.is_some() && self.envelope_path.is_some() {
            bail!("owned sources cannot specify both envelope JSON and envelope_path");
        }
        // Repeated identical paths within this operation share the same bytes.
        // The cache is local: later operations always resolve fresh input.
        let mut bytes_by_path = BTreeMap::new();
        let mut read_once = |path: &std::path::Path| {
            if let Some(bytes) = bytes_by_path.get(path) {
                return Ok(Vec::clone(bytes));
            }
            let bytes = read(path)?;
            bytes_by_path.insert(path.to_path_buf(), bytes.clone());
            Ok(bytes)
        };
        let envelope = if let Some(path) = &self.envelope_path {
            Some(
                String::from_utf8(
                    read_once(path).with_context(|| {
                        format!("reading inventory envelope {}", path.display())
                    })?,
                )
                .with_context(|| format!("inventory envelope {} is not UTF-8", path.display()))?,
            )
        } else {
            self.envelope.clone()
        };
        let mut merged = InventorySnapshot::default();
        let mut any = false;
        let mut input_sources = usize::from(envelope.is_some());
        let mut deduplicated = 0;
        if let Some(raw) = &envelope {
            let physical = gd_search::item_pool::resolve_physical_pool(raw, &model.items)
                .map_err(anyhow::Error::msg)?;
            if physical.source_fingerprints.is_empty() || !physical.unresolved.is_empty() {
                bail!(
                    "owned search requires complete source fingerprints and zero unresolved inventory rows"
                );
            }
            if physical
                .items
                .iter()
                .all(|item| item.base_record.is_empty())
            {
                bail!("--item-pool resolves to zero owned base records; refusing empty pool");
            }
            merged = physical.into_inventory_snapshot();
            any = true;
        }
        if self.player.is_some() || !self.transfers.is_empty() || self.gdia.is_some() {
            let (snapshot, report) = crate::collect_inventory_with_reader(
                self.player.as_deref(),
                &self.transfers,
                self.gdia.as_deref(),
                Some(&model.items),
                &mut read_once,
            )?;
            input_sources += report.input_sources;
            deduplicated += report.deduplicated;
            let merge_report = merged
                .try_extend(&snapshot)
                .map_err(|error| anyhow::anyhow!("merging owned sources: {error}"))?;
            deduplicated += merge_report.deduplicated_instance_ids.len();
            any = true;
        }
        let vault = if let Some(path) = vault_path {
            let (snapshot, vault_id, inventory_revision) =
                gd_stash::Vault::read_inventory_snapshot(
                    path,
                    &model.items,
                    character_hardcore,
                    character_mod,
                )
                .with_context(|| format!("reading native Vault {}", path.display()))?;
            let report = merged
                .try_extend(&snapshot)
                .map_err(|error| anyhow::anyhow!("merging native Vault: {error}"))?;
            deduplicated += report.deduplicated_instance_ids.len();
            input_sources += 1;
            any = true;
            Some(serde_json::json!({
                "path": path,
                "vault_id": vault_id,
                "inventory_revision": inventory_revision,
            }))
        } else {
            None
        };
        if !any {
            bail!(
                "owned improve requires an inventory envelope, save, transfer stash, GDIA source, or native Vault"
            );
        }
        let (merged, excluded_scope_mismatch) =
            merged.filter_compatible_scope(character_hardcore, character_mod);
        if merged.items.is_empty() {
            if excluded_scope_mismatch > 0 {
                bail!(
                    "owned improve source has no compatible physical items ({excluded_scope_mismatch} excluded by hardcore/mod scope)"
                );
            }
            bail!("owned improve source has no resolved physical items");
        }
        if !merged.unresolved.is_empty() {
            bail!(
                "owned improve source has {} unresolved items",
                merged.unresolved.len()
            );
        }
        if merged.source_fingerprints.is_empty() {
            bail!("owned improve source has no source fingerprints");
        }
        let mut metadata = serde_json::json!({
            "player": self.player,
            "transfers": self.transfers,
            "gdia": self.gdia,
            "envelope": envelope.as_ref().map(|raw| serde_json::json!({
                "path": self.envelope_path,
                "content_sha256": gd_data::provenance::sha256_hex(raw.as_bytes()),
            })),
            "source_fingerprints": merged.source_fingerprints,
            "inventory_report": {
                "input_sources": input_sources,
                "source_fingerprints": merged.source_fingerprints.len(),
                "items": merged.items.len(),
                "unresolved": merged.unresolved.len(),
                "deduplicated": deduplicated,
                "excluded_scope_mismatch": excluded_scope_mismatch,
            },
        });
        if let Some(vault) = vault {
            metadata["vault"] = vault;
        }
        Ok(ResolvedOwnedSources {
            snapshot: merged,
            metadata,
        })
    }
}

pub struct ResolvedOwnedSources {
    pub snapshot: InventorySnapshot,
    pub metadata: serde_json::Value,
}

/// Keep caller/import provenance separate from the authoritative current source.
/// The existing extensible source metadata object is not a request to reread files.
pub(super) fn resolved_source_metadata(
    imported: Option<&serde_json::Value>,
    resolved: Option<&ResolvedOwnedSources>,
) -> Option<serde_json::Value> {
    match resolved {
        Some(resolved) => Some(serde_json::json!({
            "character": imported,
            "owned_sources": resolved.metadata,
        })),
        None => imported.cloned(),
    }
}

/// Resolve every equipped slot to one exact, unused physical source row.
/// Baselines without enough roll identity to distinguish duplicate copies
/// fail closed instead of depending on source iteration order.
pub fn resolve_owned_baseline_candidate(
    build: &Build,
    source_items: &[gd_model::inventory::OwnedItemInstance],
    source_fingerprints: &BTreeMap<String, String>,
) -> Result<CandidateBuild> {
    let mut selected = BTreeMap::new();
    let mut used = BTreeSet::new();
    for (slot, base) in &build.gear.items {
        let layer = |actual: &str, expected: Option<&String>| {
            expected.map_or(actual.is_empty(), |expected| expected == actual)
        };
        let matches = source_items.iter().filter(|row| {
            row.base_record == *base
                && !used.contains(&row.instance_id)
                && build.rolls.get(slot.name()).is_none_or(|rolls| {
                    rolls.item_seed == row.item_seed
                        && rolls.component_seed == row.component_seed
                        && rolls.augment_seed == row.augment_seed
                        && rolls.seed_rerolls == row.seed_rerolls
                        && rolls.affix_rerolls == row.affix_rerolls
                })
                && layer(&row.prefix_record, build.gear.prefix.get(slot))
                && layer(&row.suffix_record, build.gear.suffix.get(slot))
                && layer(&row.component_record, build.gear.component.get(slot))
                && layer(&row.augment_record, build.gear.augment.get(slot))
                && layer(&row.ascended_affix_record, build.gear.ascended.get(slot))
                && (*slot != Slot::Relic
                    || layer(
                        &row.relic_completion_bonus_record,
                        build.gear.relic_bonus.as_ref(),
                    ))
        });
        let mut matches = matches.collect::<Vec<_>>();
        if matches.len() > 1 {
            let equipped_slot = match slot {
                Slot::MainHand => "primary weapon 0",
                Slot::OffHand => "primary weapon 1",
                _ => slot.name(),
            };
            let mut equipped = matches.iter().copied().filter(|row| matches!(
                &row.source,
                gd_model::inventory::InventorySource::Equipped { slot, .. } if slot == equipped_slot
            ));
            if let Some(row) = equipped.next()
                && equipped.next().is_none()
            {
                matches = vec![row];
            }
        }
        if matches.len() > 1 {
            bail!(
                "owned source has multiple matching copies for {} ({}); exact roll/instance identity is required",
                slot.name(),
                base
            );
        }
        let row = matches.pop().ok_or_else(|| {
            anyhow::anyhow!(
                "owned source has no exact baseline row for {} ({})",
                slot.name(),
                base
            )
        })?;
        used.insert(row.instance_id.clone());
        selected.insert(*slot, row.clone());
    }
    CandidateBuild::from_owned_complete(build.clone(), selected, source_fingerprints.clone())
        .map_err(anyhow::Error::msg)
}
