//! End-to-end tests for the M21a capture tooling: `gdmm compare-capture`,
//! `gdmm capture-rolls`, and `gdmm mechanics-matrix`. Skipped (with a note)
//! when the game is not installed.
//!
//! Update robustness (build-pin): the manifests pin the data fingerprint and
//! game version of the build the capture was taken against. A fingerprint
//! mismatch fails with the actionable `gdmm fixtures repin` message (the
//! build registry `fixtures/registry.json` governs every live-data fixture);
//! re-pinning the manifests is part of the deliberate `gdmm fixtures repin`
//! flow, whose diff is reviewed and committed.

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

fn run_status(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(bin())
        .args(args)
        .output()
        .expect("gd-cli runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run(args: &[&str]) -> String {
    let (ok, stdout, stderr) = run_status(args);
    assert!(
        ok,
        "gd-cli {:?} failed:\nstdout: {}\nstderr: {}",
        args, stdout, stderr
    );
    stdout
}

/// The fixture manifest points at the REAL v11 Sorcerer save; its
/// fingerprint is the M1 fingerprint of the loaded data, so this runs only
/// when the game is installed.
#[test]
fn compare_capture_renders_the_protocol_table_with_pending_game_values_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "compare-capture",
        fixture("captures/sorcerer-lvl100/manifest.json")
            .to_str()
            .unwrap(),
    ]);
    // The protocol's fixed rows render.
    for term in [
        "raw skill damage",
        "flat modifier pool",
        "percentage pool",
        "total-damage multiplier",
        "final tooltip minimum",
        "final tooltip maximum",
    ] {
        assert!(
            stdout.contains(term),
            "term {term:?} renders: {}",
            stdout.lines().take(120).collect::<Vec<_>>().join("\n")
        );
    }
    // The v11 save imported: the real Sorcerer's Grenado terms are present.
    assert!(stdout.contains("converted Physical -> Lightning"));
    assert!(stdout.contains("Lightning percentage pool"));
    // Game-derived is pending (the owner has not supplied values), never
    // inferred.
    assert!(
        stdout.contains("pending"),
        "unsupplied game-derived fields render pending"
    );
    // The save's base (naked, pre-gear) life/energy are labeled as such.
    assert!(stdout.contains("BASE, pre-gear"));
    // The ledger terms ("+ any ledger terms") render.
    assert!(stdout.contains("-- ledger terms --"));
    assert!(stdout.contains("item skill modifier"));
    // The JSON block is parseable and carries the fingerprint.
    let json_start = stdout.rfind("== capture JSON ==").expect("JSON section");
    let json = &stdout[json_start..];
    let value: serde_json::Value =
        serde_json::from_str(&json[json.find('{').expect("{ starts JSON")..])
            .expect("capture JSON parses");
    assert_eq!(
        value["schema"], "gdmm-capture-set-v1",
        "JSON is the capture-set schema"
    );
    let states = value["states"].as_array().unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0]["state"], "equipped");
    assert!(states[0]["terms"].as_array().unwrap().len() > 10);
    // Save base life/energy ride along as base quantities.
    assert!(states[0]["save_base_life"].is_number());
    assert!(states[0]["save_base_energy"].is_number());
}

/// Malformed manifests fail closed with a nonzero exit and a clear error:
/// unknown schema versions, missing state-discipline fields, a missing
/// main_skill, and a fingerprint mismatch are all rejected.
#[test]
fn compare_capture_rejects_malformed_manifests_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let base: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("captures/sorcerer-lvl100/manifest.json")).unwrap(),
    )
    .unwrap();

    let full_manifest = |mut m: serde_json::Value| -> serde_json::Value {
        for (key, value) in base.as_object().unwrap() {
            if !m.as_object().unwrap().contains_key(key) {
                m[key] = value.clone();
            }
        }
        m
    };
    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        (
            "unknown schema",
            full_manifest(serde_json::json!({"schema": "gdmm-capture-set-v2"})),
            "unknown manifest schema",
        ),
        (
            "missing toggles",
            {
                let mut m = base.clone();
                m["states"][0].as_object_mut().unwrap().remove("toggles");
                m
            },
            "toggles",
        ),
        (
            "missing form",
            {
                let mut m = base.clone();
                m["states"][0].as_object_mut().unwrap().remove("form");
                m
            },
            "form",
        ),
        (
            "missing main_skill",
            {
                let mut m = base.clone();
                m.as_object_mut().unwrap().remove("main_skill");
                m
            },
            "no main_skill",
        ),
        (
            "fingerprint mismatch",
            {
                let mut m = base.clone();
                m["game_fingerprint"] = serde_json::Value::from("b".repeat(64));
                m
            },
            "does not match the loaded data fingerprint",
        ),
    ];
    for (label, manifest, expected) in cases {
        let tmp =
            std::env::temp_dir().join(format!("gdmm-cmp-{}-{}.json", label, std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let (ok, stdout, stderr) = run_status(&["dev", "compare-capture", tmp.to_str().unwrap()]);
        assert!(!ok, "{label}: must fail");
        let both = format!("{stdout}\n{stderr}");
        assert!(
            both.contains(expected)
                || both
                    .to_ascii_lowercase()
                    .contains(&expected.to_ascii_lowercase()),
            "{label}: error mentions {expected:?}: {both}"
        );
        std::fs::remove_file(&tmp).ok();
    }
}

/// The roll-observation fixture transcribes three REAL rolls from the v11
/// Sorcerer's Amulet; capture-rolls attaches them to the corpus triples and
/// reports the shortfall (3 < 100) without inference.
#[test]
fn capture_rolls_ingests_observed_rolls_and_reports_insufficiency_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let stdout = run(&[
        "dev",
        "capture-rolls",
        fixture("captures/sorcerer-lvl100/manifest-rolls.json")
            .to_str()
            .unwrap(),
    ]);
    // The three observations attached to real corpus triples.
    assert!(stdout.contains("observed rolls: 3"));
    for stat in [
        "offensiveLightningModifier = 60",
        "characterDefensiveAbility = 38",
        "defensiveAether = 23",
    ] {
        assert!(stdout.contains(stat), "ingested {stat}: {stdout}");
    }
    // Below the 100-observation threshold: insufficiency, no inference.
    assert!(stdout.contains("insufficient — need 97 more observed rolls"));
    assert!(stdout.contains("no inference"));
}

/// An observation that matches no corpus triple fails the ingest; nothing
/// is dropped silently.
#[test]
fn capture_rolls_rejects_unmatched_observations_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let mut manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("captures/sorcerer-lvl100/manifest-rolls.json")).unwrap(),
    )
    .unwrap();
    // A stat that passes validation but matches no corpus triple (the real
    // Amulet has defensiveAether in [20, 24], not [1, 2]).
    manifest["rolls_observed"][2]["min"] = serde_json::Value::from(1.0);
    manifest["rolls_observed"][2]["max"] = serde_json::Value::from(2.0);
    manifest["rolls_observed"][2]["nominal"] = serde_json::Value::from(1.5);
    manifest["rolls_observed"][2]["observed"] = serde_json::Value::from(1.5);
    // The tmp manifest lives outside the fixture tree: pin the save path
    // absolutely so the state save still resolves.
    manifest["states"][0]["save_path"] = serde_json::Value::from(
        fixture("import/sorcerer_v11_fixture.gdc")
            .to_string_lossy()
            .into_owned(),
    );
    let tmp = std::env::temp_dir().join(format!("gdmm-rolls-{}.json", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let (ok, stdout, stderr) = run_status(&["dev", "capture-rolls", tmp.to_str().unwrap()]);
    assert!(!ok, "unmatched observation must fail");
    let both = format!("{stdout}\n{stderr}");
    assert!(
        both.contains("no observation is dropped silently"),
        "fail-closed message: {both}"
    );
    std::fs::remove_file(&tmp).ok();
}

/// The mechanics matrix regenerates with every capture cell "pending
/// capture" and the coverage-derived data-rule cells.
#[test]
fn mechanics_matrix_regenerates_the_document_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let out = std::env::temp_dir().join(format!("gdmm-matrix-{}.md", std::process::id()));
    let stdout = run(&["dev", "mechanics-matrix", "--output", out.to_str().unwrap()]);
    assert!(stdout.contains("mechanics matrix written to"));
    let doc = std::fs::read_to_string(&out).unwrap();
    assert!(doc.contains("# Mechanics / confidence matrix"));
    assert!(doc.contains("pending capture"));
    assert!(doc.contains("raw skill damage per level"));
    assert!(
        doc.contains("| mechanic | data rule | unit test | archetype fixture | in-game capture |")
    );
    assert!(doc.contains("unit test"));
    std::fs::remove_file(&out).ok();
}
