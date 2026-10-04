//! Black-box contract for a bounded `gdmm search --init-build --save` run.
//! A returned build must be saved as a centrally valid spec; an empty result
//! must fail without changing an existing output file.
//!
//! Runs the real binary against the installed game data (same convention as
//! the other live-data suites); skipped with a note when the game is not
//! installed.

use std::path::PathBuf;
use std::process::{Command, Output};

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

fn run(args: &[&str]) -> Output {
    let game = game_dir().expect("game present (test skipped earlier otherwise)");
    let mut cmd = Command::new(bin());
    cmd.arg("--game-dir").arg(&game).args(args);
    cmd.env("GDMM_NO_CACHE", "0");
    cmd.output().expect("gdmm runs")
}

/// The short live-data run may return a build or no build. Both outcomes must
/// preserve the `--save` artifact contract without relying on search counters.
#[test]
fn init_build_search_save_returns_a_valid_artifact_or_reports_no_build_live_data() {
    let Some(_) = game_dir() else {
        eprintln!("skipped: game not installed");
        return;
    };
    let spec =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gt-builds/tanky-dps.json");
    assert!(spec.is_file(), "checked-in showcase spec present");
    let tmp = std::env::temp_dir().join(format!("gdmm-warmstart-{}.json", std::process::id()));
    let sentinel = b"existing output must survive an empty search";
    std::fs::write(&tmp, sentinel).expect("sentinel output written");
    let out = run(&[
        "search",
        "2",
        "5",
        "--skill",
        "grenado",
        "--objective",
        "dps",
        "--seconds",
        "3",
        "--init-budget",
        "5",
        "--search-mode",
        "alns",
        "--init-build",
        spec.to_str().expect("spec path"),
        "--save",
        tmp.to_str().expect("tmp path"),
    ]);
    if out.status.success() {
        let raw = std::fs::read_to_string(&tmp).expect("successful save creates its artifact");
        assert_ne!(
            raw.as_bytes(),
            &sentinel[..],
            "successful save replaces old output"
        );
        let saved: serde_json::Value = serde_json::from_str(&raw).expect("saved spec is JSON");
        assert!(
            gd_search::archive::build_from_spec_json(&saved).is_some(),
            "saved spec parses as a Build"
        );
        let validation = run(&["build", tmp.to_str().expect("spec path")]);
        assert!(
            validation.status.success(),
            "saved spec passes the public build validator:\n{}\n{}",
            String::from_utf8_lossy(&validation.stderr),
            String::from_utf8_lossy(&validation.stdout)
        );
    } else {
        let existing = std::fs::read(&tmp).expect("failed save leaves old output readable");
        assert_eq!(
            existing.as_slice(),
            &sentinel[..],
            "a no-result search must preserve the existing output"
        );
        let stderr = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
        assert!(
            stderr.contains("no build") && stderr.contains("saved"),
            "failure must identify the empty result and that nothing was saved:\n{stderr}"
        );
    }
    let _ = std::fs::remove_file(&tmp);
}
