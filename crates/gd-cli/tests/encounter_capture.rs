//! Schema checks for the W5 encounter capture (M21e calibration input).
//!
//! Pure JSON validation: the capture file's required keys, the confidence
//! label (never promoted to "measured"), and the event-CSV preservation
//! status (complete after the orchestrator restored the owner transcription,
//! with the row count asserted so a truncation cannot pass silently). No
//! game data needed.

use std::path::PathBuf;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path)
}

fn read_json(path: &PathBuf) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {path:?}: {e}"))
}

#[test]
fn encounter_capture_schema_and_partial_csv_status() {
    let v = read_json(&fixture(
        "captures/sorcerer-lvl100/encounter-beronath-2026-08-12.json",
    ));
    assert_eq!(v["schema"], "gdmm-encounter-capture-v1");
    for key in [
        "character",
        "game_fingerprint",
        "game_version",
        "difficulty",
        "date",
        "confidence",
        "videos",
        "recovery_signatures",
        "events_file",
        "event_log_csv",
    ] {
        assert!(v.get(key).is_some(), "capture missing required key {key:?}");
    }
    assert!(
        v["confidence"].as_str().unwrap().contains("video-derived"),
        "confidence must stay video-derived, never measured"
    );
    let csv = &v["event_log_csv"];
    assert_eq!(csv["preservation"], "complete");
    let rows = csv["rows"].as_i64().unwrap();
    assert!(
        rows >= 90,
        "the restored event log must carry the full transcription"
    );
    assert!(
        csv["file"].as_str().is_some(),
        "the complete CSV must reference its file"
    );
    for fight in ["fight_1", "fight_2"] {
        assert!(v["videos"][fight]["player_max_hp_observed"].is_number());
    }
    let s = &v["summary_statistics_from_event_log"]["fight_1"]["lethal_cluster"];
    assert!(s["hp_before"].as_i64().unwrap() > s["hp_after"].as_i64().unwrap());
}

#[test]
fn scenario_row_schema_and_honest_confidence() {
    let v = read_json(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/scenarios/beronath-2026-08-12.json"),
    );
    assert_eq!(v["schema"], "gdmm-encounter-scenario-v1");
    assert_eq!(v["name"], "beronath-corruptor-of-asterkarn");
    assert!(
        v["confidence"].as_str().unwrap().contains("video-derived"),
        "scenario confidence must not be promoted to measured"
    );
    for key in [
        "game_fingerprint",
        "game_version",
        "difficulty",
        "source",
        "parameters",
        "observed",
        "m21e_integration_notes",
    ] {
        assert!(v.get(key).is_some(), "scenario row missing {key:?}");
    }
    assert!(v["parameters"]["burst_window_seconds"].as_f64().unwrap() <= 0.25);
}
