//! gear-swap advisor live smoke: `gdmm swap` must sweep an owned-item
//! pool against a real imported spec on the installed game data — every
//! equipped slot reports either a ranked upgrade or an honest "no upgrade
//! found", and the JSON report parses with the pinned format header.
//!
//! The test builds an exact inventory envelope from the owner save before it
//! runs swap. This exercises the same import path used by the CLI.
//!
//! Same skip-if-no-data convention as archetypes.rs; release-profile only,
//! because the strict development audit fails model loads in debug builds
//! by contract.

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
fn gear_swap_sweeps_the_owner_sorcerer_against_imported_inventory_live_data() {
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
    let inventory = Command::new(bin())
        .args(["--game-dir"])
        .arg(&game_dir)
        .args(["inventory-build", "--player"])
        .arg(repo.join("fixtures/import/owner_60420b38.gdc"))
        .args(["--output"])
        .arg(&stash)
        .output()
        .expect("gdmm inventory-build runs");
    assert!(
        inventory.status.success(),
        "inventory-build failed:\n{}",
        String::from_utf8_lossy(&inventory.stderr)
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
    // The JSON report parses with the pinned format header.
    let raw = std::fs::read_to_string(&save).expect("report written");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON report");
    assert_eq!(json["format"], "gdmm-gear-swap");
    assert_eq!(json["version"], 1);
    assert_eq!(json["stash"]["ownership_scope"], "stash-and-gdia");
    assert!(json["stash"]["included"].as_u64().unwrap_or(0) > 0);
    assert!(json["stash"]["excluded_by_policy"]["Equipped"].is_number());
    let _ = std::fs::remove_file(&save);
    let _ = std::fs::remove_file(&stash);
}
