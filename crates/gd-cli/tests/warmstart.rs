//! M22 black-box warm-start CLI tests: `gdmm search --init-build` seeds
//! ALNS restart 0 from the saved spec (the M21b warm-start chain's
//! injection path, previously study-only), reports the seeded restart in
//! the headline log line and the ALNS stats, and saves a parseable spec.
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

/// M22 warm-start smoke: seeding from a saved spec must take restart 0
/// through the injection path (seeded restarts >= 1), say so in the
/// headline, and write a spec the inverse parser accepts.
#[test]
fn init_build_seeds_alns_restart_zero_and_saves_a_valid_spec_live_data() {
    let Some(_) = game_dir() else {
        eprintln!("skipped: game not installed");
        return;
    };
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../evidence/grenado-showcase/specs/tanky-dps.json");
    assert!(spec.is_file(), "checked-in showcase spec present");
    let tmp = std::env::temp_dir().join(format!("gdmm-warmstart-{}.json", std::process::id()));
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
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "seeded search failed: {}\n{}",
        stderr,
        stdout
    );
    assert!(
        stdout.contains("warm start: seeded from the --init-build spec"),
        "headline must show the seed was used:\n{stdout}"
    );
    let seeded = stdout
        .split("seeded restarts: ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.trim_end_matches(',').parse::<u64>().ok())
        .unwrap_or_else(|| panic!("ALNS stats must report seeded restarts:\n{stdout}"));
    assert!(
        seeded >= 1,
        "restart 0 must be a warm-start injection:\n{stdout}"
    );
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&tmp).unwrap_or_else(|e| panic!("saved spec readable: {e}")),
    )
    .unwrap_or_else(|e| panic!("saved spec is valid JSON: {e}"));
    assert!(
        gd_search::archive::build_from_spec_json(&saved).is_some(),
        "saved spec must round-trip through the inverse parser"
    );
    let _ = std::fs::remove_file(&tmp);
}
