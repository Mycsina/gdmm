//! M23 gear-swap advisor live smoke: `gdmm swap` must sweep an owned-item
//! pool against a real imported spec on the installed game data — every
//! equipped slot reports either a ranked upgrade or an honest "no upgrade
//! found", and the JSON report parses with the pinned format header.
//!
//! The stash fixture (`fixtures/swap/owner-stash.json`) is a synthetic
//! GDIA-format list whose record paths are real game records harvested
//! from the owner specs and live-data evidence, so the test has genuine
//! items even without GDIA installed.
//!
//! Same skip-if-no-data convention as archetypes.rs; release-profile only,
//! because the strict development audit fails model loads in debug builds
//! by contract (tasks/m23.md P0-D2).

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
fn gear_swap_sweeps_the_owner_sorcerer_against_the_stash_fixture() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec = repo.join("fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
    let stash = repo.join("fixtures/swap/owner-stash.json");
    let save =
        std::env::temp_dir().join(format!("gdmm-gear-swap-smoke-{}.json", std::process::id()));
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
    // The markdown header and the per-slot honesty contract.
    assert!(
        stdout.contains("# gdmm gear swap"),
        "missing header:\n{stdout}"
    );
    for slot in ["Head", "Chest", "Ring 1", "Ring 2", "Main Hand"] {
        assert!(
            stdout.contains(&format!("## {slot}")),
            "slot {slot} missing"
        );
    }
    for slot in [
        "Head",
        "Shoulders",
        "Chest",
        "Hands",
        "Legs",
        "Waist",
        "Feet",
        "Amulet",
        "Medal",
        "Ring 1",
        "Ring 2",
        "Main Hand",
        "Off Hand",
        "Relic",
    ] {
        let section = stdout
            .split(&format!("## {slot}\n"))
            .nth(1)
            .expect("slot section");
        let section = section.split("##").next().unwrap();
        assert!(
            section.contains("upgrade found") || section.contains("no upgrade found"),
            "slot {slot} lacks its verdict: {section}"
        );
    }
    // Every reported alternative carries the roll-uncertainty note.
    if stdout.contains("| alternative |") {
        assert!(
            stdout.contains("base-record only; owned affixes/rolls not modeled"),
            "an alternative row is missing the roll-uncertainty note"
        );
    }
    // The JSON report parses with the pinned format header.
    let raw = std::fs::read_to_string(&save).expect("report written");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON report");
    assert_eq!(json["format"], "gdmm-gear-swap");
    assert_eq!(json["version"], 1);
    assert_eq!(json["stash"]["resolved"], 16);
    let _ = std::fs::remove_file(&save);
}
