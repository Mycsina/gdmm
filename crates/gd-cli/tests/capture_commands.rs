//! End-to-end coverage for the current capture commands.
//!
//! The manifests are temporary protocol inputs, not checked-in captures. They
//! use the retained v11 fixture save and the installed 24825149 identity.

use std::path::{Path, PathBuf};
use std::process::Command;

const CURRENT_GAME_VERSION: &str = "steam-build-24825149";
const CURRENT_FINGERPRINT: &str =
    "689bba9440ec11064ec636c4b980e22afbbb7e263ecac8b64f7f4e000d52a90a";

fn game_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home).join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    path.join("database/database.arz").is_file().then_some(path)
}

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path)
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_gd-cli")
}

fn write_manifest(name: &str, rolls_observed: serde_json::Value) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("gdmm-capture-{name}-{}.json", std::process::id()));
    let manifest = serde_json::json!({
        "schema": "gdmm-capture-set-v1",
        "character": "synthetic-current-capture",
        "game_fingerprint": CURRENT_FINGERPRINT,
        "game_version": CURRENT_GAME_VERSION,
        "difficulty": "normal",
        "level": 100,
        "main_skill": "records/skills/playerclass02/grenado1.dbr",
        "states": [{
            "name": "equipped",
            "save_path": fixture("import/sorcerer_v11_fixture.gdc"),
            "screenshots": [],
            "toggles": {},
            "form": null,
            "notes": "synthetic current fixture",
            "game_derived": {}
        }],
        "rolls_observed": rolls_observed
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    path
}

fn run(game: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::new(bin())
        .arg("--game-dir")
        .arg(game)
        .args(args)
        .output()
        .expect("gd-cli runs");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn compare_capture_renders_a_current_synthetic_manifest() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let manifest = write_manifest("compare", serde_json::json!([]));
    let (ok, stdout, stderr) = run(
        &game,
        &["dev", "compare-capture", manifest.to_str().unwrap()],
    );
    std::fs::remove_file(&manifest).ok();
    assert!(ok, "compare-capture failed:\n{stdout}\n{stderr}");
    for term in [
        "raw skill damage",
        "flat modifier pool",
        "final tooltip minimum",
        "pending",
        "== capture JSON ==",
    ] {
        assert!(
            stdout.contains(term),
            "output is missing {term:?}: {stdout}"
        );
    }
    let json_start = stdout.rfind("== capture JSON ==").unwrap();
    let json = &stdout[json_start..];
    let value: serde_json::Value = serde_json::from_str(&json[json.find('{').unwrap()..]).unwrap();
    assert_eq!(value["schema"], "gdmm-capture-set-v1");
    assert_eq!(value["game_version"], CURRENT_GAME_VERSION);
    assert_eq!(value["states"].as_array().unwrap().len(), 1);
}

#[test]
fn capture_rolls_ingests_a_current_synthetic_observation() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let manifest = write_manifest(
        "rolls",
        serde_json::json!([{
            "item": "synthetic amulet",
            "slot": "neck",
            "stat": "defensiveAether",
            "nominal": 22.0,
            "min": 19.4,
            "max": 24.6,
            "observed": 23.0
        }]),
    );
    let (ok, stdout, stderr) = run(&game, &["dev", "capture-rolls", manifest.to_str().unwrap()]);
    std::fs::remove_file(&manifest).ok();
    assert!(ok, "capture-rolls failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("== observed rolls ingested =="), "{stdout}");
    assert!(stdout.contains("Amulet defensiveAether = 23"), "{stdout}");
    assert!(
        stdout.contains("insufficient — need 99 more observed rolls"),
        "{stdout}"
    );
    assert!(stdout.contains("no inference"), "{stdout}");
}

#[test]
fn mechanics_matrix_writes_current_fixture_coverage() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let output =
        std::env::temp_dir().join(format!("gdmm-mechanics-matrix-{}.md", std::process::id()));
    let (ok, stdout, stderr) = run(
        &game,
        &[
            "dev",
            "mechanics-matrix",
            "--output",
            output.to_str().unwrap(),
        ],
    );
    let doc = std::fs::read_to_string(&output).unwrap_or_default();
    std::fs::remove_file(&output).ok();
    assert!(ok, "mechanics-matrix failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("mechanics matrix written to"), "{stdout}");
    for term in [
        "# Mechanics / confidence matrix",
        "| mechanic | data rule | unit test | archetype fixture | in-game capture |",
        "raw skill damage per level",
        "pending capture",
        "unit test",
    ] {
        assert!(doc.contains(term), "matrix is missing {term:?}: {doc}");
    }
}
