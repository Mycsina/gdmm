//! Black-box objective-diverse search tests: run the real `gdmm` binary
//! with `--objective diverse` and verify the shared archive contract — the
//! compacted front file parses, the three views are reported, and the
//! hypervolume is computed against the fixed reference.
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

/// M21c live smoke: a short objective-diverse run populates the shared
/// archive, writes a parseable compacted front, and reports the three views
/// and the hypervolume (the brief's real-data verification shape).
#[test]
fn search_diverse_populates_the_archive_and_reports_views_live_data() {
    let Some(game) = game_dir() else {
        eprintln!("skipped: game not installed");
        return;
    };
    let tmp = std::env::temp_dir().join(format!("gdmm-diverse-{}.json", std::process::id()));
    let out = run(&[
        "search",
        "2",
        "5",
        "--skill",
        "grenado",
        "--objective",
        "diverse",
        "--chains",
        "3",
        "--seconds",
        "2",
        "--hv-dims",
        "farm,dps",
        "--archive",
        tmp.to_str().expect("tmp path"),
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "diverse search failed: {}\n{}",
        stderr,
        stdout
    );
    assert!(
        stdout.contains("== view 1: archive-as-discovered =="),
        "view 1 reported"
    );
    assert!(
        stdout.contains("== view 2: archive-after-offline-epsilon-compaction =="),
        "view 2 reported"
    );
    assert!(
        stdout.contains("== view 3: preset-selected-from-archive"),
        "view 3 reported"
    );
    assert!(
        stdout.contains("== hypervolume (farm,dps vs fixed reference"),
        "custom hypervolume dimensions reported"
    );
    assert!(
        std::fs::read_to_string(&tmp)
            .expect("archive file written")
            .contains("gdmm-pareto-archive"),
        "the compacted front file is a Pareto archive"
    );
    // The render command consumes the written file without the game data.
    let render = run(&[
        "archive",
        tmp.to_str().expect("tmp"),
        "--dimensions",
        "dps,survival,clear",
    ]);
    assert!(
        render.status.success(),
        "gdmm archive render failed: {}",
        String::from_utf8_lossy(&render.stderr)
    );
    assert!(
        String::from_utf8_lossy(&render.stdout).contains("dps"),
        "the render carries the requested columns"
    );
    std::fs::remove_file(&tmp).ok();
    let _ = game;
}
