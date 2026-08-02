//! Integration tests against the real game data installed in the local
//! CrossOver bottle. Skipped (with a note) when the game is not installed.
//!
//! Exact counts pin the currently installed game version
//! (v1.2.1.x, includes Fangs of Asterkarn = gdx3). If the game updates,
//! re-extract and refresh these numbers deliberately.

use std::path::PathBuf;

use gd_data::{arc, arz, tags};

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

fn parse_arz(game: &std::path::Path, rel: &str) -> (arz::ArzDatabase, usize) {
    let t = std::time::Instant::now();
    let raw = std::fs::read(game.join(rel)).unwrap();
    let db = arz::parse_arz(&raw).unwrap();
    (db, t.elapsed().as_millis() as usize)
}

#[test]
fn parses_all_databases() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let cases = [
        ("database/database.arz", 34_114, 82_688),
        ("gdx1/database/GDX1.arz", 18_447, 57_204),
        ("gdx2/database/GDX2.arz", 16_451, 56_686),
        ("gdx3/database/GDX3.arz", 24_179, 70_278),
    ];
    for (rel, records, strings) in cases {
        let (db, ms) = parse_arz(&game, rel);
        assert_eq!(db.records.len(), records, "{rel} record count");
        assert_eq!(db.stats.string_count, strings, "{rel} string count");
        assert!(
            db.stats.errors.is_empty(),
            "{rel} parse errors: {:?}",
            &db.stats.errors[..db.stats.errors.len().min(3)]
        );
        // Keep a coarse release regression guard without making ordinary
        // debug test runs depend on machine speed or concurrent load.
        if !cfg!(debug_assertions) {
            assert!(ms < 2000, "{rel} release parse took {ms}ms");
        }
    }
}

#[test]
fn finds_game_content_records() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let (db, _) = parse_arz(&game, "database/database.arz");

    let items = db
        .records
        .iter()
        .filter(|r| r.path.contains("/items/"))
        .count();
    let affixes = db
        .records
        .iter()
        .filter(|r| r.path.contains("/lootaffixes/"))
        .count();
    let skills = db
        .records
        .iter()
        .filter(|r| r.path.contains("/skills/"))
        .count();
    let devotion = db
        .records
        .iter()
        .filter(|r| r.path.contains("/devotion/"))
        .count();

    assert!(items > 10_000, "items: {items}");
    assert!(affixes > 4_000, "affixes: {affixes}");
    assert!(skills > 5_000, "skills: {skills}");
    assert!(devotion > 100, "devotion: {devotion}");

    // Class skill trees: playerclass01 is the Soldier tree.
    let soldier = db
        .records
        .iter()
        .find(|r| r.path.contains("/playerclass01/") && r.type_name == "SkillBuff_Passive")
        .expect("Soldier passive record present");
    // Skills scale per level: stats are arrays indexed by skill level.
    let max_levels = soldier
        .fields
        .iter()
        .map(|f| f.values.len())
        .max()
        .expect("soldier record has fields");
    assert!(
        max_levels >= 20,
        "skill level arrays look wrong: {max_levels}"
    );

    // Every field value must reference resolved strings (no "<string N>" markers).
    for r in db.records.iter().take(2000) {
        for f in &r.fields {
            for v in &f.values {
                if let gd_data::record::FieldValue::Str(s) = v {
                    assert!(
                        !s.starts_with("<string"),
                        "unresolved string in {}: {s}",
                        r.path
                    );
                }
            }
        }
    }
}

#[test]
fn parses_localization_arcs() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let mut tag_lines = 0usize;
    for rel in [
        "resources/Text_EN.arc",
        "gdx1/resources/Text_EN.arc",
        "gdx2/resources/Text_EN.arc",
        "gdx3/resources/Text_EN.arc",
    ] {
        let raw = std::fs::read(game.join(rel)).unwrap();
        let archive = arc::parse_arc(&raw).unwrap();
        let mut tags = 0usize;
        for e in &archive.entries {
            if e.name.to_ascii_lowercase().ends_with(".txt") {
                tags += tags::parse_tags(&String::from_utf8_lossy(&e.data)).len();
            }
        }
        assert!(tags > 2_000, "{rel}: only {tags} tag lines");
        tag_lines += tags;
    }
    assert!(tag_lines > 15_000, "total tag lines {tag_lines}");
}

#[test]
fn parses_template_archive_with_unnamed_empty_entries() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let raw = std::fs::read(game.join("database/templates.arc")).unwrap();
    let archive = arc::parse_arc(&raw).unwrap();
    assert_eq!(archive.entries.len(), 818);
    assert!(archive.entries.iter().all(|entry| !entry.data.is_empty()));
    assert!(
        archive
            .entries
            .iter()
            .any(|entry| entry.name == "templatebase/skill_base.tpl")
    );
}
