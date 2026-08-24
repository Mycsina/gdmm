//! Live smoke test for the Wave 7 discovery funnel: two skeletons, tiny
//! evaluation budgets, full stage flow into a summary.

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

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_gd-cli")
}

#[test]
#[ignore = "long: promoted to the wave evidence run"]
fn funnel_full_matrix_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let out = std::env::temp_dir().join(format!("gdmm-funnel-full-{}", std::process::id()));
    let ok = Command::new(binary())
        .args([
            "dev",
            "funnel",
            "--seconds",
            "60",
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .expect("funnel runs");
    assert!(ok.success(), "full funnel failed");
    assert!(out.join("funnel.md").exists());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn funnel_smoke_two_skeletons_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let skel_out =
        std::env::temp_dir().join(format!("gdmm-funnel-skel-{}.json", std::process::id()));
    let generated = Command::new(binary())
        .args(["dev", "skeletons", "--out", skel_out.to_str().unwrap()])
        .status()
        .expect("skeletons runs");
    assert!(generated.success(), "skeleton generation failed");

    let out = std::env::temp_dir().join(format!("gdmm-funnel-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(binary())
        .args([
            "dev",
            "funnel",
            "--skeletons",
            skel_out.to_str().unwrap(),
            "--sweep-evals",
            "30000",
            "--survivor-evals",
            "30000",
            "--final-evals",
            "40000",
            "--top-survivors",
            "2",
            "--top-finalists",
            "2",
            "--limit",
            "0,1",
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .expect("funnel runs");
    assert!(run.success(), "funnel failed");

    let stage1 = std::fs::read_to_string(out.join("stage1/skeleton-0.json"))
        .expect("stage 1 checkpoint for skeleton 0");
    let cell: serde_json::Value = serde_json::from_str(&stage1).unwrap();
    assert_eq!(cell["pair"], serde_json::json!([1, 2]));
    assert!(cell["evals_used"].as_u64().unwrap() > 0);

    let md = std::fs::read_to_string(out.join("funnel.md")).unwrap();
    assert!(md.contains("Stage 4 finals"));
    assert!(md.contains("Stage 1 swept 2 skeletons."));

    std::fs::remove_file(&skel_out).ok();
    let _ = std::fs::remove_dir_all(&out);
}

/// Wave 7 F3/F4 live smoke: `gdmm discover --style channel --no-pets` with
/// tiny evaluation budgets composes generation, filters, and the funnel;
/// the summary carries only channel-style rows and renders confidence
/// labels.
#[test]
fn discover_smoke_channel_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let out = std::env::temp_dir().join(format!("gdmm-discover-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(binary())
        .args([
            "discover",
            "--style",
            "channel",
            "--no-pets",
            "--sweep-evals",
            "30000",
            "--survivor-evals",
            "30000",
            "--final-evals",
            "40000",
            "--top-survivors",
            "2",
            "--top-finalists",
            "2",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .expect("discover runs");
    assert!(
        run.status.success(),
        "discover failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );

    // The one plain-language match line on stdout, consistent with the
    // written candidate list.
    let stdout = String::from_utf8_lossy(&run.stdout);
    let line = stdout
        .lines()
        .find(|l| l.contains("matched") && l.contains("generated skeletons"))
        .expect("match-count line on stdout");

    let file: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(out.join("discovered-skeletons.json"))
            .expect("matched skeleton list"),
    )
    .unwrap();
    let skeletons = file["skeletons"].as_array().expect("skeletons array");
    assert!(!skeletons.is_empty(), "live channel skeletons exist");
    for s in skeletons {
        assert_eq!(s["playstyle"], serde_json::json!("channel"));
    }
    assert!(
        line.contains(&format!("matched {} of ", skeletons.len())),
        "match line {line:?} disagrees with the {n}-skeleton list",
        n = skeletons.len()
    );
    assert!(
        line.contains("style=channel"),
        "filter echo missing: {line:?}"
    );

    // funnel.md records the filters, and every confidence label it renders
    // is a known label (F4 visibility; robust to whatever the data holds).
    let md = std::fs::read_to_string(out.join("funnel.md")).unwrap();
    assert!(md.contains("## Stage 4 finals"));
    assert!(
        md.contains(&format!("Matched {} of ", skeletons.len())),
        "funnel.md preamble missing the match count"
    );
    const LABELS: [&str; 6] = [
        "capture-validated",
        "rule-validated",
        "modeled",
        "approximate",
        "unsupported",
        "",
    ];
    for label in stage4_confidence_cells(&md) {
        assert!(
            LABELS.contains(&label),
            "unexpected confidence label {label:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&out);
}

/// The last table cell of every Stage 4 finals row (the confidence).
fn stage4_confidence_cells(md: &str) -> Vec<&str> {
    let section = md
        .split("## Stage 4 finals")
        .nth(1)
        .expect("stage 4 section");
    let section = section.split("\n## ").next().unwrap();
    section
        .lines()
        .filter(|l| l.starts_with('|') && !l.contains("---") && !l.contains("| pair |"))
        .map(|l| l.rsplit('|').nth(1).unwrap_or("").trim())
        .collect()
}
