//! End-to-end tests for `gdmm dump-save` + `gdmm v11-corpus` (M21a): the
//! version/block dump over the checked-in v4 and v11 fixture saves and the
//! corpus preservation command. Skipped (with a note) when the game is not
//! installed (the CLI resolves the install at startup).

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
fn dump_save_reports_versions_and_block_versions_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "dump-save",
        fixture("import/sorcerer_v11_fixture.gdc").to_str().unwrap(),
    ]);
    assert!(stdout.contains("archive v8"), "archive version 8 printed");
    // The v11 fixture: inventory kind 3 version 11, stash kind 4 version
    // 11, skills kind 8 version 8, play summary kind 16 version 12.
    let kind = |row: &str| {
        stdout
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{row} ")))
            .expect("block row")
    };
    let ver = |row: &str| kind(row).split_whitespace().nth(1).unwrap().to_string();
    assert_eq!(ver("3"), "11", "inventory block v11");
    assert_eq!(ver("4"), "11", "stash block v11");
    assert_eq!(ver("8"), "8", "skills block v8");
    assert_eq!(ver("16"), "12", "play summary block v12");
    // All schema-free checksum verdicts present; no FAIL on any block.
    assert!(stdout.contains("checksum"), "checksum column");
    assert!(
        !stdout.lines().any(|l| l.trim_end().ends_with("FAIL")),
        "no failed block checksums"
    );
    // The parse line carries the character.
    assert!(
        stdout.contains("parse: bate em mim"),
        "parse verdict printed"
    );
}

#[test]
fn dump_save_reports_v4_era_versions_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "dump-save",
        fixture("import/sorcerer_fixture.gdc").to_str().unwrap(),
    ]);
    let inventory = stdout
        .lines()
        .find(|l| l.trim_start().starts_with("3 "))
        .expect("inventory row");
    assert_eq!(
        inventory.split_whitespace().nth(1),
        Some("4"),
        "fixture save keeps the v4 inventory block"
    );
    assert!(
        stdout.contains("parse: ") && stdout.contains("lvl"),
        "parse verdict printed"
    );
}

#[test]
fn v11_corpus_copies_originals_and_writes_summaries_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let out = std::env::temp_dir().join(format!("gdmm-v11-corpus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let stdout = run(&[
        "dev",
        "v11-corpus",
        out.to_str().unwrap(),
        fixture("import/sorcerer_v11_fixture.gdc").to_str().unwrap(),
        fixture("import/sorcerer_fixture.gdc").to_str().unwrap(),
    ]);
    assert!(
        stdout.contains("v11-corpus") || stdout.contains("->"),
        "corpus rows print"
    );
    let sorc = out.join("v11-corpus/bate em mim");
    let original = fixture("import/sorcerer_v11_fixture.gdc");
    let copied = sorc.join("player.gdc");
    assert!(copied.is_file(), "original save copied");
    assert_eq!(
        std::fs::read(&original).unwrap(),
        std::fs::read(&copied).unwrap(),
        "corpus copy is byte-exact"
    );
    let summary: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sorc.join("summary.json")).unwrap())
            .expect("summary json");
    assert_eq!(summary["character"], serde_json::json!("bate em mim"));
    assert_eq!(summary["archive_version"], serde_json::json!(8));
    assert_eq!(summary["level"], serde_json::json!(100));
    assert!(
        summary["source_path"]
            .as_str()
            .unwrap()
            .ends_with("sorcerer_v11_fixture.gdc"),
        "source path recorded"
    );
    assert_eq!(
        summary["blocks"][2]["version"],
        serde_json::json!(11),
        "inventory block v11 in the summary"
    );
    assert_eq!(
        summary["blocks"][2]["kind"],
        serde_json::json!(3),
        "block kinds in archive order"
    );
    let eq = summary["equipment"].as_array().unwrap();
    assert!(eq.iter().any(|e| e["slot"] == serde_json::json!("Head")));
    assert!(eq.iter().any(|e| e["slot"] == serde_json::json!("Relic")));
    let weapons = summary["weapons_primary"].as_array().unwrap();
    assert_eq!(weapons.len(), 2, "primary weapon pair");
    assert!(
        weapons[0]["base"].as_str().unwrap().contains("gun1h"),
        "main-hand weapon in weapons_primary"
    );
    let readme = std::fs::read_to_string(out.join("v11-corpus/README.md")).expect("readme");
    assert!(readme.contains("v11-corpus"), "readme explains the corpus");
    assert!(readme.contains("GDCX"), "readme cites the reference");
    let _ = std::fs::remove_dir_all(&out);
}
