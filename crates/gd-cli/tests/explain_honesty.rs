//! Milestone B round-trip honesty sweep: `gdmm explain` must produce the
//! three ablation sections and exit 0 on the acceptance fixture and on every
//! M5 archetype fixture. The report's deltas are computed through the M12
//! exact incremental path; every reported state is re-evaluated through the
//! full fold, and ANY disagreement fails the run (nonzero exit + a
//! "round-trip honesty FAILED" line). This is the milestone's bug-hunting
//! deliverable: an evaluator bug that makes the two paths disagree on a
//! fixture state fails here.
//!
//! Runs the real binary against the installed game data (same convention as
//! archetypes.rs); skipped with a note when the game is not installed.

use std::path::{Path, PathBuf};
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

fn explain_ok(game_dir: &Path, spec: &Path) -> (bool, String) {
    let out = Command::new(bin())
        .args(["--game-dir"])
        .arg(game_dir)
        .args(["explain"])
        .arg(spec)
        .output()
        .expect("gdmm explain runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    (out.status.success(), stdout)
}

#[test]
fn explain_round_trip_honesty_on_the_acceptance_fixture_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/acceptance/sorcerer_ZP4m7YGZ.json");
    let (ok, stdout) = explain_ok(&game_dir, &spec);
    for section in [
        "== ablation report ==",
        "== per-item ablation ==",
        "== per-skill marginal report ==",
        "== devotion ablation ==",
        "round-trip honesty:",
    ] {
        assert!(
            stdout.contains(section),
            "missing section {section:?} in:\n{stdout}"
        );
    }
    assert!(
        ok && stdout.contains("all consistent"),
        "round-trip honesty failed on the acceptance fixture:\n{stdout}"
    );
}
#[test]
fn explain_round_trip_honesty_on_every_m5_archetype_fixture_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/archetypes");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&fixtures)
        .expect("fixtures dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no M5 fixture files found");
    for spec in &files {
        let name = spec.file_name().unwrap().to_string_lossy().to_string();
        // The archetype files are fixture wrappers ({name, spec,
        // evaluations, expected, ...}); explain operates on the inner spec.
        let wrapper: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(spec).expect("read fixture"))
                .expect("fixture parses");
        let inner = &wrapper["spec"];
        let tmp = std::env::temp_dir().join(format!("gdmm-explain-{name}"));
        std::fs::write(&tmp, serde_json::to_string_pretty(inner).unwrap()).unwrap();
        let (ok, stdout) = explain_ok(&game_dir, &tmp);
        std::fs::remove_file(&tmp).ok();
        assert!(
            ok && stdout.contains("all consistent"),
            "round-trip honesty failed on {name}:\n{stdout}"
        );
    }
}
#[test]
fn explain_round_trip_honesty_on_the_devotion_layout_fixtures_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    // Constellation-based layouts exercise the remove_constellation delta
    // path (the acceptance fixture is exact-star based).
    for name in ["devotion-layout-A.json", "devotion-layout-B.json"] {
        let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name);
        let (ok, stdout) = explain_ok(&game_dir, &spec);
        assert!(
            ok && stdout.contains("all consistent"),
            "round-trip honesty failed on {name}:\n{stdout}"
        );
    }
}
