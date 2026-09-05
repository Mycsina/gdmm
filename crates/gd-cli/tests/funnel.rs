//! Live smoke test for the discovery funnel: two skeletons, tiny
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
#[ignore = "long-running full-matrix coverage"]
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

/// Live smoke: bare `gdmm discover --style channel --no-pets` with a bounded
/// portfolio budget. The test compiles the production route without running
/// live data in ordinary focused gates.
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
            "--evals",
            "2",
            "--allocator-diagnostic",
            "20",
            "--seconds",
            "1",
            "--portfolio-limit",
            "1",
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

    // The production route reports the selected portfolio and writes an
    // operation-owned manifest, not the historical funnel outputs.
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.lines().any(|line| {
        line.contains("discover portfolio filters") && line.contains("style=channel")
    }));
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(out.join("portfolio/manifest.json")).expect("portfolio manifest"),
    )
    .unwrap();
    assert_eq!(manifest["format"], "gdmm-m30-discover-portfolio-v1");
    assert_eq!(
        manifest["assumptions"]["reservation"]["redistribution"],
        false
    );
    assert!(
        manifest["starts"]
            .as_array()
            .is_some_and(|starts| !starts.is_empty())
    );

    let _ = std::fs::remove_dir_all(&out);
}
