//! End-to-end tests for `gdmm import-save` + the roll evaluation modes,
//! running the real binary against the checked-in save fixture and the
//! acceptance fixture. Skipped (with a note) when the game is not installed.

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

fn parse_spec_output(stdout: &str) -> serde_json::Value {
    let start = stdout.find('{').expect("spec JSON on stdout");
    serde_json::from_str(&stdout[start..]).expect("spec JSON parses")
}

#[test]
fn import_save_round_trips_the_fixture_into_a_buildable_spec_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "import-save",
        fixture("import/sorcerer_fixture.gdc").to_str().unwrap(),
    ]);
    let spec = parse_spec_output(&stdout);

    assert_eq!(spec["classes"], serde_json::json!([2, 5]));
    assert_eq!(spec["mastery"], serde_json::json!([50, 50]));
    // 450/170/402 final stats decode to 50/15/44 allocated points.
    assert_eq!(spec["attributes"], serde_json::json!([50, 15, 44]));
    let stars = spec["devotion_stars"].as_array().unwrap();
    assert_eq!(stars.len(), 55, "all selected devotion stars import");
    assert_eq!(spec["devotion_points_spent"], serde_json::json!(55));
    assert_eq!(
        spec["skills"]["records/skills/playerclass02/grenado1.dbr"],
        serde_json::json!(12)
    );
    assert_eq!(
        spec["skills"]["records/skills/playerclass05/passive01.dbr"],
        serde_json::json!(12)
    );
    // No default-skill entries leak into the spec.
    assert!(
        spec["skills"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with("records/skills/default/"))
    );

    let gear = spec["gear"].as_object().unwrap();
    for slot in [
        "Head",
        "Amulet",
        "Chest",
        "Legs",
        "Feet",
        "Hands",
        "Ring 1",
        "Ring 2",
        "Waist",
        "Shoulders",
        "Medal",
        "Relic",
        "Main Hand",
        "Off Hand",
    ] {
        assert!(gear.contains_key(slot), "slot {slot} imported");
    }
    assert_eq!(
        gear["Amulet"]["item"],
        serde_json::json!("records/items/gearaccessories/necklaces/a08_necklace02.dbr")
    );
    assert_eq!(
        gear["Amulet"]["prefix"],
        serde_json::json!("records/items/lootaffixes/prefix/b_ar020_je_f.dbr")
    );
    assert_eq!(
        gear["Main Hand"]["item"],
        serde_json::json!("records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr")
    );
    assert_eq!(
        gear["Relic"]["relic_bonus"],
        serde_json::json!("records/items/lootaffixes/completionrelics/ademo_18a.dbr")
    );
    // Per-item roll seeds support seed reconstruction.
    let rolls = spec["rolls"].as_object().unwrap();
    assert!(rolls.contains_key("Amulet"));
    assert!(rolls["Amulet"]["item_seed"].as_u64().unwrap() > 0);
    assert!(rolls["Main Hand"]["item_seed"].as_u64().unwrap() > 0);
    // Provenance is attached so the rolls are attributable to a data version.
    assert!(spec["source"]["data_fingerprint"].as_str().unwrap().len() == 64);
    assert!(!spec["source"]["game_version"].as_str().unwrap().is_empty());

    // The imported spec builds (validates) cleanly under the CLI.
    let tmp = std::env::temp_dir().join(format!("gdmm-import-{}.json", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(&spec).unwrap()).unwrap();
    let stdout = run(&["build", tmp.to_str().unwrap(), "--roll-mode", "nominal"]);
    assert!(
        stdout.contains("== character sheet =="),
        "imported spec evaluates"
    );
    assert!(stdout.contains("sheet_acceptance(primary resists capped after penalty): true"));
    std::fs::remove_file(&tmp).ok();
}

/// The current-format (inventory block v11, skills v8, play summary
/// v12) level-100 Sorcerer save imports into the same spec shape as the
/// v4-era fixture: gear with affixes, per-item seeds, reroll counters.
#[test]
fn import_save_parses_the_v11_fixture_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "import-save",
        fixture("import/sorcerer_v11_fixture.gdc").to_str().unwrap(),
    ]);
    let spec = parse_spec_output(&stdout);

    assert_eq!(spec["classes"], serde_json::json!([2, 5]));
    assert_eq!(spec["source"]["level"], serde_json::json!(100));
    let gear = spec["gear"].as_object().unwrap();
    for slot in [
        "Head",
        "Amulet",
        "Chest",
        "Legs",
        "Feet",
        "Hands",
        "Ring 1",
        "Ring 2",
        "Waist",
        "Shoulders",
        "Medal",
        "Relic",
        "Main Hand",
        "Off Hand",
    ] {
        assert!(gear.contains_key(slot), "slot {slot} imported");
    }
    assert_eq!(
        gear["Main Hand"]["item"],
        serde_json::json!("records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr")
    );
    let rolls = spec["rolls"].as_object().unwrap();
    assert!(rolls["Main Hand"]["item_seed"].as_u64().unwrap() > 0);
    assert!(rolls["Medal"]["component_seed"].as_u64().unwrap() > 0);
    // The v11 reroll counters ride along (the Sorcerer has rerolled one
    // item).
    let rerolled = rolls
        .values()
        .filter(|v| {
            v["seed_rerolls"].as_u64().unwrap_or(0) > 0
                || v["affix_rerolls"].as_u64().unwrap_or(0) > 0
        })
        .count();
    assert!(
        rerolled >= 1,
        "at least one v11 item carries reroll counters"
    );
}

#[test]
fn import_save_reads_v11_ascended_bytes_and_emits_dedicated_field_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let path = std::env::temp_dir().join(format!(
        "gdmm-v11-ascended-import-{}.gdc",
        std::process::id()
    ));
    std::fs::write(
        &path,
        gd_model::save::test_fixtures::encode_v11(0xA5C3_ED01),
    )
    .unwrap();
    let stdout = run(&["import-save", path.to_str().unwrap()]);
    let spec = parse_spec_output(&stdout);
    assert_eq!(
        spec["gear"]["Head"]["ascended"],
        serde_json::json!("UNRESOLVED:records/affixes/ascended/test.dbr")
    );
    assert_eq!(
        spec["gear"]["Main Hand"]["ascended"],
        serde_json::json!("UNRESOLVED:records/affixes/ascended/test.dbr")
    );
    std::fs::remove_file(path).ok();
}
