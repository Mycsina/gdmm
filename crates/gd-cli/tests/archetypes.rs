//! M5 archetype regression: `gdmm archetypes` must print the full locked
//! regression table and exit 0. A later evaluator change that moves a row
//! fails the harness's locked-value check and exits nonzero, because a
//! perfect optimizer over an archetype-wrong evaluator is unusable (ROADMAP
//! gate before M8 exact search).
//!
//! Update robustness (build-pin): the locked rows are pinned per game build.
//! The `archetypes` command resolves the installed build from the loaded
//! data provenance and requires its entry in the build registry
//! (`fixtures/registry.json`); an unpinned build fails with the actionable
//! `gdmm fixtures repin` message, never with a confusing assertion diff.
//! Re-pinning is deliberate: `gdmm fixtures repin --plan` writes the diff to
//! `fixtures/repin-diff.md`, `--yes` applies it, and the commit of the diff
//! is the human review step. Rows marked `"status": "unresolved-on-<build>"`
//! in the fixtures are reported distinctly and refused by the re-pin.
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
        .args(["dev", "archetypes", "--fixtures"])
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
