//! Black-box on-disk store cache tests: run the real `gdmm` binary with a
//! pinned `GDMM_CACHE_DIR` and verify the cache file lifecycle.
//!
//! - A cold load parses and writes exactly one `store-*.bin` file.
//! - A warm load is served from the cache (stderr `cache hit`) and its
//!   report is byte-identical to the cold report (the `model built in`
//!   timing line aside).
//! - A corrupted (garbage or truncated) file falls back to a fresh parse
//!   without error, produces identical output, and is healed.
//! - `GDMM_NO_CACHE=1` bypasses the cache entirely: nothing is written.
//! - The locked archetype regression table is identical whether or not the
//!   store came from the cache.
//!
//! The store cache must not change any observable command output, so every
//! comparison here is byte-for-byte on stdout.
//!
//! Update robustness (build-pin): the cache lifecycle is build-agnostic
//! (keyed by the M1 data fingerprint), and the archetype sub-step is
//! governed by the build registry (`fixtures/registry.json`): an unpinned
//! installed build makes `gdmm archetypes` fail with the actionable
//! `gdmm fixtures repin` message instead of an assertion diff.
//!
//! Runs the real binary against the installed game data (same convention as
//! archetypes.rs); skipped with a note when the game is not installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// Run the binary with the cache pinned to `cache_dir` (both env vars are
/// set explicitly so a user's exported `GDMM_CACHE_DIR`/`GDMM_NO_CACHE`
/// cannot leak into the child).
fn run(cache_dir: &Path, no_cache: bool, args: &[&str]) -> Output {
    let game = game_dir().expect("game present (test skipped earlier otherwise)");
    let mut cmd = Command::new(bin());
    cmd.arg("--game-dir").arg(&game).args(args);
    cmd.env("GDMM_CACHE_DIR", cache_dir);
    cmd.env("GDMM_NO_CACHE", if no_cache { "1" } else { "0" });
    cmd.output().expect("gdmm runs")
}

/// Strip the nondeterministic `model built in Xs` line so cold and warm
/// reports can be compared byte-for-byte.
fn strip_timing(out: &str) -> String {
    out.lines()
        .filter(|line| !line.starts_with("model built in"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cache_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

#[test]
fn cache_file_is_served_healed_and_bypassable_live_data() {
    let Some(_game) = game_dir() else {
        eprintln!("SKIP: Grim Dawn not found under CrossOver");
        return;
    };
    let base = std::env::temp_dir().join(format!("gdmm-cache-bb-{}", std::process::id()));
    std::fs::remove_dir_all(&base).ok();

    // 1. Cold: the first load parses and writes exactly one cache file.
    let cache = base.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let t = std::time::Instant::now();
    let cold = run(&cache, false, &["dev", "coverage"]);
    let cold_secs = t.elapsed().as_secs_f64();
    assert!(
        cold.status.success(),
        "cold coverage failed:\n{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    assert!(
        String::from_utf8_lossy(&cold.stderr).contains("cache miss"),
        "the cold load must report a cache miss:\n{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    let files = cache_files(&cache);
    assert_eq!(
        files.len(),
        1,
        "the cold load must write exactly one cache file, got {files:?}"
    );
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("store-"),
        "unexpected cache file name {name}"
    );
    assert!(name.ends_with(".bin"), "unexpected cache file name {name}");
    let cold_stdout = strip_timing(&String::from_utf8_lossy(&cold.stdout));

    // 2. Warm: served from the cache with a byte-identical report.
    let t = std::time::Instant::now();
    let warm = run(&cache, false, &["dev", "coverage"]);
    let warm_secs = t.elapsed().as_secs_f64();
    assert!(
        warm.status.success(),
        "warm coverage failed:\n{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert!(
        String::from_utf8_lossy(&warm.stderr).contains("cache hit"),
        "the warm load must be served from the cache:\n{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert_eq!(
        strip_timing(&String::from_utf8_lossy(&warm.stdout)),
        cold_stdout,
        "the coverage report must not change when the store comes from the cache"
    );
    eprintln!("cache timing: coverage cold {cold_secs:.1}s vs warm {warm_secs:.1}s");

    // 3. Corruption (garbage bytes, then truncation, simulating an
    //    interrupted write): falls back to a fresh parse without error,
    //    produces identical output, and heals the file for the next load.
    for (label, corrupt) in [
        (
            "garbage",
            &(|p: &Path| std::fs::write(p, vec![0xAB; 4096]).unwrap()) as &dyn Fn(&Path),
        ),
        (
            "truncated",
            &(|p: &Path| {
                let bytes = std::fs::read(p).unwrap();
                std::fs::write(p, &bytes[..bytes.len() / 2]).unwrap();
            }) as &dyn Fn(&Path),
        ),
    ] {
        let file = files[0].clone();
        corrupt(&file);
        let out = run(&cache, false, &["dev", "coverage"]);
        assert!(
            out.status.success(),
            "{label} cache file must fall back to a fresh parse without error:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("cache miss"),
            "a {label} cache file must be a cache miss:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            strip_timing(&String::from_utf8_lossy(&out.stdout)),
            cold_stdout,
            "the {label} fallback must re-parse to the identical report"
        );
        let healed = run(&cache, false, &["dev", "coverage"]);
        assert!(
            String::from_utf8_lossy(&healed.stderr).contains("cache hit"),
            "the {label} fallback must heal the cache file"
        );
    }

    // 4. Bypass: GDMM_NO_CACHE=1 neither reads nor writes.
    let nocache = base.join("nocache");
    std::fs::create_dir_all(&nocache).unwrap();
    let out = run(&nocache, true, &["dev", "coverage"]);
    assert!(
        out.status.success(),
        "GDMM_NO_CACHE=1 coverage failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        strip_timing(&String::from_utf8_lossy(&out.stdout)),
        cold_stdout,
        "the GDMM_NO_CACHE=1 run must parse to the identical report"
    );
    assert_eq!(
        cache_files(&nocache).len(),
        0,
        "GDMM_NO_CACHE=1 must not write a cache file"
    );

    // 5. Archetypes: the locked regression table is identical when served
    //    from the cache.
    let arch = base.join("archetypes");
    std::fs::create_dir_all(&arch).unwrap();
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/archetypes");
    let fixtures_arg = fixtures.to_str().unwrap();
    let first = run(
        &arch,
        false,
        &["dev", "archetypes", "--fixtures", fixtures_arg],
    );
    assert!(
        first.status.success(),
        "archetypes run failed:\n{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_out = strip_timing(&String::from_utf8_lossy(&first.stdout));
    for row in [
        "aar",
        "dar",
        "dot",
        "grenado",
        "pet",
        "retaliation",
        "rotation",
        "shapeshift",
        "spam",
        "wps",
    ] {
        assert!(
            first_out.contains(&format!("{row:<14}")),
            "fixture {row} missing from the archetype table:\n{first_out}"
        );
    }
    let second = run(
        &arch,
        false,
        &["dev", "archetypes", "--fixtures", fixtures_arg],
    );
    assert!(
        second.status.success(),
        "warm archetypes run failed:\n{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("cache hit"),
        "the warm archetypes run must be served from the cache:\n{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        strip_timing(&String::from_utf8_lossy(&second.stdout)),
        first_out,
        "the archetype table must be identical when served from the cache"
    );

    std::fs::remove_dir_all(&base).ok();
}
