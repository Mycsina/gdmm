//! Owned recipe rows retain their exact source identity and never become gear
//! candidates; the public CLI operation succeeds without unresolved rows.
//!
//! The test builds an exact inventory envelope from the owner save, resolves
//! it against the installed model, and exercises the public swap CLI.
//!
//! Same skip-if-no-data convention as archetypes.rs; release-profile only,
//! because the strict development audit fails model loads in debug builds
//! by contract.

use gd_model::inventory::InventorySource;
use gd_model::items::{KnownNonGearKind, Slot};
use std::path::PathBuf;
use std::process::Command;

fn game_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    p.join("database")
        .join("database.arz")
        .is_file()
        .then_some(p)
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_gd-cli")
}

#[test]
fn owned_recipe_rows_are_classified_and_conserved_against_installed_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec = repo.join("fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
    let stash = std::env::temp_dir().join(format!(
        "gdmm-gear-swap-inventory-{}.json",
        std::process::id()
    ));
    let save =
        std::env::temp_dir().join(format!("gdmm-gear-swap-smoke-{}.json", std::process::id()));
    const FORMULA: &str = "records/items/crafting/blueprints/relic/craft_relic_d021.dbr";
    const TARGET_RELIC: &str = "records/items/gearrelic/d021_relic.dbr";
    const OWNER_SAVE_SHA256: &str =
        "60420b38b6c73cdea34efc3a6eb434ba826bc10795f0198ce5700f48ae2a6952";
    let owner_save = repo.join("fixtures/import/owner_60420b38.gdc");

    // This integration check uses the installed Store and the production
    // inventory and physical-pool paths, with the immutable owner save fixture.
    let model = gd_app::load_model(&game_dir).expect("installed game model loads");
    let (snapshot, _) = gd_app::collect_inventory(Some(&owner_save), &[], None, None)
        .expect("owner inventory builds");
    assert!(snapshot.unresolved.is_empty());
    assert_eq!(
        model.items.known_non_gear_kind(FORMULA),
        Some(KnownNonGearKind::ArtifactFormula)
    );
    assert!(!model.items.by_path.contains_key(FORMULA));
    let target_id = *model
        .items
        .by_path
        .get(TARGET_RELIC)
        .expect("crafted target remains a real gear record");
    assert_eq!(model.items.items[target_id as usize].slot, Slot::Relic);
    assert!(
        !snapshot
            .items
            .iter()
            .any(|item| item.base_record == TARGET_RELIC)
    );

    let recipe = snapshot
        .items
        .iter()
        .find(|item| item.base_record == FORMULA)
        .expect("the owner save contains the exact recipe row");
    assert_eq!(recipe.item_seed, 1_307_993_131);
    assert!(matches!(
        &recipe.source,
        InventorySource::SaveInventory { save_sha256, bag: 1, index: 11 }
            if save_sha256.as_str() == OWNER_SAVE_SHA256
    ));

    let original = snapshot.clone();
    let raw_inventory = snapshot.to_json().expect("inventory envelope serializes");
    std::fs::write(&stash, &raw_inventory).expect("inventory envelope writes");
    let pool = gd_search::item_pool::resolve_physical_pool(&raw_inventory, &model.items)
        .expect("owner inventory resolves against the installed Store");
    assert!(
        pool.unresolved.is_empty(),
        "unknown records remain blocking"
    );
    assert!(
        pool.items.iter().any(|item| {
            item.base_record != FORMULA && model.items.by_path.contains_key(&item.base_record)
        }),
        "ordinary owned gear still resolves as a candidate"
    );
    assert!(
        pool.items
            .iter()
            .all(|item| item.base_record != FORMULA && item.base_record != TARGET_RELIC)
    );
    let excluded_recipe = pool
        .excluded_rows
        .iter()
        .find(|row| row.item.base_record == FORMULA)
        .expect("recipe is retained outside the candidate gear pool");
    assert_eq!(
        excluded_recipe.disposition,
        gd_search::item_pool::ExcludedPhysicalDisposition::KnownNonCandidate(
            KnownNonGearKind::ArtifactFormula
        )
    );
    let restored = pool.into_inventory_snapshot();
    assert_eq!(restored.source_fingerprints, original.source_fingerprints);
    assert_eq!(restored.unresolved, original.unresolved);
    let mut expected_rows = original.items.clone();
    expected_rows.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    let mut restored_rows = restored.items;
    restored_rows.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    assert_eq!(
        restored_rows, expected_rows,
        "every physical row and roll field survives"
    );
    let out = Command::new(bin())
        .args(["--game-dir"])
        .arg(&game_dir)
        .arg("swap")
        .arg(&spec)
        .args(["--stash", &stash.to_string_lossy(), "--save"])
        .arg(&save)
        .output()
        .expect("gdmm swap runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "gdmm swap failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The user-facing owned operation must now consume the same exact envelope.
    let raw = std::fs::read_to_string(&save).expect("report written");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON report");
    assert_eq!(json["stash"]["unresolved"], 0);
    let _ = std::fs::remove_file(&save);
    let _ = std::fs::remove_file(&stash);
}
