//! End-to-end tests for `gdmm roll-corpus`: the corpus report over
//! the checked-in fixture save and the auto-discovered real saves. Skipped
//! (with a note) when the game is not installed.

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

fn run(args: &[&str]) -> String {
    let out = Command::new(bin())
        .args(args)
        .output()
        .expect("gd-cli runs");
    assert!(
        out.status.success(),
        "gd-cli {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn roll_corpus_reports_unreadable_saves_instead_of_aborting_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let missing = std::env::temp_dir().join(format!("gdmm-nosuch-{}.gdc", std::process::id()));
    let stdout = run(&["dev", "roll-corpus", missing.to_str().unwrap()]);
    assert!(stdout.contains("unreadable"), "unreadable save is reported");
}
