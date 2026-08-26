//! Archetype evaluator matrix: ten fixture builds, one per evaluation
//! path the optimizer must be correct on before exact search. Each fixture is
//! a legal build spec plus a locked reference capture; the `archetypes`
//! command evaluates every fixture and prints the regression table. A later
//! evaluator change that moves a row fails the regression test
//! (`tests/archetypes.rs`), because a perfect optimizer over an
//! archetype-wrong evaluator is unusable.
//!
//! Reference convention: rows anchored to an in-game capture (Grenado's
//! tooltip) carry the captured values; rows without a fresh capture carry the
//! data-driven expectation (the official combat-guide rule implemented by the
//! model) and explicitly record what awaits an in-game capture. No reference
//! is fabricated.
//!
//! Update robustness (build-pin): every fixture records the game build its
//! locked rows were evaluated against (`pinned_build`/`pinned_fingerprint`)
//! and keeps the per-build rows in `expected_by_build`. The build registry
//! (`fixtures/registry.json`, `gd_data::registry`) maps each pinned build id
//! to its data fingerprint and census counts. `run_archetypes` resolves the
//! installed build from the loaded data provenance; an installed build with
//! no registry entry (or a fingerprint mismatch) fails with the actionable
//! `gdmm fixtures repin` message, never with a confusing assertion diff. A
//! row marked `"status": "unresolved-on-<build>"` is a known model gap, not
//! a value: the harness reports it distinctly and the repin tool refuses to
//! touch it, so it can never be silently re-pinned to a fudged value.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use gd_evaluator::build::{Build, Evaluator};
use gd_model::charsheet::CharConfig;
use gd_model::damage::N_TYPES;
use gd_model::damage::TargetProfile;

use crate::{new_evaluator, parse_build_spec};

/// One main-skill evaluation of a fixture: the skill path plus an optional
/// static rotation of cooldown skills evaluated at their isolated rates
/// Full rotation scheduling is handled by the rotation scheduler.
#[derive(serde::Deserialize, Debug)]
pub struct FixtureEvaluation {
    pub label: String,
    pub main_skill: String,
    #[serde(default)]
    pub rotation: Vec<String>,
}

/// A fixture: a legal build spec, the evaluations over it, the assumptions
/// the row's DPS rests on, the locked expected values, and the reference
/// basis.
#[derive(serde::Deserialize, Debug)]
pub struct ArchetypeFixture {
    pub name: String,
    #[allow(dead_code)]
    pub title: String,
    #[allow(dead_code)]
    pub mechanics: Vec<String>,
    pub spec: serde_json::Value,
    pub evaluations: Vec<FixtureEvaluation>,
    #[serde(default)]
    pub assumptions: BTreeMap<String, serde_json::Value>,
    pub expected: BTreeMap<String, serde_json::Value>,
    /// Per-build locked rows (registry pattern): build id -> expected rows.
    /// `expected` is the copy for `pinned_build`; the harness verifies they
    /// agree, so a repin cannot drift them apart.
    #[serde(default)]
    pub expected_by_build: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// The game build the locked rows were evaluated against.
    #[serde(default)]
    pub pinned_build: Option<String>,
    /// The data fingerprint of that build.
    #[serde(default)]
    pub pinned_fingerprint: Option<String>,
    #[allow(dead_code)]
    pub reference: BTreeMap<String, String>,
    /// When set, the harness verifies the shapeshift form's sheet delta
    /// equals the form record's folded stats exactly.
    #[serde(default)]
    pub verify_form_sheet: bool,
}

impl ArchetypeFixture {
    /// The locked rows for a build: `expected_by_build[build]`, falling back
    /// to the bare `expected` block (fixtures pinned before the registry
    /// pattern). `expected` must agree with `expected_by_build[pinned_build]`
    /// when both exist.
    pub fn expected_for_build(&self, build: &str) -> Result<&BTreeMap<String, serde_json::Value>> {
        if let Some(by_build) = self.expected_by_build.get(build) {
            if self.pinned_build.as_deref() == Some(build) && by_build != &self.expected {
                bail!(
                    "fixture {}: expected does not match expected_by_build[{build}]; \
                     run `gdmm fixtures repin`",
                    self.name
                );
            }
            Ok(by_build)
        } else if self.pinned_build.as_deref() == Some(build) {
            Ok(&self.expected)
        } else {
            bail!(
                "fixture {}: no locked rows for build {build} (pinned: {}); \
                 run `gdmm fixtures repin`",
                self.name,
                self.pinned_build.as_deref().unwrap_or("<none>")
            )
        }
    }

    /// Whether a locked row carries the machine-readable unresolved marker
    /// (`"status": "unresolved-on-<build>"`): a known model gap that the
    /// repin tool must refuse to re-pin.
    pub fn row_is_unresolved(row: &serde_json::Value) -> bool {
        row.get("status")
            .and_then(|s| s.as_str())
            .is_some_and(|s| s.starts_with("unresolved"))
    }
}

/// One evaluated row of the regression table.
#[derive(Debug)]
pub struct FixtureRow {
    pub fixture: String,
    pub label: String,
    pub per_hit: f32,
    pub rate: f32,
    pub dot_dps: f32,
    pub pet_dps: f32,
    pub retal_dps: f32,
    pub dps: f32,
}

impl FixtureRow {
    fn new(fixture: &str, label: &str) -> Self {
        FixtureRow {
            fixture: fixture.to_string(),
            label: label.to_string(),
            per_hit: 0.0,
            rate: 0.0,
            dot_dps: 0.0,
            pet_dps: 0.0,
            retal_dps: 0.0,
            dps: 0.0,
        }
    }
}

fn assumption_f32(fixture: &ArchetypeFixture, name: &str, default: f32) -> f32 {
    fixture
        .assumptions
        .get(name)
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(default)
}

/// Evaluate one fixture evaluation (one main skill, optional static rotation)
/// and fold in the pet and retaliation terms the row locks.
fn evaluate_row(
    ev: &Evaluator,
    build: &Build,
    target: &TargetProfile,
    cfg: &CharConfig,
    fixture: &ArchetypeFixture,
    eval: &FixtureEvaluation,
) -> Result<FixtureRow> {
    let mut row = FixtureRow::new(&fixture.name, &eval.label);
    let mut dps = 0.0;
    let incoming = assumption_f32(fixture, "incoming_attacks_per_second", 1.0);
    let mut skills: Vec<&String> = vec![&eval.main_skill];
    skills.extend(eval.rotation.iter());

    let (folded, _, _) = gd_evaluator::build::fold_build_base(ev, build, cfg);

    // Ledger-attributable terms: the damage ledger of every
    // evaluation must reconcile with the full evaluator exactly; a nonzero
    // residual is an error, never a fudge factor.
    for skill_path in &skills {
        gd_evaluator::ledger::verify_against_evaluator(
            ev,
            build,
            skill_path,
            target,
            &[],
            true,
            cfg,
        )
        .map_err(|e| anyhow::anyhow!("{} [{}] ledger residual: {e}", fixture.name, eval.label))?;
    }

    for (i, skill_path) in skills.iter().enumerate() {
        let res = ev.evaluate_target(build, Some(skill_path), target, cfg);
        if i == 0 {
            row.per_hit = res.per_hit.iter().sum::<f32>();
            row.rate = res.rate;
        }
        row.dot_dps += res.dot_dps;
        row.pet_dps += res.pets.iter().map(|p| p.dps).sum::<f32>();
        dps += res.dps + res.pets.iter().map(|p| p.dps).sum::<f32>();
    }

    // Retaliation DPS at the fixture's assumed incoming attack rate: the
    // passive retaliation pools plus the on-hit retaliation attacks at their
    // activation chances.
    let mut scratch = Vec::new();
    let rr = ev.compute_rr(&folded, build, target.freeze_eligible);
    let retal = ev.compute_retaliation(&folded, build);
    let mut retal_dps = retal
        .iter()
        .zip(rr.stack.iter())
        .zip(rr.reduced.iter())
        .zip(rr.flat.iter())
        .zip(target.resists.iter())
        .map(|((((r, s), d), f), res)| {
            r * (1.0 - gd_model::damage::effective_resist(*res, *s, *d, *f))
        })
        .sum();
    retal_dps *= incoming;
    let context = gd_evaluator::build::DpsContext {
        target,
        include_set_bonuses: true,
    };
    for attack in ev.retaliation_attacks(&folded, &[], build, &[], &context, &mut scratch) {
        let mut hit = 0.0;
        for t in 0..N_TYPES {
            let resist = gd_model::damage::effective_resist(
                target.resists[t],
                rr.stack[t],
                rr.reduced[t],
                rr.flat[t],
            );
            hit += attack.hit[t] * (1.0 - resist);
        }
        retal_dps += hit * attack.chance * incoming;
    }
    row.retal_dps = retal_dps;
    row.dps = dps + retal_dps;
    Ok(row)
}

/// The shapeshift form-sheet verification: with the form toggled on, the
/// sheet must change exactly by the form record's folded stats.
fn verify_form_sheet(
    ev: &Evaluator,
    build: &Build,
    _target: &TargetProfile,
    cfg: &CharConfig,
    fixture: &ArchetypeFixture,
) -> Result<()> {
    let (base_off, _, _) = gd_evaluator::build::fold_build_base(ev, build, cfg);
    let mut base_on = base_off.clone();
    let form_level = ev.fold_form_stats(&mut base_on, build).ok_or_else(|| {
        anyhow::anyhow!("fixture {} has no allocated shapeshift form", fixture.name)
    })?;
    let form = ev
        .trees
        .iter()
        .flat_map(|t| &t.skills)
        .find(|s| {
            s.type_name == "Skill_Shapeshift"
                && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
        })
        .ok_or_else(|| anyhow::anyhow!("no form skill in fixture {}", fixture.name))?;
    let stats = ev.skill_at(form, form_level);
    let mut checked = 0usize;
    for &(i, v) in stats {
        if v.abs() < 1e-4 {
            continue;
        }
        let name = ev.vocab.name(i);
        if name == "skillManaCost" || name == "skillCooldownTime" {
            continue;
        }
        let delta = base_on[i as usize] - base_off[i as usize];
        if (delta - v).abs() > 1e-3 {
            bail!(
                "fixture {}: form stat {} delta {delta:.4} != form record {v:.4}",
                fixture.name,
                name
            );
        }
        checked += 1;
    }
    println!(
        "fixture {}: form sheet delta verified ({checked} form stats fold exactly)",
        fixture.name
    );
    Ok(())
}

/// Load a fixture spec file.
pub fn load_fixture(path: &Path) -> Result<ArchetypeFixture> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("reading fixture {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("bad fixture spec {}", path.display()))
}

/// Evaluate one fixture file into its rows (and run its verifications).
pub fn evaluate_fixture(game_dir: &Path, fixture: &ArchetypeFixture) -> Result<Vec<FixtureRow>> {
    evaluate_fixture_with_model(&mut crate::load_model(game_dir)?, fixture)
}

/// Evaluate one fixture into its rows against an already-loaded model.
/// Reuses the given model (vocab/trees grow monotonically with interned
/// names; a fixture's rows are computed before the next fixture mutates the
/// model, so the rows equal what a per-fixture fresh model would produce).
pub(crate) fn evaluate_fixture_with_model(
    model: &mut crate::LoadedModel,
    fixture: &ArchetypeFixture,
) -> Result<Vec<FixtureRow>> {
    let (mut build, _main, target, cfg) = parse_build_spec(
        &fixture.spec,
        &model.store,
        &mut model.vocab,
        &mut model.trees,
        &model.items,
        &model.devotions,
    )?;
    build.main_skill = None;
    let ev = new_evaluator(&model.trees, &model.items, &model.vocab, &model.devotions);
    if fixture.verify_form_sheet {
        verify_form_sheet(&ev, &build, &target, &cfg, fixture)?;
    }
    let mut rows = Vec::new();
    for eval in &fixture.evaluations {
        rows.push(evaluate_row(&ev, &build, &target, &cfg, fixture, eval)?);
    }
    Ok(rows)
}

/// Print the full regression table and check every locked value. Returns the
/// list of mismatched (fixture, label, field, expected, actual) entries.
///
/// The installed build is resolved from the loaded data provenance and must
/// be pinned in the build registry (`fixtures/registry.json`); an unpinned
/// build fails with the actionable `gdmm fixtures repin` message instead of
/// an assertion diff. The per-fixture locked rows come from the pinned
/// build's block (`expected_by_build`), and rows marked unresolved are
/// reported distinctly.
pub fn run_archetypes(game_dir: &Path, fixtures_dir: &Path) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    // The pinned-build resolution runs once: the registry entry for the
    // installed build, or the actionable re-pin message.
    let provenance = gd_model::store::load_store(game_dir)?.provenance;
    let registry_path = fixtures_dir
        .parent()
        .unwrap_or(fixtures_dir)
        .join(gd_data::registry::REGISTRY_FILE);
    let registry = gd_data::registry::Registry::load(&registry_path)
        .with_context(|| format!("build registry {}", registry_path.display()))?;
    let pinned = gd_data::registry::pinned_builds(&registry);
    let Some(entry) = registry.entry(&provenance.game_version) else {
        bail!(
            "{}",
            gd_data::registry::unpinned_message(
                &provenance.game_version,
                &provenance.fingerprint(),
                &registry_path,
                &pinned,
            )
        );
    };
    if entry.data_fingerprint != provenance.fingerprint() {
        bail!(
            "installed game build {} (data fingerprint {}) does not match the registry \
             fingerprint {}; the data changed under the same build id — \
             run `gdmm fixtures repin` to re-pin and review the diff",
            provenance.game_version,
            provenance.fingerprint(),
            entry.data_fingerprint,
        );
    }
    let installed_build = provenance.game_version.clone();
    println!(
        "pinned build: {installed_build} (data fingerprint {})",
        provenance.fingerprint()
    );
    println!(
        "{:<14} {:<22} {:>10} {:>8} {:>10} {:>10} {:>10} {:>12}",
        "fixture", "evaluation", "per_hit", "rate", "dot", "pet", "retal", "dps"
    );
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut rows: Vec<FixtureRow> = Vec::new();
    for file in &files {
        let fixture = load_fixture(file)?;
        match evaluate_fixture(game_dir, &fixture) {
            Ok(r) => rows.extend(r),
            Err(e) => problems.push(format!("{}: evaluation failed: {e}", fixture.name)),
        }
    }
    for row in &rows {
        println!(
            "{:<14} {:<22} {:>10.1} {:>8.3} {:>10.1} {:>10.1} {:>10.1} {:>12.1}",
            row.fixture,
            row.label,
            row.per_hit,
            row.rate,
            row.dot_dps,
            row.pet_dps,
            row.retal_dps,
            row.dps
        );
    }
    // Locked-value regression check per fixture against the pinned build.
    for file in &files {
        let fixture = load_fixture(file)?;
        if let Some(pinned_build) = fixture.pinned_build.as_deref()
            && pinned_build != installed_build
        {
            problems.push(format!(
                "{}: fixture pinned to build {pinned_build}, installed build is \
                 {installed_build}; run `gdmm fixtures repin`",
                fixture.name
            ));
            continue;
        }
        let expected = match fixture.expected_for_build(&installed_build) {
            Ok(e) => e,
            Err(e) => {
                problems.push(format!("{}: {e}", fixture.name));
                continue;
            }
        };
        for eval in &fixture.evaluations {
            let Some(exp) = expected.get(&eval.label) else {
                problems.push(format!(
                    "{}: no locked expected values for evaluation {}",
                    fixture.name, eval.label
                ));
                continue;
            };
            if ArchetypeFixture::row_is_unresolved(exp) {
                problems.push(format!(
                    "{} [{}]: row is marked unresolved-on-{installed_build} (model gap, not a \
                     value); it cannot be re-pinned and stays unverified",
                    fixture.name, eval.label
                ));
                continue;
            }
            let row = rows
                .iter()
                .find(|r| r.fixture == fixture.name && r.label == eval.label);
            let Some(row) = row else {
                problems.push(format!(
                    "{}: no row produced for evaluation {} (see evaluation errors above)",
                    fixture.name, eval.label
                ));
                continue;
            };
            for field in ["per_hit", "rate", "dot_dps", "pet_dps", "retal_dps", "dps"] {
                let Some(want) = exp.get(field).and_then(|v| v.as_f64()) else {
                    continue;
                };
                let got = match field {
                    "per_hit" => row.per_hit,
                    "rate" => row.rate,
                    "dot_dps" => row.dot_dps,
                    "pet_dps" => row.pet_dps,
                    "retal_dps" => row.retal_dps,
                    _ => row.dps,
                };
                let want = want as f32;
                if (got - want).abs() > 0.001 * want.abs().max(1.0) {
                    problems.push(format!(
                        "{} [{}] {}: expected {want:.3}, got {got:.3}",
                        fixture.name, eval.label, field
                    ));
                }
            }
        }
    }
    Ok(problems)
}

/// Build the fixture dir path: `<repo>/fixtures/archetypes` next to the
/// crate manifest.
pub fn fixtures_dir() -> Result<PathBuf> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = crate_dir
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| anyhow::anyhow!("cannot locate repo root"))?;
    Ok(repo.join("fixtures").join("archetypes"))
}
