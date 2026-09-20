//! confidence wiring: `gdmm explain` prints the confidence block
//! (absolute + baseline-relative + every approximate/unsupported
//! mechanism the report's proposed improvements depend on). The grant
//! unsupported grant flags (record, mechanic, expected relevance, reason)
//! surface as confidence components — no silently-zero headline mechanic.
//! Runs the real binary against the installed game data (same convention
//! as explain_honesty.rs); skipped with a note when the game is not
//! installed.

use std::path::{Path, PathBuf};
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

/// Run `gdmm build` (the full report printer: granted-skills rows with
/// their evaluated state) with or without --rotation.
fn build(game_dir: &Path, spec: &Path, rotation: bool) -> (bool, String) {
    let mut args = vec!["--game-dir", game_dir.to_str().unwrap(), "build"];
    if rotation {
        args.push("--rotation");
    }
    args.push(spec.to_str().unwrap());
    let out = Command::new(bin())
        .args(&args)
        .output()
        .expect("gdmm build runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    (out.status.success(), stdout)
}

fn explain(game_dir: &Path, spec: &Path, rotation: bool) -> (bool, String) {
    let mut args = vec!["--game-dir", game_dir.to_str().unwrap(), "explain"];
    if rotation {
        args.push("--rotation");
    }
    args.push(spec.to_str().unwrap());
    let out = Command::new(bin())
        .args(&args)
        .output()
        .expect("gdmm explain runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    (out.status.success(), stdout)
}

/// The five granted skills the reference build cannot evaluate: three
/// weapon-pool attacks under a non-WPS main and two when-hit procs. Every
/// one must surface in the confidence block with record, mechanic,
/// expected relevance, and reason.
const UNSUPPORTED_GRANTS: [&str; 5] = [
    "records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr",
    "records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr",
    "records/skills/itemskills/legendary/item_duelist.dbr",
    "records/skills/itemskills/legendary/item_lightningchain_01.dbr",
    "records/skills/itemskillsgdx1/legendary/stormfield.dbr",
];

/// The three granted skills the rotation evaluation binds (evaluated, so
/// they must NOT appear in the flagged list in rotation mode).
const EVALUATED_PROCS: [&str; 3] = [
    "records/skills/itemskills/item_lightningsphere.dbr",
    "records/skills/itemskills/relics/relic_pyroclasm.dbr",
    "records/skills/itemskillsgdx1/legendary/conjurecinderwind.dbr",
];

fn acceptance_spec() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/acceptance/sorcerer_ZP4m7YGZ.json")
}

#[test]
fn explain_prints_the_confidence_block_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let (ok, stdout) = explain(&game_dir, &acceptance_spec(), false);
    assert!(ok, "explain failed:\n{stdout}");
    assert!(stdout.contains("== confidence =="), "{stdout}");
    assert!(
        stdout.contains("confidence: absolute unsupported / relative unsupported"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "approximate/unsupported mechanisms (record | mechanic | expected relevance | reason):"
        ),
        "{stdout}"
    );
    // the blanket bonus-term approximation is gone (the stage is
    // implemented; the carrier classifies Modeled per source and no longer
    // flags). The Tempest sheet-exclusion stays an open capture.
    assert!(
        !stdout.contains("damage pool skill-side bonus term"),
        "the blanket bonus-term approximation must be gone:\n{stdout}"
    );
    let line = "records/skills/devotion/tier2_13e.dbr | damage pool: the game sheet excludes this star | headline";
    assert!(stdout.contains(line), "missing {line:?} in:\n{stdout}");
    assert!(stdout.contains("round-trip honesty:"));
    assert!(stdout.contains("all consistent"));
}

/// The imported-build acceptance: no headline-relevant item skill is silently
/// zero. Every unsupported grant flag surfaces as a confidence
/// component with its record, mechanic, expected relevance, and reason.
#[test]
fn owner_build_flags_every_unsupported_grant_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let (ok, stdout) = explain(&game_dir, &acceptance_spec(), false);
    assert!(ok, "explain failed:\n{stdout}");
    let confidence_section = &stdout[stdout.find("== confidence ==").unwrap()..];
    for record in UNSUPPORTED_GRANTS {
        assert!(
            confidence_section.contains(record),
            "unsupported grant {record} must surface in the confidence block:\n{confidence_section}"
        );
    }
}

/// Rotation mode schedules trigger streams, and the practical filler plan
/// distinguishes an executed zero from a missing WPS outcome. Positive
/// filler swings remain approximate; a missing plan or row remains
/// unsupported.
#[test]
fn rotation_explain_keeps_evaluated_procs_out_of_the_flagged_list_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let (ok, stdout) = explain(&game_dir, &acceptance_spec(), true);
    assert!(ok, "explain --rotation failed:\n{stdout}");
    let confidence_section = &stdout[stdout.find("== confidence ==").unwrap()..];
    let (build_ok, build_stdout) = build(&game_dir, &acceptance_spec(), true);
    assert!(build_ok, "build --rotation failed:\n{build_stdout}");
    let granted = &build_stdout[build_stdout.find("== granted skills ==").unwrap()..];
    for record in [
        "records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr",
        "records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr",
        "records/skills/itemskills/legendary/item_duelist.dbr",
    ] {
        let state = granted
            .lines()
            .skip_while(|line| !line.contains(record))
            .take(4)
            .find(|line| line.contains("state:"))
            .unwrap_or_else(|| panic!("{record} has no grant state:\n{granted}"));
        if state.contains("evaluated: trigger-stream DPS 0.0") {
            assert!(
                !confidence_section.contains(record),
                "a known-zero grant is not flagged unsupported:\n{confidence_section}"
            );
        } else if state.contains("approximate: trigger-stream DPS") {
            assert!(state.contains("cadence assumption"), "{state}");
            let confidence = confidence_section
                .lines()
                .find(|line| line.contains(record))
                .unwrap_or_else(|| {
                    panic!("positive filler WPS must surface as approximate:\n{confidence_section}")
                });
            assert!(confidence.contains("cadence assumption"), "{confidence}");
        } else {
            panic!("unexpected WPS grant state in practical rotation: {state}");
        }
    }
    for record in EVALUATED_PROCS {
        assert!(
            !confidence_section.contains(record),
            "evaluated proc {record} must not be flagged in rotation mode:\n{confidence_section}"
        );
    }
    // The when-hit procs are scheduled now: their numbers ride on the
    // documented encounter assumption, so they surface as APPROXIMATE,
    // never as silently validated nor as unsupported.
    for record in [
        "records/skills/itemskills/legendary/item_lightningchain_01.dbr",
        "records/skills/itemskillsgdx1/legendary/stormfield.dbr",
    ] {
        let row = confidence_section
            .lines()
            .find(|l| l.contains(record))
            .unwrap_or_else(|| {
                panic!(
                    "the when-hit proc {record} must carry its stream state:\n{confidence_section}"
                )
            });
        assert!(
            row.contains("rate assumption"),
            "when-hit proc {record} rides on the documented encounter assumption: {row}"
        );
        assert!(!row.contains("no modeled stream"), "{row}");
    }
    assert!(stdout.contains("all consistent"));
}

/// The imported-fixture acceptance gate: the stormfield
/// and Stormcage Chain Lightning rows print modeled/approximate numbers
/// instead of the old unsupported reasons, in both modes.
#[test]
fn owner_fixture_when_hit_procs_print_numbers_live_data() {
    let Some(game_dir) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    for rotation in [false, true] {
        let (ok, stdout) = build(&game_dir, &acceptance_spec(), rotation);
        assert!(ok, "build failed:\n{stdout}");
        let granted = &stdout[stdout.find("== granted skills ==").unwrap()..];
        assert!(
            !granted.contains("static evaluation does not schedule proc triggers"),
            "the blanket unsupported reason is gone:\n{granted}"
        );
        for record in [
            "records/skills/itemskillsgdx1/legendary/stormfield.dbr",
            "records/skills/itemskills/legendary/item_lightningchain_01.dbr",
        ] {
            assert!(
                granted.contains(record),
                "{record} must be reported (rotation={rotation}):\n{granted}"
            );
            // The row's own state line: approximate with a DPS number and
            // the encounter-assumption note.
            let state = granted
                .lines()
                .skip_while(|l| !l.contains(record))
                .take(4)
                .find(|l| l.contains("state:"))
                .unwrap_or_else(|| {
                    panic!("{record} has no state line (rotation={rotation}):\n{granted}")
                });
            assert!(
                state.contains("approximate") && state.contains("DPS"),
                "when-hit proc prints approximate DPS numbers (rotation={rotation}): {state}"
            );
            assert!(
                !state.contains("unsupported"),
                "no unsupported label may remain (rotation={rotation}): {state}"
            );
        }
    }
}
