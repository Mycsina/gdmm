//! Integration tests against the real game data installed in the local
//! CrossOver bottle. Skipped (with a note) when the game is not installed.
//!
//! Exact counts are pinned per game build in the build registry
//! (`fixtures/registry.json`, see `gd_data::registry`): `parses_all_databases`
//! resolves the installed build from its provenance and compares against the
//! registry entry for that build. A game update that has not been re-pinned
//! fails with the registry's actionable message (run `gdmm fixtures repin`),
//! never with a confusing assertion diff, and never silently passes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gd_data::{arc, arz, provenance, registry, tags};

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

/// A full-profile run is the required live-data gate. Ordinary profiles keep
/// running without the local CrossOver install, but `--profile full` must not
/// report green when the real-data tests would all skip.
#[test]
fn full_profile_requires_grim_dawn_install_live_data() {
    if std::env::var_os("NEXTEST_PROFILE").as_deref() != Some(std::ffi::OsStr::new("full")) {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let expected = home.join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn/database/database.arz",
    );
    assert!(
        game_dir().is_some(),
        "the full live-data gate requires Grim Dawn at {}; install the CrossOver game data before running --profile full",
        expected.display()
    );
}

/// The build registry path: `<repo>/fixtures/registry.json`.
fn registry_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(registry::REGISTRY_FILE)
}

fn parse_arz(game: &std::path::Path, rel: &str) -> (arz::ArzDatabase, usize) {
    let t = std::time::Instant::now();
    let raw = std::fs::read(game.join(rel)).unwrap();
    let db = arz::parse_arz(&raw).unwrap();
    (db, t.elapsed().as_millis() as usize)
}

#[test]
fn parses_all_databases_live_data() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    // Resolve the installed build from its provenance and its registry
    // entry. An unpinned (or fingerprint-mismatched) build fails with the
    // actionable re-pin message instead of an assertion diff.
    let arz_files = [
        ("root", game.join("database/database.arz")),
        ("gdx1", game.join("gdx1/database/GDX1.arz")),
        ("gdx2", game.join("gdx2/database/GDX2.arz")),
        ("gdx3", game.join("gdx3/database/GDX3.arz")),
    ];
    let provenance = provenance::collect(
        &game,
        &arz_files,
        &[
            ("root", game.join("resources/Text_EN.arc")),
            ("gdx1", game.join("gdx1/resources/Text_EN.arc")),
            ("gdx2", game.join("gdx2/resources/Text_EN.arc")),
            ("gdx3", game.join("gdx3/resources/Text_EN.arc")),
        ],
    );
    let registry = registry::Registry::load(&registry_path())
        .unwrap_or_else(|e| panic!("build registry is part of the fixtures: {e}"));
    let entry = registry.entry(&provenance.game_version).unwrap_or_else(|| {
        let pinned = registry::pinned_builds(&registry);
        panic!(
            "{}",
            registry::unpinned_message(
                &provenance.game_version,
                &provenance.fingerprint(),
                &registry_path(),
                &pinned,
            )
        )
    });
    assert_eq!(
        entry.data_fingerprint,
        provenance.fingerprint(),
        "registry entry for {} carries fingerprint {} but the installed data is {}; \
         run `gdmm fixtures repin` to re-pin",
        provenance.game_version,
        entry.data_fingerprint,
        provenance.fingerprint()
    );
    for rel in [
        "database/database.arz",
        "gdx1/database/GDX1.arz",
        "gdx2/database/GDX2.arz",
        "gdx3/database/GDX3.arz",
    ] {
        let (db, ms) = parse_arz(&game, rel);
        let expected = entry.census.get(rel).unwrap_or_else(|| {
            panic!(
                "registry entry for {} pins no census for {rel}; run `gdmm fixtures repin`",
                provenance.game_version
            )
        });
        assert_eq!(db.records.len(), expected.records, "{rel} record count");
        assert_eq!(
            db.stats.string_count, expected.strings,
            "{rel} string count"
        );
        assert!(
            db.stats.errors.is_empty(),
            "{rel} parse errors: {:?}",
            &db.stats.errors[..db.stats.errors.len().min(3)]
        );
        // Keep a coarse release regression guard without making ordinary
        // debug test runs depend on machine speed or concurrent load.
        if !cfg!(debug_assertions) {
            assert!(ms < 8000, "{rel} release parse took {ms}ms");
        }
    }
}

#[test]
fn finds_game_content_records_live_data() {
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

/// The weapon speed tags VeryFast/VerySlow are reachable on many player
/// weapons. The `base_aps` factors are
/// validated per tag by sheet observation; this test pins the cheaper data
/// fact that every tag occurs in the equipped-weapon pool at all, so a
/// future evaluator change cannot dismiss either extreme tag as dead data.
/// Counts are reported, not pinned: the registry owns exact per-build pins.
#[test]
fn weapon_speed_tags_reach_player_weapons_live_data() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let known = [
        "tagAttackSpeedVerySlow",
        "tagAttackSpeedSlow",
        "tagAttackSpeedAverage",
        "tagAttackSpeedFast",
        "tagAttackSpeedVeryFast",
        "CharacterAttackSpeedVerySlow",
        "CharacterAttackSpeedSlow",
        "CharacterAttackSpeedAverage",
        "CharacterAttackSpeedFast",
        "CharacterAttackSpeedVeryFast",
    ];
    let raw = std::fs::read(game.join("database/database.arz")).unwrap();
    let db = gd_data::arz::parse_arz(&raw).unwrap();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut examples: HashMap<&str, String> = HashMap::new();
    for r in &db.records {
        if !r.path.contains("/gearweapons/") {
            continue;
        }
        let Some(f) = r
            .fields
            .iter()
            .find(|f| f.name == "characterBaseAttackSpeedTag")
        else {
            continue;
        };
        for v in &f.values {
            if let gd_data::record::FieldValue::Str(s) = v {
                assert!(
                    known.contains(&s.as_str()),
                    "unexpected weapon speed tag {s} on {}",
                    r.path
                );
                *counts.entry(s.as_str()).or_default() += 1;
                examples.entry(s.as_str()).or_insert_with(|| r.path.clone());
            }
        }
    }
    for tag in ["tagAttackSpeedVeryFast", "tagAttackSpeedVerySlow"] {
        let n = counts.get(tag).copied().unwrap_or(0);
        assert!(
            n > 100,
            "{tag} must stay populated on player weapons (got {n}); \
             if the game retired the tag, revisit damage::base_aps"
        );
        println!("{tag}: x{} e.g. {}", n, examples[tag]);
    }
}

#[test]
fn parses_localization_arcs_live_data() {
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
fn parses_template_archive_with_unnamed_empty_entries_live_data() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let raw = std::fs::read(game.join("database/templates.arc")).unwrap();
    let archive = arc::parse_arc(&raw).unwrap();
    assert!(archive.entries.iter().all(|entry| !entry.data.is_empty()));
    assert!(
        archive
            .entries
            .iter()
            .any(|entry| entry.name == "templatebase/skill_base.tpl")
    );
}

#[test]
fn pc_cast_animation_headers_yield_sane_durations_live_data() {
    let Some(game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    // The player animation definition record resolves the skill-named cast
    // animations ("FastThrow" etc.) to.anm files in Creatures.arc; the
    // header's frames/fps give the base duration. The record stores virtual
    // "creatures/pc/anm/..." paths while the archive indexes "pc/anm/...".
    let raw_arz = std::fs::read(game.join("database/database.arz")).unwrap();
    let db = arz::parse_arz(&raw_arz).unwrap();
    let anim_def = db
        .records
        .iter()
        .find(|r| r.path == "records/creatures/pc/anm_malepc.dbr")
        .expect("male PC animation definition present");

    let string = |name: &str| -> Option<&str> {
        anim_def
            .fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    gd_data::record::FieldValue::Str(s) if !s.is_empty() => Some(s.as_str()),
                    _ => None,
                })
            })
    };
    let float = |name: &str| -> f32 {
        anim_def
            .fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    gd_data::record::FieldValue::Float(x) => Some(*x),
                    gd_data::record::FieldValue::UInt(u) => Some(*u as f32),
                    _ => None,
                })
            })
            .unwrap_or(0.0)
    };

    let fast_throw_file = string("unarmedSpecialAnim4").expect("FastThrow anim file");
    let fast_throw_speed = float("unarmedSpecialAnimSpeed4");
    assert_eq!(string("unarmedSpecialAnimRef4"), Some("FastThrow"));
    assert!(fast_throw_speed > 0.0);

    let archive = arc::ArcIndex::open(&game.join("resources/Creatures.arc")).unwrap();
    let key = fast_throw_file
        .strip_prefix("creatures/")
        .unwrap_or(fast_throw_file);
    let data = archive.get(key).expect("FastThrow .anm in Creatures.arc");
    let header = gd_data::anm::parse_anm_header(&data).expect("FastThrow .anm header parses");
    // 19 frames @ 30 fps, played at speed 1.1 => ~0.5758s base cast time.
    assert_eq!(header.frames, 19);
    assert_eq!(header.fps, 30);
    let duration = header.duration_seconds() / fast_throw_speed;
    assert!((duration - 19.0 / 30.0 / 1.1).abs() < 1e-6, "{duration}");

    // Grenado's record names FastThrow as its cast animation.
    let grenado = db
        .records
        .iter()
        .find(|r| r.path == "records/skills/playerclass02/grenado1.dbr")
        .expect("grenado1 present");
    assert!(grenado.fields.iter().any(|f| {
        f.name == "skillSpecialAnimationName"
            && f.values
                .iter()
                .any(|v| *v == gd_data::record::FieldValue::Str("FastThrow".to_string()))
    }));
}
