//! Build one owned-inventory envelope from save, transfer, and GDIA sources.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use gd_data::provenance::sha256_hex;
use gd_model::inventory::InventorySnapshot;
use gd_model::items::ItemDb;

/// Summary emitted after the complete union is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InventoryBuildReport {
    pub input_sources: usize,
    pub source_fingerprints: usize,
    pub items: usize,
    pub unresolved: usize,
    pub deduplicated: usize,
}

/// Collect and checked-merge all requested inventory sources. No output file
/// is touched by this function.
pub(crate) fn collect(
    player: Option<&Path>,
    transfers: &[PathBuf],
    gdia: Option<&Path>,
    items: Option<&ItemDb>,
) -> Result<(InventorySnapshot, InventoryBuildReport)> {
    if player.is_none() && transfers.is_empty() && gdia.is_none() {
        bail!("inventory-build requires at least one source");
    }
    let mut snapshots = Vec::new();
    if let Some(path) = player {
        let data = std::fs::read(path)
            .with_context(|| format!("reading player save {}", path.display()))?;
        let save = gd_model::save::parse_save(&data)
            .with_context(|| format!("parsing player save {}", path.display()))?;
        snapshots.push(InventorySnapshot::from_save(&save, sha256_hex(&data)));
    }
    for path in transfers {
        let data = std::fs::read(path)
            .with_context(|| format!("reading transfer stash {}", path.display()))?;
        let stash = gd_model::transfer::parse_transfer(&data)
            .with_context(|| format!("parsing transfer stash {}", path.display()))?;
        let file_kind = transfer_kind(path)?;
        snapshots.push(InventorySnapshot::from_transfer(
            &stash,
            sha256_hex(&data),
            file_kind,
        ));
    }
    if let Some(path) = gdia {
        let data = std::fs::read(path)
            .with_context(|| format!("reading GDIA export {}", path.display()))?;
        let items = items.ok_or_else(|| anyhow::anyhow!("GDIA input requires --game-dir"))?;
        let raw = std::str::from_utf8(&data)
            .with_context(|| format!("GDIA export {} is not UTF-8 JSON", path.display()))?;
        let pool = gd_search::item_pool::resolve_physical_pool(raw, items).map_err(|error| {
            anyhow::anyhow!("resolving GDIA export {}: {error}", path.display())
        })?;
        let mut snapshot = pool.into_inventory_snapshot();
        snapshot.add_source("gdia-export.json", sha256_hex(&data));
        snapshots.push(snapshot);
    }

    let mut merged = InventorySnapshot::default();
    let mut deduplicated = 0;
    for snapshot in snapshots {
        let report = merged
            .try_extend(&snapshot)
            .map_err(|error| anyhow::anyhow!("merging inventory sources: {error}"))?;
        deduplicated += report.deduplicated_instance_ids.len();
    }
    let report = InventoryBuildReport {
        input_sources: usize::from(player.is_some())
            + transfers.len()
            + usize::from(gdia.is_some()),
        source_fingerprints: merged.source_fingerprints.len(),
        items: merged.items.len(),
        unresolved: merged.unresolved.len(),
        deduplicated,
    };
    Ok((merged, report))
}

/// Write a complete versioned envelope through the repository's durable
/// same-directory atomic replacement writer.
pub(crate) fn write(snapshot: &InventorySnapshot, output: &Path) -> Result<()> {
    gd_search::durable_io::write_json_pretty(output, &snapshot.to_envelope())
        .map_err(anyhow::Error::msg)
}

/// Run the CLI workflow, loading the game model only when GDIA resolution is
/// requested.
pub(crate) fn run(
    game_dir: &Path,
    player: Option<&Path>,
    transfers: &[PathBuf],
    gdia: Option<&Path>,
    output: &Path,
) -> Result<()> {
    let model = gdia.map(|_| super::load_model(game_dir)).transpose()?;
    let (snapshot, report) = collect(player, transfers, gdia, model.as_ref().map(|m| &m.items))?;
    write(&snapshot, output)?;
    println!("inventory input sources: {}", report.input_sources);
    println!(
        "inventory source fingerprints: {}",
        report.source_fingerprints
    );
    println!("inventory items: {}", report.items);
    println!("inventory unresolved: {}", report.unresolved);
    println!(
        "inventory deduplicated instance IDs: {}",
        report.deduplicated
    );
    println!("inventory written to {}", output.display());
    Ok(())
}

fn transfer_kind(path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow::anyhow!("transfer path has no UTF-8 file name"))?;
    let kind = match path.extension().and_then(|ext| ext.to_str()) {
        Some("gst") | Some("dst") | Some("cst") => name.to_string(),
        _ => bail!(
            "transfer input {} must have a .gst, .dst, or .cst extension",
            path.display()
        ),
    };
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::inventory::InventorySource;

    fn item_db(path: &str) -> ItemDb {
        let mut db = ItemDb::default();
        db.by_path.insert(path.to_string(), 0);
        db.items.push(gd_model::items::Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: String::new(),
            slot: gd_model::items::Slot::Amulet,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Magical,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            skill_modifiers: vec![],
            mastery_bonuses: vec![],
            pet_bonus: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
            granted_skills: vec![],
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            two_hand: false,
            dual_wield_melee: false,
            dual_wield_ranged: false,
        });
        db
    }

    #[test]
    fn gdia_collection_preserves_source_hash_and_exact_count() {
        let path = std::env::temp_dir().join(format!(
            "gdmm-inventory-test-{}-{}.json",
            std::process::id(),
            sha256_hex(b"pool")
        ));
        let raw = r#"{"schema":"gdmm-item-pool-v2","source_db_sha256":"db","items":[{"gdia_id":7,"base_record":"records/items/a.dbr"}]}"#;
        std::fs::write(&path, raw).unwrap();
        let db = item_db("records/items/a.dbr");
        let (snapshot, report) = collect(None, &[], Some(&path), Some(&db)).unwrap();
        assert_eq!(report.input_sources, 1);
        assert_eq!(report.source_fingerprints, 2);
        assert_eq!(report.items, 1);
        assert_eq!(report.unresolved, 0);
        assert_eq!(
            snapshot.items[0].source,
            InventorySource::Gdia {
                db_sha256: "db".into(),
                gdia_id: 7,
            }
        );
        assert_eq!(
            snapshot.source_fingerprints["gdia-export.json"],
            sha256_hex(raw.as_bytes())
        );
        let output = path.with_extension("inventory.json");
        write(&snapshot, &output).unwrap();
        let round_trip = gd_model::inventory::InventorySnapshot::from_json(
            &std::fs::read_to_string(&output).unwrap(),
        )
        .unwrap();
        assert_eq!(round_trip, snapshot);
        std::fs::remove_file(output).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn collection_requires_a_source_and_does_not_write_on_failure() {
        let output = std::env::temp_dir().join(format!(
            "gdmm-inventory-test-{}-output.json",
            std::process::id()
        ));
        assert!(collect(None, &[], None, None).is_err());
        assert!(!output.exists());
        std::fs::write(&output, "previous envelope").unwrap();
        let missing = output.with_extension("missing.gdc");
        assert!(collect(Some(&missing), &[], None, None).is_err());
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            "previous envelope"
        );
        let _ = std::fs::remove_file(output);
    }
}
