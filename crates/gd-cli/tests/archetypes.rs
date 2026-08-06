//! M5 archetype regression: `gdmm archetypes` must print the full locked
//! regression table and exit 0. A later evaluator change that moves a row
//! fails the harness's locked-value check and exits nonzero, because a
//! perfect optimizer over an archetype-wrong evaluator is unusable (ROADMAP
//! gate before M8 exact search).
//!
//! Runs the real binary against the installed game data (same convention as
//! import_save.rs); skipped with a note when the game is not installed.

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
fn archetype_regression_table_is_locked_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/archetypes");
    let out = Command::new(bin())
        .args(["--game-dir"])
        .arg(&game_dir)
        .args(["archetypes", "--fixtures"])
        .arg(&fixtures)
        .output()
        .expect("gdmm archetypes runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // Every one of the ten fixture rows must be present with its evaluation
    // label.
    for row in [
        "aar",
        "dar",
        "dot",
        "grenado",
        "pet",
        "retaliation",
        "rotation",
        "shapeshift",
        "spam",
        "wps",
    ] {
        assert!(
            stdout.contains(&format!("{row:<14}")),
            "fixture {row} missing from the regression table:\n{stdout}\n{stderr}"
        );
    }
    assert!(
        out.status.success(),
        "archetype regression failed (a locked row moved):\n{stdout}\n{stderr}"
    );
}
