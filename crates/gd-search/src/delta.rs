//! Baseline-relative actionable build deltas.
//!
//! This module joins existing build distance, archive metrics, and confidence
//! data. It does not run a second evaluator or a full ablation for each result.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use gd_evaluator::build::{BuildResult, Evaluator};
use gd_evaluator::confidence::{
    ComponentConfidence, Confidence, ConfidenceReport, build_confidence_components,
    relative_components_for_delta,
};
use gd_model::build_policy::ChangeCounts;
use gd_model::build_spec::Build;
use gd_model::execution::ExecutionProfile;
use gd_rotation::RotationConfig;
use serde::{Deserialize, Serialize};

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
static REPORT_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
pub(crate) fn note_report_created() {
    #[cfg(test)]
    REPORT_COUNT.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn test_report_count() -> usize {
    REPORT_COUNT.load(Ordering::Relaxed)
}

use crate::archive::{ArchivePoint, Dimension};

/// One structural change. `path` is stable and suitable for text and JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralChange {
    pub path: String,
    pub current: String,
    pub candidate: String,
}

/// Structural changes grouped by the product's build subsystems.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StructuralDelta {
    pub skills: Vec<StructuralChange>,
    pub devotions: Vec<StructuralChange>,
    pub gear_base: Vec<StructuralChange>,
    pub gear_affixes: Vec<StructuralChange>,
    pub components: Vec<StructuralChange>,
    pub augments: Vec<StructuralChange>,
    pub attributes: Vec<StructuralChange>,
    pub rotation: RotationDelta,
}

/// A compact, explicit view of an execution configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RotationConfigView {
    pub duration_seconds: f64,
    pub max_actions_per_minute: Option<f32>,
    pub movement_uptime_loss: f32,
    pub movement_pause_seconds: f32,
    pub priority: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_profile: Option<ExecutionProfile>,
}

impl From<&RotationConfig> for RotationConfigView {
    fn from(config: &RotationConfig) -> Self {
        Self {
            duration_seconds: config.duration_seconds,
            max_actions_per_minute: config.max_actions_per_minute,
            movement_uptime_loss: config.movement_uptime_loss,
            movement_pause_seconds: config.movement_pause_seconds,
            priority: config.priority.clone(),
            execution_profile: config.execution_profile.clone(),
        }
    }
}

/// Rotation changes accept explicit configurations so callers can compare
/// different execution profiles. Both improve modes pass the same static input.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RotationDelta {
    pub changed: bool,
    pub current_config: Option<RotationConfigView>,
    pub candidate_config: Option<RotationConfigView>,
    pub button_skills: Vec<StructuralChange>,
}

/// One metric comparison. `None` means that the current evaluator does not
/// produce that metric for this execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricDelta {
    pub current: Option<f32>,
    pub candidate: Option<f32>,
    pub delta: Option<f32>,
    pub higher_is_better: bool,
}

impl MetricDelta {
    fn measured(current: f32, candidate: f32, higher_is_better: bool) -> Self {
        Self {
            current: Some(current),
            candidate: Some(candidate),
            delta: Some(candidate - current),
            higher_is_better,
        }
    }

    fn unavailable(higher_is_better: bool) -> Self {
        Self {
            current: None,
            candidate: None,
            delta: None,
            higher_is_better,
        }
    }
}

/// All metric comparisons. Minimized dimensions keep their raw candidate
/// minus current sign and expose the direction separately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricDeltas {
    pub dps: MetricDelta,
    pub practical_dps: MetricDelta,
    pub clear: MetricDelta,
    pub survival: MetricDelta,
    pub burst: MetricDelta,
    pub energy: MetricDelta,
    pub buttons: MetricDelta,
    pub apm: MetricDelta,
    pub farm_burden: MetricDelta,
    pub practical_dps_note: String,
}

/// Practical DPS measured after a search.  The search result and rotation
/// remain the structural and confidence context; this pair is only the
/// optional post-search practical metric.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PracticalDpsPair {
    pub current: f32,
    pub candidate: f32,
}

/// The existing baseline-distance vector. No invented scalar total is
/// included because the vector defines components, not preference weights.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeCost {
    pub vector: ChangeCounts,
    pub total: Option<u32>,
    pub note: String,
}

/// One confidence flag from either side of the comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfidenceFlag {
    pub side: String,
    pub record: String,
    pub mechanic: String,
    pub relevance: String,
    pub confidence: String,
    pub reason: String,
}

/// Confidence for the candidate and for the baseline-relative claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfidenceDelta {
    pub absolute: String,
    pub baseline_absolute: String,
    pub relative: String,
    pub flags: Vec<ConfidenceFlag>,
    pub baseline_verdicts: Vec<String>,
    pub candidate_verdicts: Vec<String>,
    pub relative_verdicts: Vec<String>,
}

/// A link to the existing causal explain path. The compact report does not
/// run ablation for every candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainLink {
    pub command: String,
    pub note: String,
}

/// Reusable report for one current-to-candidate comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionableDelta {
    pub current_hash: String,
    pub candidate_hash: String,
    pub structural: StructuralDelta,
    pub metrics: MetricDeltas,
    pub change_cost: ChangeCost,
    pub confidence: ConfidenceDelta,
    pub explain: ExplainLink,
}

impl ActionableDelta {
    /// Build a report from two already-scored states.
    ///
    /// The archive points provide the hot metrics. The results provide the
    /// confidence inputs. The evaluator is used only for existing distance counts
    /// and the existing confidence classifier.
    #[allow(clippy::too_many_arguments)]
    pub fn from_evaluated(
        ev: &Evaluator<'_>,
        current: &Build,
        current_result: &BuildResult,
        current_point: ArchivePoint,
        candidate: &Build,
        candidate_result: &BuildResult,
        candidate_point: ArchivePoint,
        current_rotation: Option<&RotationConfig>,
        candidate_rotation: Option<&RotationConfig>,
        current_main_skill: Option<&str>,
        candidate_main_skill: Option<&str>,
    ) -> Self {
        Self::from_evaluated_with_practical(
            ev,
            current,
            current_result,
            current_point,
            candidate,
            candidate_result,
            candidate_point,
            current_rotation,
            candidate_rotation,
            current_main_skill,
            candidate_main_skill,
            None,
        )
    }

    /// Build a report with an optional practical metric measured separately
    /// from the search's actual result and rotation context.
    #[allow(clippy::too_many_arguments)]
    pub fn from_evaluated_with_practical(
        ev: &Evaluator<'_>,
        current: &Build,
        current_result: &BuildResult,
        current_point: ArchivePoint,
        candidate: &Build,
        candidate_result: &BuildResult,
        candidate_point: ArchivePoint,
        current_rotation: Option<&RotationConfig>,
        candidate_rotation: Option<&RotationConfig>,
        current_main_skill: Option<&str>,
        candidate_main_skill: Option<&str>,
        practical: Option<PracticalDpsPair>,
    ) -> Self {
        note_report_created();
        let structural = structural_delta(
            current,
            candidate,
            ev.trees,
            current_rotation,
            candidate_rotation,
        );
        let change_cost = ChangeCost {
            vector: ChangeCounts::between(current, candidate, ev.trees, ev.constellations),
            total: None,
            note: "B3 defines the vector only; no weighted total is reported".to_string(),
        };
        let current_components =
            build_confidence_components(ev, current, current_main_skill, current_result);
        let candidate_components =
            build_confidence_components(ev, candidate, candidate_main_skill, candidate_result);
        let confidence = confidence_delta(&current_components, &candidate_components);
        let candidate_hash = format!("{:016x}", ev.build_hash(candidate));
        Self {
            current_hash: format!("{:016x}", ev.build_hash(current)),
            candidate_hash: candidate_hash.clone(),
            structural,
            metrics: metric_deltas_with_practical(
                current_point,
                candidate_point,
                practical,
            ),
            change_cost,
            confidence,
            explain: ExplainLink {
                command: format!(
                    "candidate {candidate_hash}; save first, then run: gdmm explain <saved-path>"
                ),
                note: "Save this candidate first. Then run gdmm explain <saved-path> for causal DPS details. The compact survival, energy, and farm values are comparisons, not causal explanations.".to_string(),
            },
        }
    }

    /// Replace the save-first hint with a runnable command for a saved
    /// candidate. The build semantics remain unchanged.
    pub fn set_saved_explain_path(&mut self, path: &Path) {
        let display = path.display().to_string();
        let quoted = if display.chars().any(char::is_whitespace) {
            format!("'{}'", display.replace('\'', "'\\''"))
        } else {
            display
        };
        self.explain.command = format!("gdmm explain {quoted}");
        self.explain.note =
            "This command explains the selected candidate saved at this path.".to_string();
    }

    /// Render the same fields that the JSON export carries.
    pub fn render_text(&self) -> String {
        let mut out = format!(
            "Current {} -> Candidate {}\n",
            self.current_hash, self.candidate_hash
        );
        render_changes(&mut out, "skills", &self.structural.skills);
        render_changes(&mut out, "devotions", &self.structural.devotions);
        render_changes(&mut out, "gear base", &self.structural.gear_base);
        render_changes(&mut out, "gear affixes", &self.structural.gear_affixes);
        render_changes(&mut out, "components", &self.structural.components);
        render_changes(&mut out, "augments", &self.structural.augments);
        render_changes(&mut out, "attributes", &self.structural.attributes);
        out.push_str(&format!(
            "  rotation changed: {}\n",
            self.structural.rotation.changed
        ));
        render_changes(
            &mut out,
            "rotation button skills",
            &self.structural.rotation.button_skills,
        );
        out.push_str(&format!(
            "  rotation configs: {:?} -> {:?}\n",
            self.structural.rotation.current_config, self.structural.rotation.candidate_config
        ));
        render_metric(&mut out, "DPS", self.metrics.dps);
        render_metric(&mut out, "practical DPS", self.metrics.practical_dps);
        render_metric(&mut out, "clear", self.metrics.clear);
        render_metric(&mut out, "survival", self.metrics.survival);
        render_metric(&mut out, "burst", self.metrics.burst);
        render_metric(&mut out, "energy", self.metrics.energy);
        render_metric(&mut out, "buttons", self.metrics.buttons);
        render_metric(&mut out, "APM", self.metrics.apm);
        render_metric(&mut out, "farm burden", self.metrics.farm_burden);
        out.push_str(&format!(
            "  practical DPS note: {}\n",
            self.metrics.practical_dps_note
        ));
        out.push_str(&format!(
            "  change cost vector: {:?}\n  change cost total: none ({})\n",
            self.change_cost.vector, self.change_cost.note
        ));
        out.push_str(&format!(
            "  confidence: absolute {} / baseline {} / relative {}\n",
            self.confidence.absolute, self.confidence.baseline_absolute, self.confidence.relative
        ));
        for (side, verdicts) in [
            ("baseline", &self.confidence.baseline_verdicts),
            ("candidate", &self.confidence.candidate_verdicts),
            ("relative", &self.confidence.relative_verdicts),
        ] {
            for verdict in verdicts {
                out.push_str(&format!("  {side} confidence verdict: {verdict}\n"));
            }
        }
        for flag in &self.confidence.flags {
            out.push_str(&format!(
                "  {} confidence {}: {} | {} | {} | {}\n",
                flag.side, flag.confidence, flag.record, flag.mechanic, flag.relevance, flag.reason
            ));
        }
        out.push_str(&format!("  explain: {}\n", self.explain.command));
        out
    }
}

#[cfg(test)]
fn metric_deltas(current: ArchivePoint, candidate: ArchivePoint) -> MetricDeltas {
    metric_deltas_with_practical(current, candidate, None)
}

fn metric_deltas_with_practical(
    current: ArchivePoint,
    candidate: ArchivePoint,
    practical: Option<PracticalDpsPair>,
) -> MetricDeltas {
    let metric = |dim: Dimension, higher: bool| {
        MetricDelta::measured(current.value(dim), candidate.value(dim), higher)
    };
    let practical_dps = match practical {
        Some(PracticalDpsPair { current, candidate }) => {
            MetricDelta::measured(current, candidate, true)
        }
        _ => MetricDelta::unavailable(true),
    };
    let practical_dps_note = if practical_dps.delta.is_some() {
        "measured with the practical execution profile".to_string()
    } else {
        "unavailable: no post-search practical DPS pair was provided".to_string()
    };
    MetricDeltas {
        dps: metric(Dimension::Dps, true),
        practical_dps,
        clear: metric(Dimension::Clear, true),
        survival: metric(Dimension::Survival, true),
        burst: metric(Dimension::Burst, true),
        energy: metric(Dimension::Energy, true),
        buttons: metric(Dimension::Buttons, false),
        apm: metric(Dimension::Apm, false),
        farm_burden: metric(Dimension::Farm, false),
        practical_dps_note,
    }
}

fn confidence_delta(
    current: &[ComponentConfidence],
    candidate: &[ComponentConfidence],
) -> ConfidenceDelta {
    let baseline_report = ConfidenceReport::new(current.to_vec());
    let candidate_report = ConfidenceReport::new(candidate.to_vec());
    let relative_components = relative_components_for_delta(current, candidate);
    let relative_report = ConfidenceReport::new(relative_components.clone());
    let absolute = candidate_report.absolute().label().to_string();
    let baseline_absolute = baseline_report.absolute().label().to_string();
    let relative =
        if relative_components.is_empty() && (!current.is_empty() || !candidate.is_empty()) {
            Confidence::CaptureValidated.label().to_string()
        } else {
            relative_report.relative().label().to_string()
        };
    let mut flags = Vec::new();
    for (side, components) in [("current", current), ("candidate", candidate)] {
        for component in components.iter().filter(|c| c.confidence.is_flagged()) {
            flags.push(confidence_flag(side, component));
        }
    }
    flags.sort_by(|a, b| {
        (&a.side, &a.record, &a.mechanic, &a.confidence).cmp(&(
            &b.side,
            &b.record,
            &b.mechanic,
            &b.confidence,
        ))
    });
    ConfidenceDelta {
        absolute,
        baseline_absolute,
        relative,
        flags,
        baseline_verdicts: baseline_report.policy_flags(),
        candidate_verdicts: candidate_report.policy_flags(),
        relative_verdicts: if relative_components.is_empty()
            && (!current.is_empty() || !candidate.is_empty())
        {
            Vec::new()
        } else {
            relative_report.policy_flags()
        },
    }
}

fn confidence_flag(side: &str, component: &ComponentConfidence) -> ConfidenceFlag {
    ConfidenceFlag {
        side: side.to_string(),
        record: component.record.clone(),
        mechanic: component.mechanic.clone(),
        relevance: component.relevance.label().to_string(),
        confidence: component.confidence.label().to_string(),
        reason: component.reason.clone(),
    }
}

fn structural_delta(
    current: &Build,
    candidate: &Build,
    trees: &[gd_model::skills::ClassTree],
    current_rotation: Option<&RotationConfig>,
    candidate_rotation: Option<&RotationConfig>,
) -> StructuralDelta {
    let mut skills = Vec::new();
    add_value(
        &mut skills,
        "mastery[0]",
        current.mastery[0],
        candidate.mastery[0],
    );
    add_value(
        &mut skills,
        "mastery[1]",
        current.mastery[1],
        candidate.mastery[1],
    );
    add_option(
        &mut skills,
        "main_skill",
        &current.main_skill,
        &candidate.main_skill,
    );
    add_string_map(
        &mut skills,
        "skill",
        &current.skills.points,
        &candidate.skills.points,
    );

    let mut devotions = Vec::new();
    add_value(
        &mut devotions,
        "points_spent",
        current.devotions.points_spent,
        candidate.devotions.points_spent,
    );
    add_set(
        &mut devotions,
        "constellation",
        &current.devotions.constellations,
        &candidate.devotions.constellations,
    );
    add_set(
        &mut devotions,
        "star",
        &current.devotions.stars,
        &candidate.devotions.stars,
    );

    let mut gear_base = Vec::new();
    add_map(
        &mut gear_base,
        "slot",
        &current.gear.items,
        &candidate.gear.items,
    );
    add_option(
        &mut gear_base,
        "relic_bonus",
        &current.gear.relic_bonus,
        &candidate.gear.relic_bonus,
    );

    let mut gear_affixes = Vec::new();
    add_map(
        &mut gear_affixes,
        "prefix",
        &current.gear.prefix,
        &candidate.gear.prefix,
    );
    add_map(
        &mut gear_affixes,
        "suffix",
        &current.gear.suffix,
        &candidate.gear.suffix,
    );
    add_map(
        &mut gear_affixes,
        "ascended",
        &current.gear.ascended,
        &candidate.gear.ascended,
    );

    let mut components = Vec::new();
    add_map(
        &mut components,
        "slot",
        &current.gear.component,
        &candidate.gear.component,
    );
    let mut augments = Vec::new();
    add_map(
        &mut augments,
        "slot",
        &current.gear.augment,
        &candidate.gear.augment,
    );
    let mut attributes = Vec::new();
    for (name, before, after) in [
        ("physique", current.attributes[0], candidate.attributes[0]),
        ("cunning", current.attributes[1], candidate.attributes[1]),
        ("spirit", current.attributes[2], candidate.attributes[2]),
    ] {
        add_value(&mut attributes, name, before, after);
    }

    let current_buttons = button_paths(current, trees);
    let candidate_buttons = button_paths(candidate, trees);
    let mut button_skills = Vec::new();
    add_set(
        &mut button_skills,
        "button",
        &current_buttons,
        &candidate_buttons,
    );
    let current_config = current_rotation.map(RotationConfigView::from);
    let candidate_config = candidate_rotation.map(RotationConfigView::from);
    let rotation = RotationDelta {
        changed: current_config != candidate_config,
        current_config,
        candidate_config,
        button_skills,
    };
    StructuralDelta {
        skills,
        devotions,
        gear_base,
        gear_affixes,
        components,
        augments,
        attributes,
        rotation,
    }
}

fn button_paths(build: &Build, trees: &[gd_model::skills::ClassTree]) -> Vec<String> {
    let mut paths: Vec<_> = trees
        .iter()
        .flat_map(|tree| tree.skills.iter())
        .filter(|skill| {
            build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
                && gd_model::skills::button_class(skill).is_button()
        })
        .map(|skill| skill.path.clone())
        .collect();
    paths.sort();
    paths
}

fn add_value<T: std::fmt::Display + PartialEq>(
    out: &mut Vec<StructuralChange>,
    path: &str,
    current: T,
    candidate: T,
) {
    if current != candidate {
        out.push(StructuralChange {
            path: path.to_string(),
            current: current.to_string(),
            candidate: candidate.to_string(),
        });
    }
}

fn add_option<T: std::fmt::Display + PartialEq>(
    out: &mut Vec<StructuralChange>,
    path: &str,
    current: &Option<T>,
    candidate: &Option<T>,
) {
    if current != candidate {
        out.push(StructuralChange {
            path: path.to_string(),
            current: current
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "none".to_string()),
            candidate: candidate
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "none".to_string()),
        });
    }
}

fn add_map<V: std::fmt::Display + PartialEq>(
    out: &mut Vec<StructuralChange>,
    prefix: &str,
    current: &HashMap<gd_model::items::Slot, V>,
    candidate: &HashMap<gd_model::items::Slot, V>,
) {
    let slots: BTreeSet<_> = current.keys().chain(candidate.keys()).copied().collect();
    for slot in slots {
        let before = current
            .get(&slot)
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".to_string());
        let after = candidate
            .get(&slot)
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".to_string());
        if before != after {
            out.push(StructuralChange {
                path: format!("{prefix}.{}", slot.name()),
                current: before,
                candidate: after,
            });
        }
    }
}

fn add_string_map<V: std::fmt::Display + PartialEq>(
    out: &mut Vec<StructuralChange>,
    prefix: &str,
    current: &HashMap<String, V>,
    candidate: &HashMap<String, V>,
) {
    let keys: BTreeSet<_> = current.keys().chain(candidate.keys()).collect();
    for key in keys {
        let before = current
            .get(key)
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".to_string());
        let after = candidate
            .get(key)
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".to_string());
        if before != after {
            out.push(StructuralChange {
                path: format!("{prefix}.{key}"),
                current: before,
                candidate: after,
            });
        }
    }
}

fn add_set(
    out: &mut Vec<StructuralChange>,
    prefix: &str,
    current: &[String],
    candidate: &[String],
) {
    let before: BTreeSet<_> = current.iter().map(String::as_str).collect();
    let after: BTreeSet<_> = candidate.iter().map(String::as_str).collect();
    for item in before.union(&after) {
        let in_current = before.contains(item);
        let in_candidate = after.contains(item);
        if in_current != in_candidate {
            out.push(StructuralChange {
                path: format!("{prefix}.{item}"),
                current: in_current.to_string(),
                candidate: in_candidate.to_string(),
            });
        }
    }
}

fn render_changes(out: &mut String, name: &str, changes: &[StructuralChange]) {
    if changes.is_empty() {
        out.push_str(&format!("  {name}: unchanged\n"));
        return;
    }
    out.push_str(&format!("  {name}:\n"));
    for change in changes {
        out.push_str(&format!(
            "    {}: {} -> {}\n",
            change.path, change.current, change.candidate
        ));
    }
}

fn render_metric(out: &mut String, name: &str, metric: MetricDelta) {
    match (metric.current, metric.candidate, metric.delta) {
        (Some(current), Some(candidate), Some(delta)) => out.push_str(&format!(
            "  {name}: {current:.3} -> {candidate:.3} ({delta:+.3}; {})\n",
            if metric.higher_is_better {
                "higher is better"
            } else {
                "lower is better"
            }
        )),
        _ => out.push_str(&format!("  {name}: unavailable\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_evaluator::confidence::Confidence;

    #[test]
    fn metric_signs_keep_minimized_dimensions_explicit() {
        let current = ArchivePoint::new([10.0, 2.0, 4.0, 2.0, 0.5, 2.0, 20.0, 1.0]);
        let candidate = ArchivePoint::new([12.0, 3.0, 5.0, 3.0, -0.4, 3.0, 18.0, 0.8]);
        let metrics = metric_deltas(current, candidate);
        assert_eq!(metrics.dps.delta, Some(2.0));
        assert_eq!(metrics.clear.delta, Some(1.0));
        assert!(metrics.clear.higher_is_better);
        assert_eq!(metrics.survival.delta, Some(1.0));
        assert!(metrics.survival.higher_is_better);
        assert_eq!(metrics.burst.delta, Some(1.0));
        assert!(metrics.burst.higher_is_better);
        assert!((metrics.energy.delta.unwrap() + 0.9).abs() < 1e-6);
        assert!(metrics.energy.higher_is_better);
        assert_eq!(metrics.buttons.delta, Some(1.0));
        assert!(!metrics.buttons.higher_is_better);
        assert_eq!(metrics.apm.delta, Some(-2.0));
        assert!((metrics.farm_burden.delta.unwrap() + 0.2).abs() < 1e-6);
        assert!(metrics.practical_dps.delta.is_none());
    }

    #[test]
    fn zero_point_is_a_zero_delta_and_static_rotation_is_unchanged() {
        let point = ArchivePoint::new([1.0; 8]);
        let metrics = metric_deltas(point, point);
        assert!(metrics.dps.delta == Some(0.0));
        let rotation = RotationDelta::default();
        assert!(!rotation.changed);
        assert!(rotation.button_skills.is_empty());
    }

    #[test]
    fn rotation_config_change_is_visible() {
        let a = RotationConfig::default();
        let b = RotationConfig {
            movement_uptime_loss: 0.25,
            ..RotationConfig::default()
        };
        let current_config = Some((&a).into());
        let candidate_config = Some((&b).into());
        let d = RotationDelta {
            changed: current_config != candidate_config,
            current_config,
            candidate_config,
            button_skills: Vec::new(),
        };
        assert!(d.changed);
        assert_eq!(d.candidate_config.unwrap().movement_uptime_loss, 0.25);
    }

    #[test]
    fn rotation_button_diff_uses_real_skill_metadata() {
        let skill = gd_model::skills::Skill {
            path: "records/skills/button.dbr".into(),
            type_name: "Skill_AttackSpell".into(),
            name: "button".into(),
            tier: 0,
            mastery_req: 0,
            max_level: 12,
            ultimate: 12,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: Vec::new(),
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            charge_level: 0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: gd_model::clear::ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            pet_bonuses: vec![],
            damage_payload_levels: vec![],
            is_charge_skill: false,
        };
        let tree = gd_model::skills::ClassTree {
            id: 1,
            name: "Test".into(),
            mastery: skill.clone(),
            skills: vec![skill],
        };
        let current = Build::default();
        let mut candidate = current.clone();
        candidate
            .skills
            .points
            .insert("records/skills/button.dbr".into(), 1);
        let delta = structural_delta(&current, &candidate, &[tree], None, None);
        assert_eq!(
            delta.rotation.button_skills[0].path,
            "button.records/skills/button.dbr"
        );
    }

    #[test]
    fn structural_render_order_is_independent_of_map_and_list_order() {
        let mut current_a = Build::default();
        current_a.skills.points.insert("skill/z".into(), 1);
        current_a.skills.points.insert("skill/a".into(), 1);
        current_a.devotions.constellations = vec!["devo/z".into(), "devo/a".into()];
        let mut candidate_a = current_a.clone();
        candidate_a.skills.points.insert("skill/m".into(), 2);
        candidate_a.devotions.constellations.push("devo/m".into());

        let mut current_b = Build::default();
        current_b.skills.points.insert("skill/a".into(), 1);
        current_b.skills.points.insert("skill/z".into(), 1);
        current_b.devotions.constellations = vec!["devo/a".into(), "devo/z".into()];
        let mut candidate_b = current_b.clone();
        candidate_b.skills.points.insert("skill/m".into(), 2);
        candidate_b
            .devotions
            .constellations
            .insert(0, "devo/m".into());

        let first = structural_delta(&current_a, &candidate_a, &[], None, None);
        let second = structural_delta(&current_b, &candidate_b, &[], None, None);
        assert_eq!(first, second);
        assert!(first.skills.windows(2).all(|w| w[0].path <= w[1].path));
    }

    #[test]
    fn saved_explain_link_is_runnable_and_unsaved_link_has_stable_hash() {
        let report = ActionableDelta {
            current_hash: "0000000000000001".into(),
            candidate_hash: "0000000000000002".into(),
            structural: StructuralDelta::default(),
            metrics: metric_deltas(ArchivePoint::new([1.0; 8]), ArchivePoint::new([2.0; 8])),
            change_cost: ChangeCost {
                vector: ChangeCounts::default(),
                total: None,
                note: "B3 defines the vector only; no weighted total is reported".into(),
            },
            confidence: confidence_delta(&[], &[]),
            explain: ExplainLink {
                command:
                    "candidate 0000000000000002; save first, then run: gdmm explain <saved-path>"
                        .into(),
                note: "save first".into(),
            },
        };
        let mut saved = report.clone();
        saved.set_saved_explain_path(std::path::Path::new("/tmp/my build.json"));
        assert_eq!(saved.explain.command, "gdmm explain '/tmp/my build.json'");
        assert!(report.explain.command.contains("0000000000000002"));
        assert!(report.explain.command.contains("save first"));
        assert!(!report.explain.command.contains("candidate-build-spec"));
    }

    #[test]
    fn change_cost_has_no_invented_total() {
        let cost = ChangeCost {
            vector: ChangeCounts::default(),
            total: None,
            note: "B3 defines the vector only; no weighted total is reported".into(),
        };
        assert!(cost.total.is_none());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn structural_delta_reports_each_build_subsystem() {
        let mut current = Build::default();
        current.main_skill = Some("skill/current".into());
        current.skills.points.insert("skill/a".into(), 1);
        current.devotions.constellations.push("devo/a".into());
        current.devotions.stars.push("star/a".into());
        current.devotions.points_spent = 1;
        current
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "item/a".into());
        current
            .gear
            .prefix
            .insert(gd_model::items::Slot::Head, "prefix/a".into());
        current
            .gear
            .suffix
            .insert(gd_model::items::Slot::Head, "suffix/a".into());
        current
            .gear
            .component
            .insert(gd_model::items::Slot::Head, "component/a".into());
        current
            .gear
            .augment
            .insert(gd_model::items::Slot::Head, "augment/a".into());
        current.gear.relic_bonus = Some("relic/a".into());
        current.attributes = [1, 2, 3];

        let mut candidate = current.clone();
        candidate.mastery = [10, 20];
        candidate.main_skill = Some("skill/candidate".into());
        candidate.skills.points.insert("skill/a".into(), 2);
        candidate.devotions.constellations = vec!["devo/b".into()];
        candidate.devotions.stars = vec!["star/b".into()];
        candidate.devotions.points_spent = 2;
        candidate
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "item/b".into());
        candidate
            .gear
            .prefix
            .insert(gd_model::items::Slot::Head, "prefix/b".into());
        candidate
            .gear
            .suffix
            .insert(gd_model::items::Slot::Head, "suffix/b".into());
        candidate
            .gear
            .component
            .insert(gd_model::items::Slot::Head, "component/b".into());
        candidate
            .gear
            .augment
            .insert(gd_model::items::Slot::Head, "augment/b".into());
        candidate.gear.relic_bonus = Some("relic/b".into());
        candidate.attributes = [4, 5, 6];

        let delta = structural_delta(&current, &candidate, &[], None, None);
        assert!(delta.skills.iter().any(|c| c.path == "mastery[0]"));
        assert!(delta.skills.iter().any(|c| c.path == "main_skill"));
        assert!(delta.skills.iter().any(|c| c.path == "skill.skill/a"));
        assert!(
            delta
                .devotions
                .iter()
                .any(|c| c.path == "constellation.devo/a")
        );
        assert!(delta.devotions.iter().any(|c| c.path == "star.star/a"));
        assert!(delta.devotions.iter().any(|c| c.path == "points_spent"));
        assert!(delta.gear_base.iter().any(|c| c.path == "slot.Head"));
        assert!(delta.gear_base.iter().any(|c| c.path == "relic_bonus"));
        assert!(delta.gear_affixes.iter().any(|c| c.path == "prefix.Head"));
        assert!(delta.gear_affixes.iter().any(|c| c.path == "suffix.Head"));
        assert!(delta.components.iter().any(|c| c.path == "slot.Head"));
        assert!(delta.augments.iter().any(|c| c.path == "slot.Head"));
        assert_eq!(delta.attributes.len(), 3);
        assert!(!delta.rotation.changed);
    }

    #[test]
    fn unsupported_confidence_from_either_side_stays_visible() {
        let current = vec![ComponentConfidence::new(
            "record/current",
            "unknown mechanic",
            gd_evaluator::confidence::Relevance::Headline,
            Confidence::Unsupported,
            "not modeled",
        )];
        let candidate = vec![ComponentConfidence::new(
            "record/candidate",
            "new mechanic",
            gd_evaluator::confidence::Relevance::Supporting,
            Confidence::Approximate,
            "partial model",
        )];
        let confidence = confidence_delta(&current, &candidate);
        assert_eq!(confidence.absolute, "approximate");
        assert_eq!(confidence.relative, "unsupported");
        assert!(confidence.flags.iter().any(|f| f.side == "current"));
        assert!(confidence.flags.iter().any(|f| f.side == "candidate"));
        assert!(
            confidence
                .baseline_verdicts
                .iter()
                .any(|v| v.starts_with("BLOCKED:") && v.contains("not modeled"))
        );
        assert!(
            confidence
                .candidate_verdicts
                .iter()
                .any(|v| v.starts_with("FLAGGED:") && v.contains("partial model"))
        );
    }

    #[test]
    fn confidence_cancellation_uses_the_policy_report_path() {
        let shared = ComponentConfidence::new(
            "record/shared",
            "known imperfect term",
            gd_evaluator::confidence::Relevance::Supporting,
            Confidence::Approximate,
            "shared approximation",
        );
        let current = vec![
            shared.clone(),
            ComponentConfidence::new(
                "record/current",
                "old mechanic",
                gd_evaluator::confidence::Relevance::Headline,
                Confidence::Modeled,
                "old reason",
            ),
        ];
        let candidate = vec![
            shared.clone(),
            ComponentConfidence::new(
                "record/candidate",
                "new mechanic",
                gd_evaluator::confidence::Relevance::Headline,
                Confidence::RuleValidated,
                "new reason",
            ),
        ];
        let confidence = confidence_delta(&current, &candidate);
        assert_eq!(confidence.relative, "modeled");
        assert!(confidence.relative_verdicts.is_empty());
        assert!(
            confidence
                .candidate_verdicts
                .iter()
                .any(|v| v.starts_with("FLAGGED:") && v.contains("shared approximation"))
        );
        let cancelled =
            confidence_delta(std::slice::from_ref(&shared), std::slice::from_ref(&shared));
        assert_eq!(cancelled.relative, "capture-validated");
        assert!(cancelled.relative_verdicts.is_empty());
    }

    #[test]
    fn action_report_json_roundtrip_and_simple_text_share_the_delta() {
        let report = ActionableDelta {
            current_hash: "0000000000000001".into(),
            candidate_hash: "0000000000000002".into(),
            structural: StructuralDelta::default(),
            metrics: metric_deltas(ArchivePoint::new([1.0; 8]), ArchivePoint::new([2.0; 8])),
            change_cost: ChangeCost {
                vector: ChangeCounts::default(),
                total: None,
                note: "B3 defines the vector only; no weighted total is reported".into(),
            },
            confidence: ConfidenceDelta {
                absolute: "modeled".into(),
                baseline_absolute: "modeled".into(),
                relative: "capture-validated".into(),
                flags: Vec::new(),
                baseline_verdicts: Vec::new(),
                candidate_verdicts: Vec::new(),
                relative_verdicts: Vec::new(),
            },
            explain: ExplainLink {
                command:
                    "candidate 0000000000000002; save first, then run: gdmm explain <saved-path>"
                        .into(),
                note: "compact comparison".into(),
            },
        };
        let json = serde_json::to_string(&report).unwrap();
        let roundtrip: ActionableDelta = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, report);
        let text = report.render_text();
        assert!(text.contains("Current 0000000000000001 -> Candidate 0000000000000002"));
        assert!(text.contains("practical DPS: unavailable"));
        assert!(text.contains("change cost vector"));
        assert!(text.contains("save first"));
        assert!(!text.contains("candidate-build-spec"));
    }
}
