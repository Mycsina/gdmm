//! End-to-end tests for `gdmm roll-corpus`: the M20 corpus report over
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

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path)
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
fn roll_corpus_reports_the_fixture_corpus_pinned_to_the_data_fingerprint_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "roll-corpus",
        fixture("import/sorcerer_fixture.gdc").to_str().unwrap(),
    ]);
    assert!(
        stdout.contains("== roll corpus =="),
        "corpus section prints"
    );
    assert!(
        stdout.contains("jittered stats over"),
        "per-save row prints"
    );
    assert!(
        stdout.contains("observed rolls: 0"),
        "no observed rolls exist (saves store seeds only)"
    );
    assert!(
        stdout.contains("== triples by stat family =="),
        "family breakdown prints"
    );
    assert!(stdout.contains("damage"), "damage family present");
    assert!(stdout.contains("defense"), "defense family present");
    assert!(
        stdout.contains("== triples by data version =="),
        "version breakdown prints"
    );
    // The triples are pinned by the M1 fingerprint of the load.
    assert!(
        stdout.contains("steam-build-"),
        "game version pinned: {}",
        &stdout
    );
    assert!(
        stdout.contains("== jitter census (data-defined roll ranges) =="),
        "jitter census prints"
    );
    assert!(
        stdout.contains("verdict: not enough evidence; staying with data-defined roll ranges"),
        "verdict explains the missing observations"
    );
}

#[test]
fn roll_corpus_report_flag_lists_every_triple_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "roll-corpus",
        "--report",
        fixture("import/sorcerer_fixture.gdc").to_str().unwrap(),
    ]);
    let triples = stdout
        .lines()
        .filter(|l| l.starts_with("  triple "))
        .count();
    assert!(triples > 0, "per-triple listing prints");
    assert!(
        stdout
            .lines()
            .any(|l| l.contains("range [") && l.contains("jitter")),
        "triple lines carry the data-defined range and jitter"
    );
    let summary = stdout
        .lines()
        .find(|l| l.starts_with("  total triples:"))
        .expect("summary line");
    let n: usize = summary.split_whitespace().nth(2).unwrap().parse().unwrap();
    assert_eq!(n, triples, "summary counts the printed triples");
}

#[test]
fn roll_corpus_scans_the_bottle_saves_when_no_paths_are_given_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&["dev", "roll-corpus"]);
    // Every bottle save parses since M21a (both the v4- and the v11-layout
    // inventories); each is either imported (jittered stats reported) or
    // loudly rejected, never silently dropped.
    assert!(
        stdout.contains("jittered stats over"),
        "bottle saves are either imported or loudly rejected"
    );
    let total_line = stdout
        .lines()
        .find(|l| l.starts_with("  total triples:"))
        .expect("total triples line");
    let n: usize = total_line
        .split_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        n > 0,
        "the corpus over the bottle saves is non-empty: {total_line}"
    );
    assert!(stdout.contains("observed rolls: 0"));
    assert!(
        stdout.contains("verdict: not enough evidence"),
        "verdict names the evidence shortfall"
    );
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
    assert!(
        stdout.contains("verdict: not enough evidence"),
        "verdict names the evidence shortfall"
    );
}
