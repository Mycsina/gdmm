//! Persistent interaction boundary for build evaluation.
//!
//! `EvaluationRuntime` owns the long-lived evaluator (and therefore the
//! evaluator's existing caches). `EvaluationSession` owns user state and
//! typed revisions. The session deliberately delegates numerical work to the
//! full evaluator, rotation scheduler, `BuildDelta`, and search engine.

use std::collections::BTreeMap;
use std::sync::Arc;

use gd_evaluator::build::{BuildResult, Evaluator};
use gd_model::build_policy::{CompiledBuildPolicy, PolicyReport};
use gd_model::build_spec::{Build, CandidateBuild, SlotRollSeeds};
use gd_model::charsheet::CharConfig;
use gd_model::damage::TargetProfile;
use gd_model::devotions::DevotionRules;
use gd_model::execution::ExecutionProfile;
use gd_model::items::Slot;
use gd_model::rolls::RollMode;
use gd_model::validation::{BuildValidator, BuildViolation, Severity};
use gd_rotation::RotationConfig;

/// The reusable evaluator boundary. It is intentionally constructed from an
/// evaluator made over one loaded model; loading/model ownership remains with
/// the caller's data layer.
pub struct EvaluationRuntime<'a> {
    evaluator: Evaluator<'a>,
}

impl<'a> EvaluationRuntime<'a> {
    pub fn new(evaluator: Evaluator<'a>) -> Self {
        Self { evaluator }
    }

    /// Construct the runtime once from one already-loaded model. This is the
    /// session-facing load boundary; callers can keep the resulting runtime
    /// and create multiple sessions without rebuilding evaluator indexes.
    #[allow(clippy::too_many_arguments)]
    pub fn from_model(
        trees: &'a [gd_model::skills::ClassTree],
        items: &'a gd_model::items::ItemDb,
        devotions: &'a gd_model::devotions::DevotionDb,
        vocab: &'a gd_model::vocab::StatVocab,
        data_fingerprint: u64,
        roll_mode: RollMode,
        build: &Build,
    ) -> Result<Self, String> {
        let imported = if roll_mode == RollMode::Imported {
            gd_model::build_spec::imported_slot_rolls(items, vocab, build).map_err(|problems| {
                problems
                    .into_iter()
                    .map(|(slot, problem)| format!("{}: {problem}", slot.name()))
                    .collect::<Vec<_>>()
                    .join("; ")
            })?
        } else {
            std::collections::HashMap::new()
        };
        let mut evaluator = Evaluator {
            trees,
            items,
            vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(vocab),
            roll_mode,
            imported_slot_rolls: Arc::new(imported),
            data_fingerprint,
            hash_values: Default::default(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        Ok(Self::new(evaluator))
    }

    pub fn evaluator(&self) -> &Evaluator<'a> {
        &self.evaluator
    }

    /// Configure the existing score-path proc-credit switch for operation
    /// delegates. This is an interaction setting; it does not alter search
    /// or evaluator semantics.
    pub fn set_proc_credit_enabled(&mut self, enabled: bool) {
        self.evaluator.cache.set_proc_credit_enabled(enabled);
    }

    pub fn data_fingerprint(&self) -> u64 {
        self.evaluator.data_fingerprint
    }

    /// Change the evaluator's roll identity. This mutates no model data and
    /// existing evaluator cache keys include the resulting identity.
    pub fn set_roll_mode(&mut self, mode: RollMode, build: &Build) -> Result<(), String> {
        let rolls = if mode == RollMode::Imported {
            gd_model::build_spec::imported_slot_rolls(
                self.evaluator.items,
                self.evaluator.vocab,
                build,
            )
            .map_err(|problems| {
                problems
                    .into_iter()
                    .map(|(slot, problem)| format!("{}: {problem}", slot.name()))
                    .collect::<Vec<_>>()
                    .join("; ")
            })?
        } else {
            std::collections::HashMap::new()
        };
        self.evaluator.roll_mode = mode;
        self.evaluator.imported_slot_rolls = Arc::new(rolls);
        Ok(())
    }

    /// Replace imported rolls as one identity-bearing value. The map is
    /// never modified in place while cache entries are live.
    pub fn replace_imported_rolls(&mut self, build: &Build) -> Result<(), String> {
        let rolls = if self.evaluator.roll_mode == RollMode::Imported {
            gd_model::build_spec::imported_slot_rolls(
                self.evaluator.items,
                self.evaluator.vocab,
                build,
            )
            .map_err(|problems| {
                problems
                    .into_iter()
                    .map(|(slot, problem)| format!("{}: {problem}", slot.name()))
                    .collect::<Vec<_>>()
                    .join("; ")
            })?
        } else {
            std::collections::HashMap::new()
        };
        self.evaluator.imported_slot_rolls = Arc::new(rolls);
        Ok(())
    }

    /// Make an evaluator for an owned search operation while preserving the
    /// loaded model and evaluation identity. Search owns its evaluator today;
    /// this narrow fork is the adapter until that ownership is extracted.
    pub fn fork_evaluator(&self) -> Evaluator<'a> {
        let e = &self.evaluator;
        let mut fork = Evaluator {
            trees: e.trees,
            items: e.items,
            vocab: e.vocab,
            constellations: e.constellations,
            star_stats: e.star_stats,
            affinity: e.affinity,
            devotion_names: e.devotion_names,
            procs: e.procs,
            sets: e.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(e.vocab),
            roll_mode: e.roll_mode,
            imported_slot_rolls: e.imported_slot_rolls.clone(),
            data_fingerprint: e.data_fingerprint,
            hash_values: Default::default(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        fork.build_index();
        // Preserve the existing score-path switch when an operation obtains
        // its evaluator fork through the persistent runtime.
        fork.cache
            .set_proc_credit_enabled(e.cache.proc_credit_enabled());
        fork
    }
}

/// Context for one session's numerical question. Build remains target and
/// execution independent; these values stay in the context instead.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContext {
    pub target: TargetProfile,
    pub execution: Option<ExecutionProfile>,
    /// Complete rotation scheduler configuration, when supplied by a caller.
    /// This preserves legacy profile-only setup while allowing CLI/build
    /// workflows to carry every rotation assumption without loss.
    pub rotation: Option<RotationConfig>,
    pub execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    pub execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    pub execution_primary_target: Option<String>,
    pub execution_primary: Option<String>,
    pub execution_floor: Option<f32>,
}

impl Default for SessionContext {
    fn default() -> Self {
        Self {
            target: TargetProfile::default(),
            execution: None,
            rotation: None,
            execution_profiles: Vec::new(),
            execution_aggregation: None,
            execution_primary_target: None,
            execution_primary: None,
            execution_floor: None,
        }
    }
}

/// Typed invalidation domains. These are observable diagnostics, not a
/// performance promise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Invalidation {
    pub character: bool,
    pub gear: bool,
    pub skills: bool,
    pub devotions: bool,
    pub target: bool,
    pub execution: bool,
    pub evaluator_identity: bool,
    pub policy: bool,
    pub main_skill: bool,
    pub rotation: bool,
}

impl Invalidation {
    pub fn build_changed(self) -> bool {
        self.character
            || self.gear
            || self.skills
            || self.devotions
            || self.evaluator_identity
            || self.main_skill
            || self.rotation
    }
    pub fn context_changed(self) -> bool {
        self.target || self.execution || self.policy
    }
}

/// Monotone revisions for dependency-aware session state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RevisionKey {
    pub build: u64,
    pub character: u64,
    pub gear: u64,
    pub skills: u64,
    pub devotions: u64,
    pub target: u64,
    pub execution: u64,
    pub evaluator_identity: u64,
    pub policy: u64,
    pub main_skill: u64,
    pub rotation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    Structural(Vec<BuildViolation>),
    Policy(PolicyReport),
    PolicyBaselineMismatch,
    UnsupportedOperation {
        operation: &'static str,
    },
    InvalidContext {
        field: &'static str,
        message: String,
    },
    OperationMismatch {
        field: &'static str,
    },
    Context(String),
    Evaluator(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Structural(v) => write!(f, "structural mutation rejected: {}", v[0]),
            Self::Policy(r) => write!(
                f,
                "policy mutation rejected: {} violation(s)",
                r.violations.len()
            ),
            Self::PolicyBaselineMismatch => {
                f.write_str("compiled policy is not anchored to this session baseline")
            }
            Self::UnsupportedOperation { operation } => {
                write!(f, "session operation {operation} is not supported")
            }
            Self::InvalidContext { field, message } => {
                write!(f, "invalid context {field}: {message}")
            }
            Self::OperationMismatch { field } => {
                write!(f, "operation {field} does not match session state")
            }
            Self::Context(e) | Self::Evaluator(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for SessionError {}

/// Build mutations crossing the session boundary. Each is applied through
/// the corresponding existing `BuildDelta` mutator after centralized gates.
#[derive(Debug, Clone, PartialEq)]
pub enum Mutation {
    Attributes([u16; 3]),
    Mastery {
        index: usize,
        points: u16,
    },
    Classes([u8; 2]),
    Skill {
        path: String,
        points: u8,
    },
    Constellations(Vec<String>),
    DevotionStars(Vec<String>),
    GearItem {
        slot: Slot,
        path: Option<String>,
    },
    Prefix {
        slot: Slot,
        path: Option<String>,
    },
    Suffix {
        slot: Slot,
        path: Option<String>,
    },
    Ascended {
        slot: Slot,
        path: Option<String>,
    },
    Component {
        slot: Slot,
        path: Option<String>,
    },
    Augment {
        slot: Slot,
        path: Option<String>,
    },
    RelicBonus(Option<String>),
    MainSkill(Option<String>),
    /// Replace the complete imported-roll identity, never merge individual
    /// fields into the prior identity.
    ImportedRolls(BTreeMap<String, SlotRollSeeds>),
}

/// The one canonical mutation dispatch. Both the ordinary `Build` candidate
/// and the incremental `BuildDelta` receive the same typed operation, so a
/// newly added mutation cannot silently diverge between the validation and
/// fold paths.
trait MutationSink {
    fn set_attributes(&mut self, value: [u16; 3]);
    fn set_mastery(&mut self, index: usize, points: u16);
    fn set_classes(&mut self, value: [u8; 2]);
    fn set_skill(&mut self, path: &str, points: u8);
    fn set_constellations(&mut self, value: Vec<String>);
    fn set_stars(&mut self, value: Vec<String>);
    fn set_gear_item(&mut self, slot: Slot, path: Option<String>);
    fn set_prefix(&mut self, slot: Slot, path: Option<String>);
    fn set_suffix(&mut self, slot: Slot, path: Option<String>);
    fn set_ascended(&mut self, slot: Slot, path: Option<String>);
    fn set_component(&mut self, slot: Slot, path: Option<String>);
    fn set_augment(&mut self, slot: Slot, path: Option<String>);
    fn set_relic_bonus(&mut self, path: Option<String>);
    fn set_main_skill(&mut self, path: Option<String>);
    fn set_imported_rolls(
        &mut self,
        rolls: BTreeMap<String, SlotRollSeeds>,
    ) -> Result<(), SessionError>;
}

fn apply_mutation<S: MutationSink>(sink: &mut S, mutation: &Mutation) -> Result<(), SessionError> {
    match mutation {
        Mutation::Attributes(value) => sink.set_attributes(*value),
        Mutation::Mastery { index, points } => {
            if *index >= 2 {
                return Err(SessionError::Context("mastery index must be 0 or 1".into()));
            }
            sink.set_mastery(*index, *points);
        }
        Mutation::Classes(value) => sink.set_classes(*value),
        Mutation::Skill { path, points } => sink.set_skill(path, *points),
        Mutation::Constellations(value) => sink.set_constellations(value.clone()),
        Mutation::DevotionStars(value) => sink.set_stars(value.clone()),
        Mutation::GearItem { slot, path } => sink.set_gear_item(*slot, path.clone()),
        Mutation::Prefix { slot, path } => sink.set_prefix(*slot, path.clone()),
        Mutation::Suffix { slot, path } => sink.set_suffix(*slot, path.clone()),
        Mutation::Ascended { slot, path } => sink.set_ascended(*slot, path.clone()),
        Mutation::Component { slot, path } => sink.set_component(*slot, path.clone()),
        Mutation::Augment { slot, path } => sink.set_augment(*slot, path.clone()),
        Mutation::RelicBonus(path) => sink.set_relic_bonus(path.clone()),
        Mutation::MainSkill(path) => sink.set_main_skill(path.clone()),
        Mutation::ImportedRolls(rolls) => sink.set_imported_rolls(rolls.clone())?,
    }
    Ok(())
}

impl MutationSink for Build {
    fn set_attributes(&mut self, value: [u16; 3]) {
        self.attributes = value;
    }
    fn set_mastery(&mut self, index: usize, points: u16) {
        self.mastery[index] = points;
    }
    fn set_classes(&mut self, value: [u8; 2]) {
        self.classes = value;
    }
    fn set_skill(&mut self, path: &str, points: u8) {
        if points == 0 {
            self.skills.points.remove(path);
        } else {
            self.skills.points.insert(path.to_string(), points);
        }
    }
    fn set_constellations(&mut self, value: Vec<String>) {
        self.devotions.constellations = value;
        self.devotions.stars.clear();
    }
    fn set_stars(&mut self, value: Vec<String>) {
        self.devotions.stars = value;
        self.devotions.constellations.clear();
    }
    fn set_gear_item(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.items, slot, path);
    }
    fn set_prefix(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.prefix, slot, path);
    }
    fn set_suffix(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.suffix, slot, path);
    }
    fn set_ascended(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.ascended, slot, path);
    }
    fn set_component(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.component, slot, path);
    }
    fn set_augment(&mut self, slot: Slot, path: Option<String>) {
        set_slot(&mut self.gear.augment, slot, path);
    }
    fn set_relic_bonus(&mut self, path: Option<String>) {
        self.gear.relic_bonus = path;
    }
    fn set_main_skill(&mut self, path: Option<String>) {
        self.main_skill = path;
    }
    fn set_imported_rolls(
        &mut self,
        rolls: BTreeMap<String, SlotRollSeeds>,
    ) -> Result<(), SessionError> {
        self.rolls = rolls;
        Ok(())
    }
}

impl<'a> MutationSink for gd_evaluator::delta::BuildDelta<'a> {
    fn set_attributes(&mut self, value: [u16; 3]) {
        gd_evaluator::delta::BuildDelta::set_attributes(self, value);
    }
    fn set_mastery(&mut self, index: usize, points: u16) {
        gd_evaluator::delta::BuildDelta::set_mastery(self, index, points);
    }
    fn set_classes(&mut self, value: [u8; 2]) {
        gd_evaluator::delta::BuildDelta::set_classes(self, value);
    }
    fn set_skill(&mut self, path: &str, points: u8) {
        gd_evaluator::delta::BuildDelta::set_skill_points(self, path, points);
    }
    fn set_constellations(&mut self, value: Vec<String>) {
        gd_evaluator::delta::BuildDelta::set_constellations_exclusive(self, value);
    }
    fn set_stars(&mut self, value: Vec<String>) {
        gd_evaluator::delta::BuildDelta::set_stars_exclusive(self, value);
    }
    fn set_gear_item(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_item(self, slot, path);
    }
    fn set_prefix(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_prefix(self, slot, path);
    }
    fn set_suffix(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_suffix(self, slot, path);
    }
    fn set_ascended(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_ascended(self, slot, path);
    }
    fn set_component(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_component(self, slot, path);
    }
    fn set_augment(&mut self, slot: Slot, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_gear_augment(self, slot, path);
    }
    fn set_relic_bonus(&mut self, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_relic_bonus(self, path);
    }
    fn set_main_skill(&mut self, path: Option<String>) {
        gd_evaluator::delta::BuildDelta::set_main_skill(self, path);
    }
    fn set_imported_rolls(
        &mut self,
        _rolls: BTreeMap<String, SlotRollSeeds>,
    ) -> Result<(), SessionError> {
        Err(SessionError::Context(
            "BuildDelta cannot apply imported roll identity".into(),
        ))
    }
}

/// A named comparison retains the existing ActionableDelta report and both
/// evaluated results. No comparison math is introduced here.
#[derive(Debug, Clone)]
pub struct NamedComparison {
    pub name: String,
    pub baseline: BuildResult,
    pub candidate: BuildResult,
    pub delta: gd_search::delta::ActionableDelta,
    /// Revisions captured when the comparison was made. A comparison is
    /// stale after any relevant session change; callers must not mistake it
    /// for a report over the current context.
    pub baseline_revision: RevisionKey,
    pub current_revision: RevisionKey,
    pub context_revision: RevisionKey,
    pub stale: bool,
}

#[derive(Clone)]
struct CachedEvaluation {
    revision: RevisionKey,
    result: BuildResult,
}

/// Persistent build/context state. The runtime is borrowed so its evaluator
/// and caches can be reused by several sessions without global mutable state.
pub struct EvaluationSession<'r, 'a> {
    runtime: &'r mut EvaluationRuntime<'a>,
    baseline: Build,
    current: Build,
    current_candidate: Option<CandidateBuild>,
    policy: Option<CompiledBuildPolicy>,
    context: SessionContext,
    revisions: RevisionKey,
    invalidation: Invalidation,
    cached: Option<CachedEvaluation>,
    comparisons: BTreeMap<String, NamedComparison>,
    baseline_revision: RevisionKey,
    last_improve_telemetry: Option<gd_search::search::SearchTelemetry>,
}

/// Optional interaction instrumentation. Search remains the owner of the
/// observation schema; the session only opts into forwarding it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImproveOptions {
    pub action_observations: bool,
}

/// Optional live search observation sink for application front ends. The
/// search engine remains the source of these counters; this is only a polling
/// transport and does not affect search decisions.
pub type ImproveProgress = Arc<std::sync::Mutex<Option<gd_search::search::SearchTelemetry>>>;

/// Structured assumptions for presentation and export. This is deliberately
/// data-only: formatting and confidence interpretation remain owned by the
/// existing command/result layers.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionAssumptions {
    pub target: TargetProfile,
    pub execution: Option<ExecutionProfile>,
    pub rotation: Option<RotationConfig>,
    pub roll_mode: RollMode,
    /// Identity of the complete roll mode plus the evaluator's imported
    /// per-slot values. This remains meaningful for nominal sessions too.
    pub roll_identity: u64,
    pub data_fingerprint: u64,
    pub evaluator_semantic_identity: u64,
    pub execution_profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
    pub execution_aggregation: Option<gd_evaluator::ensemble::Aggregation>,
    pub execution_primary_target: Option<String>,
    pub execution_primary: Option<String>,
    pub execution_floor: Option<f32>,
    /// The compiled policy value is the policy identity at this boundary;
    /// callers can compare it structurally without a presentation hash.
    pub compiled_policy: Option<CompiledBuildPolicy>,
    pub policy_change_budgets: Option<gd_model::build_policy::ChangeBudgets>,
}

impl<'r, 'a> EvaluationSession<'r, 'a> {
    pub fn new(
        runtime: &'r mut EvaluationRuntime<'a>,
        baseline: Build,
        context: SessionContext,
        policy: Option<CompiledBuildPolicy>,
    ) -> Result<Self, SessionError> {
        validate_target(&context.target)?;
        if let Some(profile) = &context.execution {
            profile.validate().map_err(SessionError::Context)?;
        }
        if context.execution.is_some() && context.rotation.is_some() {
            return Err(SessionError::InvalidContext {
                field: "execution/rotation",
                message: "provide either an execution profile or a complete rotation configuration, not both".into(),
            });
        }
        if let Some(rotation) = &context.rotation
            && let Err(error) = validate_rotation_config(rotation)
        {
            return Err(SessionError::InvalidContext {
                field: "rotation",
                message: error,
            });
        }
        Self::validate_execution_configuration(
            &context.execution_profiles,
            context.execution_aggregation,
            context.execution_primary_target.as_deref(),
            context.execution_primary.as_deref(),
            context.execution_floor,
        )?;
        if let Some(policy) = &policy
            && policy
                .baseline
                .as_ref()
                .is_some_and(|anchored| anchored != &baseline)
        {
            return Err(SessionError::PolicyBaselineMismatch);
        }
        let session = Self {
            runtime,
            current: baseline.clone(),
            current_candidate: None,
            baseline,
            policy,
            context,
            revisions: RevisionKey::default(),
            invalidation: Invalidation::default(),
            cached: None,
            comparisons: BTreeMap::new(),
            baseline_revision: RevisionKey::default(),
            last_improve_telemetry: None,
        };
        session
            .runtime
            .replace_imported_rolls(&session.current)
            .map_err(SessionError::Evaluator)?;
        session.validate_build(&session.current)?;
        Ok(session)
    }

    pub fn runtime(&self) -> &EvaluationRuntime<'a> {
        self.runtime
    }
    pub fn runtime_mut(&mut self) -> &mut EvaluationRuntime<'a> {
        self.runtime
    }
    pub fn baseline(&self) -> &Build {
        &self.baseline
    }

    /// The current exact physical candidate, when the session was advanced
    /// from an owned search result.
    pub fn current_candidate(&self) -> Option<&CandidateBuild> {
        self.current_candidate.as_ref()
    }
    pub fn current(&self) -> &Build {
        &self.current
    }
    pub fn context(&self) -> &SessionContext {
        &self.context
    }
    pub fn assumptions(&self) -> SessionAssumptions {
        SessionAssumptions {
            target: self.context.target,
            execution: self.context.execution.clone(),
            rotation: self.context.rotation.clone(),
            roll_mode: self.runtime.evaluator.roll_mode,
            roll_identity: gd_evaluator::hashes::roll_identity_hash_with_vocab(
                self.runtime.evaluator.roll_mode,
                &self.runtime.evaluator.imported_slot_rolls,
                self.runtime.evaluator.vocab,
            ),
            data_fingerprint: self.runtime.data_fingerprint(),
            evaluator_semantic_identity: gd_evaluator::hashes::semantics_identity_hash(
                self.runtime.data_fingerprint(),
            ),
            execution_profiles: self.context.execution_profiles.clone(),
            execution_aggregation: self.context.execution_aggregation,
            execution_primary_target: self.context.execution_primary_target.clone(),
            execution_primary: self.context.execution_primary.clone(),
            execution_floor: self.context.execution_floor,
            compiled_policy: self.policy.clone(),
            policy_change_budgets: self
                .policy
                .as_ref()
                .map(|policy| policy.change_budgets.clone()),
        }
    }
    pub fn policy(&self) -> Option<&CompiledBuildPolicy> {
        self.policy.as_ref()
    }
    pub fn revisions(&self) -> RevisionKey {
        self.revisions
    }
    pub fn invalidation(&self) -> Invalidation {
        self.invalidation
    }
    pub fn comparisons(&self) -> &BTreeMap<String, NamedComparison> {
        &self.comparisons
    }

    /// Telemetry from the most recent delegated improve operation. Search
    /// remains the owner of the telemetry schema; this accessor only exposes
    /// the operation result for CLI presentation.
    pub fn last_improve_telemetry(&self) -> Option<&gd_search::search::SearchTelemetry> {
        self.last_improve_telemetry.as_ref()
    }

    fn rules(&self) -> DevotionRules<'a> {
        DevotionRules::new(
            self.runtime.evaluator.constellations,
            self.runtime.evaluator.affinity,
            self.runtime.evaluator.devotion_names,
        )
    }

    fn validate_build(&self, build: &Build) -> Result<(), SessionError> {
        let validator = BuildValidator::new(
            self.runtime.evaluator.trees,
            self.runtime.evaluator.items,
            self.rules(),
        );
        let structural: Vec<_> = validator
            .validate(build)
            .into_iter()
            .filter(|v| v.severity == Severity::Error)
            .collect();
        if !structural.is_empty() {
            return Err(SessionError::Structural(structural));
        }
        if let Some(path) = build.main_skill.as_deref() {
            self.runtime
                .evaluator
                .main_action_role(Some(build), build.classes, path, true)
                .map_err(SessionError::Evaluator)?;
        }
        if let Some(policy) = &self.policy {
            let report = policy.validate(
                build,
                self.runtime.evaluator.items,
                self.runtime.evaluator.trees,
                self.runtime.evaluator.constellations,
            );
            if !report.feasible() {
                return Err(SessionError::Policy(report));
            }
        }
        Ok(())
    }

    fn gear_skill_signature(&self, build: &Build) -> Vec<(String, u8)> {
        self.runtime
            .evaluator
            .trees
            .iter()
            .flat_map(|tree| tree.skills.iter())
            .map(|s| {
                (
                    s.path.clone(),
                    self.runtime.evaluator.gear_skill_bonus(build, &s.path),
                )
            })
            .collect()
    }

    fn validate_roll_identity(&self, build: &Build) -> Result<(), SessionError> {
        if self.runtime.evaluator.roll_mode == RollMode::Imported {
            let _ = self.imported_rolls_for(build)?;
        }
        Ok(())
    }

    /// Reconstruct the imported identity for a candidate. Missing seeds are
    /// valid BuildSpec input and mean nominal stats. The caller installs this
    /// map as the candidate-local runtime identity so an absent slot cannot
    /// fall through to the session baseline's imported map.
    fn imported_rolls_for(
        &self,
        build: &Build,
    ) -> Result<std::collections::HashMap<Slot, std::collections::HashMap<u16, f32>>, SessionError>
    {
        if self.runtime.evaluator.roll_mode != RollMode::Imported {
            return Ok(std::collections::HashMap::new());
        }
        let rolls = gd_model::build_spec::imported_slot_rolls(
            self.runtime.evaluator.items,
            self.runtime.evaluator.vocab,
            build,
        )
        .map_err(|problems| {
            SessionError::Evaluator(
                problems
                    .into_iter()
                    .map(|(slot, problem)| format!("{}: {problem}", slot.name()))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        Ok(rolls)
    }

    fn apply_to_build(&self, mut build: Build, mutation: &Mutation) -> Result<Build, SessionError> {
        apply_mutation(&mut build, mutation)?;
        self.validate_build(&build)?;
        Ok(build)
    }

    /// Apply one validated mutation through the ordinary incremental fold
    /// mutator. Imported rolls are a wholesale identity replacement.
    pub fn apply(&mut self, mutation: Mutation) -> Result<Invalidation, SessionError> {
        let old = self.current.clone();
        let old_candidate = self.current_candidate.clone();
        let candidate = self.apply_to_build(old.clone(), &mutation)?;
        if candidate == old {
            return Ok(Invalidation::default());
        }
        let old_gear_skills = self.gear_skill_signature(&old);
        let new_gear_skills = self.gear_skill_signature(&candidate);
        let imported = matches!(&mutation, Mutation::ImportedRolls(_));
        let gear_identity_change = matches!(
            &mutation,
            Mutation::GearItem { .. }
                | Mutation::Prefix { .. }
                | Mutation::Suffix { .. }
                | Mutation::Component { .. }
                | Mutation::Augment { .. }
                | Mutation::RelicBonus(..)
        );
        if self.runtime.evaluator.roll_mode == RollMode::Imported
            && (gear_identity_change || imported)
        {
            self.validate_roll_identity(&candidate)?;
        }
        if imported {
            // Validate/reconstruct before publishing the new current build,
            // so an unmodelled imported roll cannot leave half-applied state.
            self.runtime
                .replace_imported_rolls(&candidate)
                .map_err(SessionError::Evaluator)?;
            self.current = candidate;
        } else {
            let mut delta = gd_evaluator::delta::BuildDelta::new(
                &self.runtime.evaluator,
                old,
                CharConfig::from_allocations(
                    self.current.level,
                    self.current.attributes,
                    self.current.mastery,
                ),
            );
            apply_mutation(&mut delta, &mutation)?;
            self.current = delta.into_build();
            if self.runtime.evaluator.roll_mode == RollMode::Imported && gear_identity_change {
                // BuildDelta changed the ordinary build state above. Publish
                // the corresponding imported-roll identity before exposing
                // the new revisions, so evaluator cache entries cannot retain
                // roll data for the previous gear.
                self.runtime
                    .replace_imported_rolls(&self.current)
                    .map_err(SessionError::Evaluator)?;
            }
        }
        self.current_candidate = if imported {
            None
        } else {
            old_candidate
                .and_then(|candidate| candidate.with_mutated_build(self.current.clone()).ok())
        };
        let mut changed = Invalidation {
            ..Invalidation::default()
        };
        match mutation {
            Mutation::Attributes(_) => changed.character = true,
            Mutation::Mastery { .. } | Mutation::Classes(_) | Mutation::Skill { .. } => {
                changed.skills = true
            }
            Mutation::Constellations(_) | Mutation::DevotionStars(_) => changed.devotions = true,
            Mutation::GearItem { .. }
            | Mutation::Prefix { .. }
            | Mutation::Suffix { .. }
            | Mutation::Ascended { .. }
            | Mutation::Component { .. }
            | Mutation::Augment { .. }
            | Mutation::RelicBonus(_) => {
                changed.gear = true;
                changed.skills = old_gear_skills != new_gear_skills;
            }
            Mutation::MainSkill(_) => {
                changed.main_skill = true;
                changed.rotation = true;
            }
            Mutation::ImportedRolls(_) => changed.evaluator_identity = true,
        }
        self.commit_invalidation(changed);
        Ok(changed)
    }

    pub fn set_attributes(&mut self, value: [u16; 3]) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Attributes(value))
    }
    pub fn set_mastery(&mut self, index: usize, points: u16) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Mastery { index, points })
    }
    pub fn set_classes(&mut self, value: [u8; 2]) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Classes(value))
    }
    pub fn set_skill(
        &mut self,
        path: impl Into<String>,
        points: u8,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Skill {
            path: path.into(),
            points,
        })
    }
    pub fn set_constellations(&mut self, value: Vec<String>) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Constellations(value))
    }
    pub fn set_devotion_stars(&mut self, value: Vec<String>) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::DevotionStars(value))
    }
    pub fn set_gear_item(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::GearItem { slot, path })
    }
    pub fn set_prefix(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Prefix { slot, path })
    }
    pub fn set_suffix(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Suffix { slot, path })
    }
    pub fn set_ascended(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Ascended { slot, path })
    }
    pub fn set_component(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Component { slot, path })
    }
    pub fn set_augment(
        &mut self,
        slot: Slot,
        path: Option<String>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::Augment { slot, path })
    }
    pub fn set_relic_bonus(&mut self, path: Option<String>) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::RelicBonus(path))
    }
    pub fn set_main_skill(&mut self, path: Option<String>) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::MainSkill(path))
    }
    pub fn replace_imported_rolls(
        &mut self,
        rolls: BTreeMap<String, SlotRollSeeds>,
    ) -> Result<Invalidation, SessionError> {
        self.apply(Mutation::ImportedRolls(rolls))
    }

    fn commit_invalidation(&mut self, changed: Invalidation) {
        self.revisions.build += 1;
        if changed.character {
            self.revisions.character += 1;
        }
        if changed.gear {
            self.revisions.gear += 1;
        }
        if changed.skills {
            self.revisions.skills += 1;
        }
        if changed.devotions {
            self.revisions.devotions += 1;
        }
        if changed.target {
            self.revisions.target += 1;
        }
        if changed.execution {
            self.revisions.execution += 1;
        }
        if changed.evaluator_identity {
            self.revisions.evaluator_identity += 1;
        }
        if changed.policy {
            self.revisions.policy += 1;
        }
        if changed.main_skill {
            self.revisions.main_skill += 1;
        }
        if changed.rotation {
            self.revisions.rotation += 1;
        }
        self.invalidation = changed;
        self.cached = None;
        if changed.build_changed() || changed.context_changed() {
            for comparison in self.comparisons.values_mut() {
                comparison.stale = true;
            }
        }
    }

    pub fn set_target(&mut self, target: TargetProfile) -> Result<Invalidation, SessionError> {
        validate_target(&target)?;
        if self.context.target == target {
            return Ok(Invalidation::default());
        }
        self.context.target = target;
        let changed = Invalidation {
            target: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    pub fn set_execution_profile(
        &mut self,
        profile: Option<ExecutionProfile>,
    ) -> Result<Invalidation, SessionError> {
        if let Some(p) = &profile {
            p.validate().map_err(SessionError::Context)?;
        }
        if self.context.execution == profile && self.context.rotation.is_none() {
            return Ok(Invalidation::default());
        }
        self.context.execution = profile;
        // The profile setter is the compatibility path for callers that do
        // not supply a complete scheduler configuration. Clear a prior
        // custom config so profile semantics remain exactly as before.
        self.context.rotation = None;
        let changed = Invalidation {
            execution: true,
            rotation: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    /// Set or clear the complete rotation scheduler configuration. Unlike
    /// profile/matrix changes, this is a rotation-only context mutation: it
    /// does not claim that static character folds changed.
    pub fn set_rotation_config(
        &mut self,
        rotation: Option<RotationConfig>,
    ) -> Result<Invalidation, SessionError> {
        if let Some(config) = &rotation
            && let Err(error) = validate_rotation_config(config)
        {
            return Err(SessionError::InvalidContext {
                field: "rotation",
                message: error,
            });
        }
        if self.context.rotation == rotation {
            return Ok(Invalidation::default());
        }
        self.context.rotation = rotation;
        let changed = Invalidation {
            rotation: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    /// Set the complete target-by-execution search configuration retained by
    /// the session. The single execution profile above remains the direct
    /// rotation-evaluation context; these fields govern matrix operations.
    pub fn set_execution_configuration(
        &mut self,
        profiles: Vec<gd_evaluator::ensemble::ExecutionSpec>,
        aggregation: Option<gd_evaluator::ensemble::Aggregation>,
        primary_target: Option<String>,
        primary_execution: Option<String>,
        floor: Option<f32>,
    ) -> Result<Invalidation, SessionError> {
        Self::validate_execution_configuration(
            &profiles,
            aggregation,
            primary_target.as_deref(),
            primary_execution.as_deref(),
            floor,
        )?;
        if self.context.execution_profiles == profiles
            && self.context.execution_aggregation == aggregation
            && self.context.execution_primary_target == primary_target
            && self.context.execution_primary == primary_execution
            && self.context.execution_floor == floor
        {
            return Ok(Invalidation::default());
        }
        self.context.execution_profiles = profiles;
        self.context.execution_aggregation = aggregation;
        self.context.execution_primary_target = primary_target;
        self.context.execution_primary = primary_execution;
        self.context.execution_floor = floor;
        let changed = Invalidation {
            execution: true,
            rotation: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    fn validate_execution_configuration(
        profiles: &[gd_evaluator::ensemble::ExecutionSpec],
        aggregation: Option<gd_evaluator::ensemble::Aggregation>,
        primary_target: Option<&str>,
        primary_execution: Option<&str>,
        floor: Option<f32>,
    ) -> Result<(), SessionError> {
        if profiles.is_empty()
            && (aggregation.is_some()
                || primary_target.is_some()
                || primary_execution.is_some()
                || floor.is_some())
        {
            return Err(SessionError::Context(
                "execution options require at least one profile".into(),
            ));
        }
        let mut names = std::collections::BTreeSet::new();
        for profile in profiles {
            profile.profile.validate().map_err(SessionError::Context)?;
            if profile.name.trim().is_empty() {
                return Err(SessionError::Context(
                    "execution profile names must not be empty".into(),
                ));
            }
            if !profile.weight.is_finite() || profile.weight < 0.0 {
                return Err(SessionError::Context(
                    "execution profile weights must be finite and non-negative".into(),
                ));
            }
            if !names.insert(profile.name.clone()) {
                return Err(SessionError::Context(format!(
                    "duplicate execution profile {:?}",
                    profile.name
                )));
            }
        }
        if primary_target.is_some() != primary_execution.is_some() {
            return Err(SessionError::Context(
                "primary target and primary execution must be set together".into(),
            ));
        }
        if primary_target.is_some_and(|name| name.trim().is_empty()) {
            return Err(SessionError::Context(
                "primary target must not be empty".into(),
            ));
        }
        if let Some(execution) = primary_execution
            && !profiles.iter().any(|profile| profile.name == execution)
        {
            return Err(SessionError::Context(format!(
                "unknown primary execution {execution:?}"
            )));
        }
        if aggregation == Some(gd_evaluator::ensemble::Aggregation::PrimaryWithFloor)
            && (primary_target.is_none() || primary_execution.is_none())
        {
            return Err(SessionError::Context(
                "primary-with-floor needs a primary target and execution".into(),
            ));
        }
        if let Some(floor) = floor
            && (!floor.is_finite() || !(0.0..=1.0).contains(&floor))
        {
            return Err(SessionError::Context(
                "execution floor must be finite and in [0, 1]".into(),
            ));
        }
        Ok(())
    }

    pub fn set_roll_mode(&mut self, mode: RollMode) -> Result<Invalidation, SessionError> {
        if self.runtime.evaluator.roll_mode == mode {
            return Ok(Invalidation::default());
        }
        self.runtime
            .set_roll_mode(mode, &self.current)
            .map_err(SessionError::Evaluator)?;
        let changed = Invalidation {
            evaluator_identity: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    pub fn replace_policy(
        &mut self,
        policy: Option<CompiledBuildPolicy>,
    ) -> Result<Invalidation, SessionError> {
        if self.policy == policy {
            return Ok(Invalidation::default());
        }
        if let Some(policy) = &policy {
            if policy
                .baseline
                .as_ref()
                .is_some_and(|anchored| anchored != &self.baseline)
            {
                return Err(SessionError::PolicyBaselineMismatch);
            }
            let report = policy.validate(
                &self.current,
                self.runtime.evaluator.items,
                self.runtime.evaluator.trees,
                self.runtime.evaluator.constellations,
            );
            if !report.feasible() {
                return Err(SessionError::Policy(report));
            }
        }
        self.policy = policy;
        let changed = Invalidation {
            policy: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
    }

    pub fn evaluate(&mut self) -> Result<BuildResult, SessionError> {
        if let Some(cache) = &self.cached {
            if cache.revision == self.revisions {
                return Ok(cache.result.clone());
            }
        }
        let result = self.evaluate_build(&self.current);
        self.cached = Some(CachedEvaluation {
            revision: self.revisions,
            result: result.clone(),
        });
        Ok(result)
    }

    /// Evaluate an exact candidate while installing its own roll seeds for
    /// the duration of the request. The session's baseline roll identity is
    /// restored before returning, so candidate-local provenance cannot leak
    /// into later comparisons.
    pub fn evaluate_candidate(
        &mut self,
        candidate: &CandidateBuild,
        expected_source_fingerprints: &BTreeMap<String, String>,
    ) -> Result<BuildResult, SessionError> {
        candidate.validate().map_err(SessionError::Evaluator)?;
        candidate
            .validate_source_fingerprints(expected_source_fingerprints)
            .map_err(SessionError::Evaluator)?;
        self.validate_build(&candidate.build)?;
        let original = self.runtime.evaluator.imported_slot_rolls.clone();
        if self.runtime.evaluator.roll_mode == RollMode::Imported {
            let mut build = candidate.build.clone();
            build.rolls = candidate.roll_seeds();
            self.runtime.evaluator.imported_slot_rolls = Arc::new(self.imported_rolls_for(&build)?);
        }
        let result = self.evaluate_build(&candidate.build);
        if self.runtime.evaluator.roll_mode == RollMode::Imported {
            self.runtime.evaluator.imported_slot_rolls = original;
        }
        Ok(result)
    }

    fn evaluate_build(&self, build: &Build) -> BuildResult {
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let main = build.main_skill.as_deref();
        match self.context.rotation.as_ref() {
            Some(rotation) => gd_rotation::evaluate_rotation_targets(
                self.runtime.evaluator(),
                build,
                main,
                &[self.context.target],
                &cfg,
                rotation,
            )
            .into_iter()
            .next()
            .unwrap(),
            None => match &self.context.execution {
                Some(profile) => gd_rotation::evaluate_rotation_targets(
                    self.runtime.evaluator(),
                    build,
                    main,
                    &[self.context.target],
                    &cfg,
                    &gd_rotation::RotationConfig::for_profile(profile.clone()),
                )
                .into_iter()
                .next()
                .unwrap(),
                None => self.runtime.evaluator().evaluate_target(
                    build,
                    main,
                    &self.context.target,
                    &cfg,
                ),
            },
        }
    }

    fn archive_point_for(
        &self,
        build: &Build,
        result: &BuildResult,
        rotation: Option<&gd_rotation::RotationConfig>,
    ) -> gd_search::archive::ArchivePoint {
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        gd_search::archive::archive_point(
            self.runtime.evaluator(),
            build,
            build.main_skill.as_deref(),
            &cfg,
            rotation,
            result.dps_total(),
            &result.metrics,
            result.sheet.energy_regen,
            result.energy_cost_per_sec,
            result.sheet.life,
        )
    }

    /// Build the existing archive projection for a result produced under the
    /// session context. Archive ownership remains with the calling
    /// operation; this only centralizes the evaluator/context projection.
    pub fn archive_point_for_result(
        &self,
        build: &Build,
        result: &BuildResult,
    ) -> gd_search::archive::ArchivePoint {
        let rotation = self.context.rotation.clone().or_else(|| {
            self.context
                .execution
                .as_ref()
                .map(|profile| gd_rotation::RotationConfig::for_profile(profile.clone()))
        });
        self.archive_point_for(build, result, rotation.as_ref())
    }

    /// Compare the current build with a candidate using existing archive
    /// point and `ActionableDelta` construction.
    pub fn compare_named(
        &mut self,
        name: impl Into<String>,
        candidate: Build,
    ) -> Result<&NamedComparison, SessionError> {
        self.compare_named_with_practical(name, candidate, None)
    }

    /// Compare an exact candidate and preserve its candidate-local imported
    /// roll identity through the existing named-comparison boundary.
    pub fn compare_named_candidate(
        &mut self,
        name: impl Into<String>,
        candidate: &CandidateBuild,
        expected_source_fingerprints: &BTreeMap<String, String>,
    ) -> Result<&NamedComparison, SessionError> {
        candidate.validate().map_err(SessionError::Evaluator)?;
        candidate
            .validate_source_fingerprints(expected_source_fingerprints)
            .map_err(SessionError::Evaluator)?;
        let mut build = candidate.build.clone();
        if self.runtime.evaluator.roll_mode == RollMode::Imported {
            build.rolls = candidate.roll_seeds();
        }
        self.compare_named(name, build)
    }

    /// Compare the current build with a candidate and optionally attach an
    /// already-measured practical-DPS pair. Search-owned operations can keep
    /// their existing practical execution measurement while routing the
    /// semantic comparison and candidate-local roll identity through the
    /// session. The optional value does not change any evaluator result.
    pub fn compare_named_with_practical(
        &mut self,
        name: impl Into<String>,
        candidate: Build,
        practical: Option<gd_search::delta::PracticalDpsPair>,
    ) -> Result<&NamedComparison, SessionError> {
        let name = name.into();
        let baseline_result = self.evaluate()?;
        let comparison_rotation = self.context.rotation.clone().or_else(|| {
            self.context
                .execution
                .as_ref()
                .map(|p| gd_rotation::RotationConfig::for_profile(p.clone()))
        });
        // The baseline result and archive point both use the session's
        // original identity. Candidate-local rolls are installed only after
        // this point is complete.
        let baseline_point = self.archive_point_for(
            &self.current,
            &baseline_result,
            comparison_rotation.as_ref(),
        );
        let cfg =
            CharConfig::from_allocations(candidate.level, candidate.attributes, candidate.mastery);
        self.validate_build(&candidate)?;
        self.validate_roll_identity(&candidate)?;
        let candidate_imported_rolls = if self.runtime.evaluator.roll_mode == RollMode::Imported {
            Some(Arc::new(self.imported_rolls_for(&candidate)?))
        } else {
            None
        };
        let original_imported_rolls = self.runtime.evaluator.imported_slot_rolls.clone();
        if let Some(imported_rolls) = candidate_imported_rolls {
            // Candidate-local rolls are an identity input, not a property of
            // the session's current build. Install them for every evaluator
            // call in this comparison so a candidate without its own map can
            // never read the baseline's long-lived fallback map.
            self.runtime.evaluator.imported_slot_rolls = imported_rolls;
        }
        let main = candidate.main_skill.as_deref();
        let candidate_result = match comparison_rotation.as_ref() {
            Some(rotation) => gd_rotation::evaluate_rotation_targets(
                self.runtime.evaluator(),
                &candidate,
                main,
                &[self.context.target],
                &cfg,
                rotation,
            )
            .into_iter()
            .next()
            .unwrap(),
            None => self.runtime.evaluator().evaluate_target(
                &candidate,
                main,
                &self.context.target,
                &cfg,
            ),
        };
        let candidate_point =
            self.archive_point_for(&candidate, &candidate_result, comparison_rotation.as_ref());
        if self.runtime.evaluator.roll_mode == RollMode::Imported {
            // Delta construction consumes the already-computed points and
            // results. Restore the session identity before it reads any
            // evaluator-derived distance/confidence inputs.
            self.runtime.evaluator.imported_slot_rolls = original_imported_rolls;
        }
        let delta = gd_search::delta::ActionableDelta::from_evaluated_with_practical(
            self.runtime.evaluator(),
            &self.current,
            &baseline_result,
            baseline_point,
            &candidate,
            &candidate_result,
            candidate_point,
            comparison_rotation.as_ref(),
            comparison_rotation.as_ref(),
            self.current.main_skill.as_deref(),
            candidate.main_skill.as_deref(),
            practical,
        );
        self.comparisons.insert(
            name.clone(),
            NamedComparison {
                name: name.clone(),
                baseline: baseline_result,
                candidate: candidate_result,
                delta,
                baseline_revision: self.baseline_revision,
                current_revision: self.revisions,
                context_revision: self.revisions,
                stale: false,
            },
        );
        Ok(self.comparisons.get(&name).unwrap())
    }

    fn validate_search_context(
        &self,
        config: &gd_search::search::SearchConfig,
    ) -> Result<(), SessionError> {
        let operation_target = TargetProfile {
            resists: config.enemy_resist,
            da: config.enemy_da,
            armor: config.enemy_armor,
            absorption: config.enemy_absorption,
            freeze_eligible: config.enemy_freeze_eligible,
            // Preserve the operation's complete target, including clear
            // metadata, when validating a CLI-provided search context.
            pack_size: config.enemy_pack_size,
            pack_radius: config.enemy_pack_radius,
        };
        if operation_target != self.context.target {
            return Err(SessionError::OperationMismatch { field: "target" });
        }
        if config.roll_mode != self.runtime.evaluator.roll_mode {
            return Err(SessionError::OperationMismatch { field: "roll_mode" });
        }
        Self::validate_execution_configuration(
            &config.execution_profiles,
            config.execution_aggregation,
            config.execution_primary_target.as_deref(),
            config.execution_primary.as_deref(),
            config.execution_floor,
        )
        .map_err(|_| SessionError::OperationMismatch {
            field: "execution_configuration",
        })?;
        if config.policy.as_ref() != self.policy.as_ref() && config.policy.is_some() {
            return Err(SessionError::OperationMismatch { field: "policy" });
        }
        if config.execution_profiles != self.context.execution_profiles
            || config.execution_aggregation != self.context.execution_aggregation
            || config.execution_primary_target != self.context.execution_primary_target
            || config.execution_primary != self.context.execution_primary
            || config.execution_floor != self.context.execution_floor
        {
            return Err(SessionError::OperationMismatch {
                field: "execution_configuration",
            });
        }
        let expected_rotation = self.context.rotation.clone().or_else(|| {
            self.context
                .execution
                .as_ref()
                .map(|profile| RotationConfig::for_profile(profile.clone()))
        });
        if config
            .rotation
            .as_ref()
            .is_some_and(|rotation| validate_rotation_config(rotation).is_err())
            || config.rotation != expected_rotation
        {
            return Err(SessionError::OperationMismatch { field: "rotation" });
        }
        Ok(())
    }

    /// Delegate improve to the existing SearchEngine. The fork is an
    /// ownership adapter only; search semantics remain in gd-search.
    pub fn improve(
        &mut self,
        config: gd_search::search::SearchConfig,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        self.improve_with_options(config, ImproveOptions::default())
    }

    /// Run improve with optional action-level observations forwarded from the
    /// existing search engine. Candidate-local imported rolls are preserved by
    /// the source-aware search evaluator.
    pub fn improve_with_options(
        &mut self,
        config: gd_search::search::SearchConfig,
        options: ImproveOptions,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        self.improve_with_control(
            config,
            options,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            None,
        )
    }

    /// Run improve with a caller-owned stop signal and an optional live
    /// telemetry sink. Cancellation is observed at the existing search
    /// budget/deadline checkpoints and therefore never aborts evaluator work
    /// in the middle of a semantic operation.
    pub fn improve_with_control(
        &mut self,
        mut config: gd_search::search::SearchConfig,
        options: ImproveOptions,
        stop: Arc<std::sync::atomic::AtomicBool>,
        progress: Option<ImproveProgress>,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        self.validate_search_context(&config)?;
        // Imported improve is only meaningful when the search boundary owns
        // complete physical rows. A bare Build has no candidate-local roll
        // identity, so letting it cross into search would silently reuse the
        // session baseline's imported rolls after a gear mutation.
        let candidate_aware_owned = match (&config.search_source, config.initial_candidate.as_ref())
        {
            (
                gd_search::search::SearchSource::Owned {
                    source_fingerprints,
                    ..
                },
                Some(candidate),
            ) if candidate.is_owned()
                && candidate.validate().is_ok()
                && candidate
                    .validate_source_fingerprints(source_fingerprints)
                    .is_ok()
                && candidate
                    .build
                    .gear
                    .items
                    .keys()
                    .all(|slot| candidate.owned_items.contains_key(slot)) =>
            {
                true
            }
            _ => false,
        };
        if self.runtime.evaluator.roll_mode == RollMode::Imported && !candidate_aware_owned {
            return Err(SessionError::UnsupportedOperation {
                operation: "improve",
            });
        }
        config.classes = self.current.classes;
        config.level = self.current.level;
        config.main_skill = self.current.main_skill.clone();
        config.initial_build = Some(self.current.clone());
        config.preserve_initial_build = true;
        if config.policy.is_none() {
            config.policy = self.policy.clone();
        }
        let ev = self.runtime.fork_evaluator();
        let items = ev.items;
        let mut engine = gd_search::search::SearchEngine::try_new(ev, config)
            .map_err(SessionError::Evaluator)?;
        engine = engine.with_stop(stop);
        engine.enable_result_timing();
        if options.action_observations {
            engine.enable_action_observations();
        }
        let monitor_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let monitor = progress.map(|sink| {
            let telemetry = Arc::clone(&engine.telemetry);
            let done = Arc::clone(&monitor_done);
            std::thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::Acquire) {
                    if let Ok(mut current) = sink.lock() {
                        *current = Some(telemetry.lock().unwrap().clone());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                if let Ok(mut current) = sink.lock() {
                    *current = Some(telemetry.lock().unwrap().clone());
                }
            })
        });
        let outcome = engine.run(items);
        monitor_done.store(true, std::sync::atomic::Ordering::Release);
        if let Some(monitor) = monitor {
            let _ = monitor.join();
        }
        self.last_improve_telemetry = Some(engine.telemetry_snapshot());
        if let Some((_, build, _)) = outcome.builds.first() {
            self.validate_build(build)?;
            self.current = build.clone();
            self.current_candidate = outcome.candidate_builds_aligned.first().cloned().flatten();
            self.commit_invalidation(Invalidation {
                character: true,
                gear: true,
                skills: true,
                devotions: true,
                ..Invalidation::default()
            });
        }
        Ok(outcome)
    }

    /// Run improve from an exact physical candidate. The candidate rows and
    /// source fingerprints become the operation's owned source, so search
    /// mutations can retain their row identity and imported roll seeds.
    pub fn improve_candidate(
        &mut self,
        candidate: &CandidateBuild,
        config: gd_search::search::SearchConfig,
        expected_source_fingerprints: &BTreeMap<String, String>,
        options: ImproveOptions,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        let source = gd_search::search::SearchSource::Owned {
            items: candidate.owned_items.values().cloned().collect(),
            source_fingerprints: expected_source_fingerprints.clone(),
        };
        self.improve_candidate_with_source(
            candidate,
            config,
            source,
            expected_source_fingerprints,
            options,
        )
    }

    /// Run improve from an exact candidate against a complete owned source
    /// snapshot. The convenience [`Self::improve_candidate`] method uses the
    /// candidate rows as its source; stash improve callers should use this
    /// method so alternative physical rows remain searchable.
    pub fn improve_candidate_with_source(
        &mut self,
        candidate: &CandidateBuild,
        mut config: gd_search::search::SearchConfig,
        source: gd_search::search::SearchSource,
        expected_source_fingerprints: &BTreeMap<String, String>,
        options: ImproveOptions,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        if candidate.build != self.current {
            return Err(SessionError::OperationMismatch {
                field: "candidate_build",
            });
        }
        candidate.validate().map_err(SessionError::Evaluator)?;
        candidate
            .validate_source_fingerprints(expected_source_fingerprints)
            .map_err(SessionError::Evaluator)?;
        let gd_search::search::SearchSource::Owned {
            items,
            source_fingerprints,
        } = &source
        else {
            return Err(SessionError::Evaluator(
                "candidate improve requires an owned SearchSource snapshot".into(),
            ));
        };
        if source_fingerprints != expected_source_fingerprints {
            return Err(SessionError::Evaluator(
                "owned SearchSource fingerprints do not match loaded source".into(),
            ));
        }
        for candidate_item in candidate.owned_items.values() {
            if !items.iter().any(|item| item == candidate_item) {
                return Err(SessionError::Evaluator(format!(
                    "owned SearchSource is missing candidate instance {}",
                    candidate_item.instance_id
                )));
            }
        }
        config.search_source = source;
        config.initial_candidate = Some(candidate.clone());
        self.improve_with_options(config, options)
    }

    /// Delegate discovery to the existing diverse-search operation.
    pub fn discover(
        &self,
        config: &gd_search::search::SearchConfig,
        diverse: &gd_search::diverse::DiverseConfig,
    ) -> Result<gd_search::diverse::DiverseOutcome, SessionError> {
        self.validate_search_context(config)?;
        let ev = self.runtime.fork_evaluator();
        let items = ev.items;
        let policy_override = (config.policy.is_none())
            .then_some(self.policy.as_ref())
            .flatten();
        let outcome = gd_search::diverse::run_diverse_search_with_policy(
            config,
            &ev,
            items,
            diverse,
            policy_override,
        )
        .map_err(SessionError::Evaluator)?;
        for entry in outcome
            .discovered
            .entries()
            .iter()
            .chain(outcome.compacted.entries().iter())
        {
            self.validate_build(&entry.build)?;
        }
        Ok(outcome)
    }

    /// Delegate discovery to an explicit operation-owned chain portfolio.
    /// This keeps product preference selection below the session boundary
    /// while preserving the same context and policy validation as discover.
    pub fn discover_with_chains(
        &self,
        config: &gd_search::search::SearchConfig,
        diverse: &gd_search::diverse::DiverseConfig,
        chains: Vec<gd_search::diverse::ChainSpec>,
    ) -> Result<gd_search::diverse::DiverseOutcome, SessionError> {
        self.discover_with_chains_control(
            config,
            diverse,
            chains,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
    }

    /// Discover with an application-owned stop signal. Search and archive
    /// validation remain the same as the ordinary session operation.
    pub fn discover_with_chains_control(
        &self,
        config: &gd_search::search::SearchConfig,
        diverse: &gd_search::diverse::DiverseConfig,
        chains: Vec<gd_search::diverse::ChainSpec>,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<gd_search::diverse::DiverseOutcome, SessionError> {
        self.discover_with_chains_control_and_progress(config, diverse, chains, stop, None)
    }

    /// Discover with explicit stop and coarse portfolio progress reporting.
    pub fn discover_with_chains_control_and_progress(
        &self,
        config: &gd_search::search::SearchConfig,
        diverse: &gd_search::diverse::DiverseConfig,
        chains: Vec<gd_search::diverse::ChainSpec>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        progress: Option<Arc<std::sync::Mutex<Option<gd_search::diverse::PortfolioProgress>>>>,
    ) -> Result<gd_search::diverse::DiverseOutcome, SessionError> {
        self.validate_search_context(config)?;
        let ev = self.runtime.fork_evaluator();
        let items = ev.items;
        let policy_override = (config.policy.is_none())
            .then_some(self.policy.as_ref())
            .flatten();
        let outcome =
            gd_search::diverse::run_diverse_search_with_policy_and_chains_and_stop_progress(
                config,
                &ev,
                items,
                diverse,
                Some(chains),
                policy_override,
                stop,
                progress,
            )
            .map_err(SessionError::Evaluator)?;
        for entry in outcome
            .discovered
            .entries()
            .iter()
            .chain(outcome.compacted.entries().iter())
        {
            self.validate_build(&entry.build)?;
        }
        Ok(outcome)
    }
}

fn set_slot(map: &mut std::collections::HashMap<Slot, String>, slot: Slot, path: Option<String>) {
    match path {
        Some(path) => {
            map.insert(slot, path);
        }
        None => {
            map.remove(&slot);
        }
    }
}

/// Validate every compatibility field of a rotation configuration. The
/// rotation crate intentionally lets a typed profile override legacy fields
/// at scheduling time; the session boundary still validates both sets so a
/// malformed caller value cannot be hidden by that precedence rule.
fn validate_rotation_config(rotation: &RotationConfig) -> Result<(), String> {
    if let Some(profile) = &rotation.execution_profile {
        profile.validate()?;
    }
    if !rotation.duration_seconds.is_finite() || rotation.duration_seconds <= 0.0 {
        return Err("duration_seconds must be a positive finite number".into());
    }
    if !rotation.movement_uptime_loss.is_finite()
        || !(0.0..1.0).contains(&rotation.movement_uptime_loss)
    {
        return Err("movement_uptime_loss must be finite and in [0, 1)".into());
    }
    if rotation.movement_uptime_loss > 0.0 && rotation.movement_pause_seconds <= 0.0 {
        return Err("movement_pause_seconds must be positive when movement_uptime_loss > 0".into());
    }
    if rotation
        .max_actions_per_minute
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err("max_actions_per_minute must be a positive finite number".into());
    }
    Ok(())
}

fn validate_target(target: &TargetProfile) -> Result<(), SessionError> {
    if target.resists.iter().any(|value| !value.is_finite()) {
        return Err(SessionError::InvalidContext {
            field: "resists",
            message: "all resistance values must be finite".into(),
        });
    }
    if !target.da.is_finite() || target.da < 0.0 {
        return Err(SessionError::InvalidContext {
            field: "da",
            message: format!("must be finite and non-negative (got {})", target.da),
        });
    }
    if !target.armor.is_finite() || target.armor < 0.0 {
        return Err(SessionError::InvalidContext {
            field: "armor",
            message: format!("must be finite and non-negative (got {})", target.armor),
        });
    }
    if !target.absorption.is_finite() || !(0.0..=100.0).contains(&target.absorption) {
        return Err(SessionError::InvalidContext {
            field: "absorption",
            message: format!("must be finite and in 0-100 (got {})", target.absorption),
        });
    }
    if !target.pack_size.is_finite() || target.pack_size < 1.0 {
        return Err(SessionError::InvalidContext {
            field: "pack_size",
            message: format!("must be finite and at least 1 (got {})", target.pack_size),
        });
    }
    if !target.pack_radius.is_finite() || target.pack_radius <= 0.0 {
        return Err(SessionError::InvalidContext {
            field: "pack_radius",
            message: format!("must be finite and positive (got {})", target.pack_radius),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use gd_model::clear::ClearMeta;
    use gd_model::devotions::DevotionDb;
    use gd_model::inventory::{InventorySource, OwnedItemInstance};
    use gd_model::items::{Classification, Item, ItemDb};
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;

    fn tree(id: u8) -> ClassTree {
        ClassTree {
            id,
            name: format!("class-{id}"),
            mastery: Skill {
                path: format!("mastery-{id}"),
                type_name: String::new(),
                name: String::new(),
                tier: 0,
                mastery_req: 0,
                max_level: 50,
                ultimate: 50,
                links: Vec::new(),
                modifiers: Vec::new(),
                conversions: Vec::new(),
                level_stats: vec![Vec::new()],
                pet_debuff: None,
                exclusive: false,
                rr_freezebound: false,
                charge_level: 0,
                cast_time_seconds: 0.0,
                cast_time_default: 0.0,
                pet_spawn: None,
                granted_attack: None,
                sub_skill: None,
                name_tag: None,
                clear_meta: ClearMeta::default(),
                cooldown_seconds: 0.0,
                mana_cost: 0.0,
                duration_seconds: 0.0,
                targeting_mode_point: false,
                has_debuff_fields: false,
                has_defensive_fields: false,
                damage_payload_levels: vec![],
                is_charge_skill: false,
            },
            skills: Vec::new(),
        }
    }

    fn assert_complete_result_identity(expected: &BuildResult, actual: &BuildResult, label: &str) {
        // BuildResult intentionally does not implement PartialEq because it
        // contains model reports whose equality is not part of the public
        // evaluator contract. Debug output covers every field, including
        // provenance/report vectors, and therefore makes this an exact
        // fixture-level identity check rather than a DPS-only assertion.
        assert_eq!(
            format!("{expected:?}"),
            format!("{actual:?}"),
            "complete BuildResult mismatch for {label}"
        );
    }

    fn add_identity_ring(model: &mut gd_search::bench::SyntheticModel) {
        let path = "fixture_ring".to_string();
        model.items.items.push(Item {
            id: 0,
            path: path.clone(),
            type_name: "Armor_Jewelry_Ring".into(),
            name: path.clone(),
            slot: Slot::Ring1,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: vec![("main".into(), 1)],
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        });
        model.items.by_path.insert(path, 0);
        model.items.by_slot[gd_model::items::slot_index(Slot::Ring1)].push(0);
        model.items.by_slot[gd_model::items::slot_index(Slot::Ring2)].push(0);
        let mut plain = model.items.items[0].clone();
        plain.id = 1;
        plain.path = "fixture_ring_plain".into();
        plain.name = plain.path.clone();
        plain.skill_bonuses.clear();
        model.items.items.push(plain);
        model.items.by_path.insert("fixture_ring_plain".into(), 1);
        model.items.by_slot[gd_model::items::slot_index(Slot::Ring1)].push(1);
        model.items.by_slot[gd_model::items::slot_index(Slot::Ring2)].push(1);

        // Keep the fixture small, but give every typed gear mutation a real
        // record to resolve.  The validator checks these pools and their
        // applicability, so a test that only writes arbitrary strings would
        // not exercise the session boundary.
        let mut addon = model.items.items[0].clone();
        addon.path = "fixture_augment".into();
        addon.augment_slots = vec![("ring".into(), true)];
        model.items.augments.push(addon.clone());
        model.items.augment_by_path.insert(addon.path.clone(), 0);
        addon.path = "fixture_component".into();
        model.items.components.push(addon.clone());
        model.items.component_by_path.insert(addon.path.clone(), 0);

        let mut prefix = model.items.items[0].clone();
        prefix.path = "records/items/lootaffixes/prefix/fixture_prefix.dbr".into();
        model.items.prefixes.push(prefix.clone());
        model
            .items
            .affix_by_path
            .insert(prefix.path.clone(), (0, 0));
        let mut suffix = prefix;
        suffix.path = "records/items/lootaffixes/suffix/fixture_suffix.dbr".into();
        model.items.suffixes.push(suffix.clone());
        model
            .items
            .affix_by_path
            .insert(suffix.path.clone(), (1, 0));
        let mut ascended = suffix;
        ascended.path = "records/items/lootaffixes/ascended/fixture.dbr".into();
        model.items.prefixes.push(ascended.clone());
        model
            .items
            .affix_by_path
            .insert(ascended.path.clone(), (0, 1));
        model.items.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/accessory_ring_fixture.dbr".into(),
            vec!["records/items/lootaffixes/prefix/fixture_prefix.dbr".into()],
        );
        model.items.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/accessory_ring_fixture.dbr".into(),
            vec!["records/items/lootaffixes/suffix/fixture_suffix.dbr".into()],
        );
        let ascended_table = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_accessory_mastery05b.dbr";
        model
            .items
            .relic_bonus_tables
            .insert(ascended_table.into(), vec![ascended.path]);
        model.items.ascended_tables.insert(
            ascended_table.into(),
            gd_model::items::AscendedTableRule {
                tier: gd_model::items::AscendedTier::Common,
                families: vec![gd_model::items::AscendedFamily::Accessory],
            },
        );

        let mut relic = model.items.items[0].clone();
        relic.id = model.items.items.len() as u32;
        relic.path = "fixture_relic".into();
        relic.type_name = "ItemRelic".into();
        relic.slot = Slot::Relic;
        let bonus_table = "records/items/lootaffixes/completionrelics/fixture_bonus.dbr";
        relic.links = vec![("bonusTableName".into(), bonus_table.into())];
        model.items.items.push(relic);
        model.items.by_path.insert("fixture_relic".into(), 2);
        model.items.by_slot[gd_model::items::slot_index(Slot::Relic)].push(2);
        let bonus = "records/items/lootaffixes/completionrelics/fixture_bonus_leaf.dbr";
        let mut bonus_item = model.items.items[0].clone();
        bonus_item.path = bonus.into();
        model.items.relic_bonuses.push(bonus_item);
        model
            .items
            .relic_bonus_tables
            .insert(bonus_table.into(), vec![bonus.into()]);

        let star = "fixture_star".to_string();
        model
            .constellations
            .insert("fixture_constellation".into(), vec![star.clone()]);
        model.star_stats.insert(star, Vec::new());
        model
            .affinity
            .insert("fixture_constellation".into(), [(0.0, 0.0); 5]);
    }

    #[test]
    fn complete_static_identity_and_build_delta_mutation_parity() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let standalone = instance.evaluator();
        let expected =
            standalone.evaluate_target(&build, build.main_skill.as_deref(), &instance.target, &cfg);
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        assert_complete_result_identity(&expected, &session.evaluate().unwrap(), "baseline");

        let cases = [
            ("attributes", Mutation::Attributes([1, 2, 3])),
            (
                "skill",
                Mutation::Skill {
                    path: "alt".into(),
                    points: 1,
                },
            ),
            ("devotion", Mutation::DevotionStars(Vec::new())),
            (
                "base gear",
                Mutation::GearItem {
                    slot: Slot::Ring1,
                    path: Some("fixture_ring_plain".into()),
                },
            ),
            (
                "gear +skill",
                Mutation::GearItem {
                    slot: Slot::Ring1,
                    path: Some("fixture_ring".into()),
                },
            ),
            (
                "addon",
                Mutation::Component {
                    slot: Slot::Ring1,
                    path: None,
                },
            ),
            ("main skill", Mutation::MainSkill(Some("alt".into()))),
        ];
        for (label, mutation) in cases {
            let old = session.current().clone();
            let old_cfg = CharConfig::from_allocations(old.level, old.attributes, old.mastery);
            let candidate = session.apply_to_build(old.clone(), &mutation).unwrap();
            let mut delta = gd_evaluator::delta::BuildDelta::new(&standalone, old, old_cfg);
            match &mutation {
                Mutation::Attributes(v) => delta.set_attributes(*v),
                Mutation::Skill { path, points } => delta.set_skill_points(path, *points),
                Mutation::DevotionStars(v) => delta.set_stars(v.clone()),
                Mutation::GearItem { slot, path } => delta.set_gear_item(*slot, path.clone()),
                Mutation::Component { slot, path } => delta.set_gear_component(*slot, path.clone()),
                Mutation::MainSkill(path) => delta.set_main_skill(path.clone()),
                _ => unreachable!("test mutation not covered by BuildDelta"),
            }
            let delta_build = delta.into_build();
            assert_eq!(candidate, delta_build, "BuildDelta parity for {label}");
            let candidate_cfg = CharConfig::from_allocations(
                delta_build.level,
                delta_build.attributes,
                delta_build.mastery,
            );
            let expected = standalone.evaluate_target(
                &delta_build,
                delta_build.main_skill.as_deref(),
                &instance.target,
                &candidate_cfg,
            );
            session.apply(mutation).unwrap();
            let actual = session.evaluate().unwrap();
            assert_complete_result_identity(&expected, &actual, label);
        }
    }

    #[test]
    fn every_typed_mutation_matches_a_fresh_standalone_evaluator() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([
                    (Slot::Ring1, "fixture_ring".into()),
                    (Slot::Relic, "fixture_relic".into()),
                ]),
                prefix: HashMap::from([(
                    Slot::Ring1,
                    "records/items/lootaffixes/prefix/fixture_prefix.dbr".into(),
                )]),
                suffix: HashMap::from([(
                    Slot::Ring1,
                    "records/items/lootaffixes/suffix/fixture_suffix.dbr".into(),
                )]),
                ascended: HashMap::from([(
                    Slot::Ring1,
                    "records/items/lootaffixes/ascended/fixture.dbr".into(),
                )]),
                component: HashMap::from([(Slot::Ring1, "fixture_component".into())]),
                augment: HashMap::from([(Slot::Ring1, "fixture_augment".into())]),
                relic_bonus: Some(
                    "records/items/lootaffixes/completionrelics/fixture_bonus_leaf.dbr".into(),
                ),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();

        let cases = [
            Mutation::Classes([2, 1]),
            Mutation::Mastery {
                index: 1,
                points: 4,
            },
            Mutation::Attributes([1, 2, 3]),
            Mutation::Skill {
                path: "alt".into(),
                points: 2,
            },
            Mutation::Constellations(vec!["fixture_constellation".into()]),
            Mutation::DevotionStars(vec!["fixture_star".into()]),
            Mutation::GearItem {
                slot: Slot::Ring1,
                path: Some("fixture_ring_plain".into()),
            },
            Mutation::Prefix {
                slot: Slot::Ring1,
                path: None,
            },
            Mutation::Suffix {
                slot: Slot::Ring1,
                path: None,
            },
            Mutation::Ascended {
                slot: Slot::Ring1,
                path: None,
            },
            Mutation::Component {
                slot: Slot::Ring1,
                path: None,
            },
            Mutation::Augment {
                slot: Slot::Ring1,
                path: None,
            },
            Mutation::RelicBonus(None),
            Mutation::MainSkill(Some("alt".into())),
        ];
        for mutation in cases {
            let old = session.current().clone();
            let candidate = session.apply_to_build(old.clone(), &mutation).unwrap();
            let old_cfg = CharConfig::from_allocations(old.level, old.attributes, old.mastery);
            let mut delta =
                gd_evaluator::delta::BuildDelta::new(session.runtime().evaluator(), old, old_cfg);
            apply_mutation(&mut delta, &mutation).unwrap();
            let mut delta_build = delta.into_build();
            if matches!(
                &mutation,
                Mutation::Constellations(_) | Mutation::DevotionStars(_)
            ) {
                delta_build.devotions = candidate.devotions.clone();
            }
            assert_eq!(
                candidate, delta_build,
                "BuildDelta parity for typed mutation"
            );
            session.apply(mutation).unwrap();
            let cfg = CharConfig::from_allocations(
                candidate.level,
                candidate.attributes,
                candidate.mastery,
            );
            let expected = instance.evaluator().evaluate_target(
                &candidate,
                candidate.main_skill.as_deref(),
                &instance.target,
                &cfg,
            );
            assert_complete_result_identity(
                &expected,
                &session.evaluate().unwrap(),
                "typed mutation",
            );
        }
    }

    #[test]
    fn session_rejects_passive_main_action_but_allows_blank_builds() {
        let mut first = tree(1);
        let mut passive = first.mastery.clone();
        passive.path = "records/skills/playerclass01/passive.dbr".into();
        passive.name = "Passive".into();
        passive.type_name = "Skill_Passive".into();
        first.skills.push(passive);
        let trees = vec![first, tree(2)];
        let items = ItemDb::default();
        let devotions = DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        };
        let vocab = StatVocab::default();
        let blank = Build {
            classes: [1, 2],
            level: 1,
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::from_model(
            &trees,
            &items,
            &devotions,
            &vocab,
            0,
            RollMode::Nominal,
            &blank,
        )
        .unwrap();
        let mut session =
            EvaluationSession::new(&mut runtime, blank.clone(), SessionContext::default(), None)
                .unwrap();
        session
            .evaluate()
            .expect("a blank build remains inspectable");
        assert!(matches!(
            session.set_main_skill(Some("records/skills/playerclass01/passive.dbr".into())),
            Err(SessionError::Evaluator(_))
        ));
        assert_eq!(session.current().main_skill, None);
        drop(session);

        let mut invalid_baseline = blank;
        invalid_baseline.main_skill = Some("records/skills/playerclass01/passive.dbr".into());
        assert!(matches!(
            EvaluationSession::new(
                &mut runtime,
                invalid_baseline,
                SessionContext::default(),
                None
            ),
            Err(SessionError::Evaluator(_))
        ));
    }

    #[test]
    fn target_context_validation_matches_cli_bounds() {
        let trees = vec![tree(1), tree(2)];
        let items = ItemDb::default();
        let devotions = DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        };
        let vocab = StatVocab::default();
        let build = Build {
            classes: [1, 2],
            level: 1,
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::from_model(
            &trees,
            &items,
            &devotions,
            &vocab,
            0,
            RollMode::Nominal,
            &build,
        )
        .unwrap();
        let invalid = [
            (
                "da",
                TargetProfile {
                    da: -1.0,
                    ..TargetProfile::default()
                },
            ),
            (
                "armor",
                TargetProfile {
                    armor: f32::INFINITY,
                    ..TargetProfile::default()
                },
            ),
            (
                "absorption",
                TargetProfile {
                    absorption: 100.1,
                    ..TargetProfile::default()
                },
            ),
            (
                "resists",
                TargetProfile {
                    resists: [f32::NAN; gd_model::damage::N_TYPES],
                    ..TargetProfile::default()
                },
            ),
            (
                "pack_size",
                TargetProfile {
                    pack_size: 0.0,
                    ..TargetProfile::default()
                },
            ),
            (
                "pack_radius",
                TargetProfile {
                    pack_radius: f32::INFINITY,
                    ..TargetProfile::default()
                },
            ),
        ];
        for (field, target) in invalid {
            assert!(matches!(
                EvaluationSession::new(
                    &mut runtime,
                    build.clone(),
                    SessionContext {
                        target,
                        ..SessionContext::default()
                    },
                    None,
                ),
                Err(SessionError::InvalidContext { field: actual, .. }) if actual == field
            ));
        }
        let mut session =
            EvaluationSession::new(&mut runtime, build, SessionContext::default(), None).unwrap();
        assert!(matches!(
            session.set_target(TargetProfile {
                absorption: -0.1,
                ..TargetProfile::default()
            }),
            Err(SessionError::InvalidContext {
                field: "absorption",
                ..
            })
        ));
        assert!(matches!(
            session.set_target(TargetProfile {
                pack_size: 0.5,
                ..TargetProfile::default()
            }),
            Err(SessionError::InvalidContext {
                field: "pack_size",
                ..
            })
        ));
    }

    #[test]
    fn constructor_validates_the_complete_execution_context() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let invalid_profile = gd_evaluator::ensemble::ExecutionSpec {
            name: "invalid".into(),
            profile: ExecutionProfile {
                duration_seconds: 0.0,
                ..ExecutionProfile::default()
            },
            weight: 1.0,
        };
        assert!(matches!(
            EvaluationSession::new(
                &mut runtime,
                build.clone(),
                SessionContext {
                    execution: Some(ExecutionProfile {
                        duration_seconds: 0.0,
                        ..ExecutionProfile::default()
                    }),
                    execution_profiles: vec![invalid_profile.clone()],
                    ..SessionContext::default()
                },
                None,
            ),
            Err(SessionError::Context(_))
        ));
        assert!(matches!(
            EvaluationSession::new(
                &mut runtime,
                build,
                SessionContext {
                    execution: Some(ExecutionProfile::default()),
                    execution_profiles: vec![invalid_profile],
                    ..SessionContext::default()
                },
                None,
            ),
            Err(SessionError::Context(_))
        ));

        let mut invalid_rotation = RotationConfig::for_profile(ExecutionProfile::default());
        invalid_rotation.duration_seconds = 0.0;
        assert!(matches!(
            EvaluationSession::new(
                &mut runtime,
                Build::default(),
                SessionContext {
                    rotation: Some(invalid_rotation),
                    ..SessionContext::default()
                },
                None,
            ),
            Err(SessionError::InvalidContext {
                field: "rotation",
                ..
            })
        ));

        assert!(matches!(
            EvaluationSession::new(
                &mut runtime,
                Build::default(),
                SessionContext {
                    execution: Some(ExecutionProfile::default()),
                    rotation: Some(RotationConfig::default()),
                    ..SessionContext::default()
                },
                None,
            ),
            Err(SessionError::InvalidContext {
                field: "execution/rotation",
                ..
            })
        ));
    }

    #[test]
    fn gear_plus_skill_changes_invalidate_the_skill_fold() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let _ = session.evaluate().unwrap();
        let plain = session
            .set_gear_item(Slot::Ring1, Some("fixture_ring_plain".into()))
            .unwrap();
        assert!(plain.gear);
        assert!(!plain.skills);
        let with_skill = session
            .set_gear_item(Slot::Ring1, Some("fixture_ring".into()))
            .unwrap();
        assert!(with_skill.gear && with_skill.skills);
        let without_skill = session
            .set_gear_item(Slot::Ring1, Some("fixture_ring_plain".into()))
            .unwrap();
        assert!(without_skill.gear && without_skill.skills);
    }

    #[test]
    fn repeated_session_evaluation_reuses_existing_work_and_typed_changes_recompute() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        runtime.evaluator().cache.enable_work_meter();
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let before = session.runtime().evaluator().cache.work_snapshot();
        let _ = session.evaluate().unwrap();
        let first = session.runtime().evaluator().cache.work_snapshot();
        assert!(first.full_evaluator_requests > before.full_evaluator_requests);
        let _ = session.evaluate().unwrap();
        let second = session.runtime().evaluator().cache.work_snapshot();
        assert_eq!(
            second, first,
            "session repeat should be served by its existing cache"
        );

        session.set_attributes([1, 0, 0]).unwrap();
        let _ = session.evaluate().unwrap();
        let after_attributes = session.runtime().evaluator().cache.work_snapshot();
        assert!(after_attributes.full_evaluator_requests > second.full_evaluator_requests);

        session
            .set_target(TargetProfile {
                da: instance.target.da + 1.0,
                ..instance.target
            })
            .unwrap();
        let _ = session.evaluate().unwrap();
        let after_target = session.runtime().evaluator().cache.work_snapshot();
        assert!(after_target.full_evaluator_requests > after_attributes.full_evaluator_requests);

        session
            .set_execution_profile(Some(ExecutionProfile::preset("rotation-perfect").unwrap()))
            .unwrap();
        let _ = session.evaluate().unwrap();
        let after_execution = session.runtime().evaluator().cache.work_snapshot();
        assert!(after_execution.rotation_evaluations > after_target.rotation_evaluations);
    }

    #[test]
    fn imported_roll_identity_survives_changed_gear_and_named_comparison() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let model = instance.synthetic.as_ref().unwrap();
        let devotions = DevotionDb {
            constellations: model.constellations.clone(),
            names: model.devotion_names.clone(),
            star_stats: model.star_stats.clone(),
            affinity: model.affinity.clone(),
            procs: model.procs.clone(),
        };
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Ring1, "fixture_ring".into())]),
                ..Default::default()
            },
            rolls: BTreeMap::from([("Ring 1".into(), SlotRollSeeds::default())]),
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let standalone = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &devotions,
            &model.vocab,
            0xfeed_beef,
            RollMode::Imported,
            &build,
        )
        .unwrap();
        assert_eq!(standalone.data_fingerprint(), 0xfeed_beef);
        assert_eq!(standalone.evaluator.imported_slot_rolls.len(), 1);
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let expected = standalone.evaluator().evaluate_target(
            &build,
            build.main_skill.as_deref(),
            &instance.target,
            &cfg,
        );

        let mut runtime = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &devotions,
            &model.vocab,
            0xfeed_beef,
            RollMode::Imported,
            &build,
        )
        .unwrap();
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        assert_complete_result_identity(&expected, &session.evaluate().unwrap(), "imported");
        let original_rolls = session.current().rolls.clone();
        // An equipped item without a seed is a valid BuildSpec input: it
        // means nominal stats. The session must not accidentally retain the
        // baseline's imported map while evaluating that candidate.
        session.replace_imported_rolls(BTreeMap::new()).unwrap();
        assert!(session.runtime().evaluator.imported_slot_rolls.is_empty());
        session
            .replace_imported_rolls(original_rolls.clone())
            .unwrap();
        assert_eq!(session.current().rolls, original_rolls);
        for mutation in [
            Mutation::Prefix {
                slot: Slot::Ring1,
                path: Some("missing-prefix".into()),
            },
            Mutation::Suffix {
                slot: Slot::Ring1,
                path: Some("missing-suffix".into()),
            },
            Mutation::Component {
                slot: Slot::Ring1,
                path: Some("missing-component".into()),
            },
            Mutation::Augment {
                slot: Slot::Ring1,
                path: Some("missing-augment".into()),
            },
            Mutation::RelicBonus(Some("missing-relic-bonus".into())),
        ] {
            assert!(matches!(
                session.apply(mutation),
                Err(SessionError::Structural(_))
            ));
            assert_eq!(session.runtime().evaluator.imported_slot_rolls.len(), 1);
        }

        let candidate = Build {
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Ring1, "fixture_ring_plain".into())]),
                ..Default::default()
            },
            rolls: BTreeMap::from([("Ring 1".into(), SlotRollSeeds::default())]),
            ..build.clone()
        };
        let candidate_revision = session.revisions();
        let named = session
            .compare_named("removed-ring", candidate.clone())
            .unwrap()
            .clone();
        assert_eq!(named.current_revision, candidate_revision);
        assert!(!named.stale);
        assert_ne!(named.delta.current_hash, named.delta.candidate_hash);
        assert!(!named.delta.confidence.absolute.is_empty());
        let candidate_cfg =
            CharConfig::from_allocations(candidate.level, candidate.attributes, candidate.mastery);
        let candidate_runtime = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &devotions,
            &model.vocab,
            0xfeed_beef,
            RollMode::Imported,
            &candidate,
        )
        .unwrap();
        let expected_candidate = candidate_runtime.evaluator().evaluate_target(
            &candidate,
            candidate.main_skill.as_deref(),
            &instance.target,
            &candidate_cfg,
        );
        assert_complete_result_identity(
            &expected_candidate,
            &named.candidate,
            "changed equipped item",
        );
        let point = |build: &Build, result: &BuildResult| {
            let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
            gd_search::archive::archive_point(
                session.runtime().evaluator(),
                build,
                build.main_skill.as_deref(),
                &cfg,
                None,
                result.dps_total(),
                &result.metrics,
                result.sheet.energy_regen,
                result.energy_cost_per_sec,
                result.sheet.life,
            )
        };
        let expected_delta = gd_search::delta::ActionableDelta::from_evaluated(
            session.runtime().evaluator(),
            &session.current,
            &named.baseline,
            point(&session.current, &named.baseline),
            &candidate,
            &named.candidate,
            point(&candidate, &named.candidate),
            None,
            None,
            session.current.main_skill.as_deref(),
            candidate.main_skill.as_deref(),
        );
        assert_eq!(named.delta, expected_delta);
        session.set_gear_item(Slot::Ring1, None).unwrap();
        assert!(session.runtime().evaluator.imported_slot_rolls.is_empty());
        assert!(session.comparisons()["removed-ring"].stale);

        session
            .set_gear_item(Slot::Ring1, Some("fixture_ring".into()))
            .unwrap();
        let rolls = BTreeMap::from([(
            "Ring 1".into(),
            SlotRollSeeds {
                item_seed: 7,
                ..SlotRollSeeds::default()
            },
        )]);
        session.replace_imported_rolls(rolls.clone()).unwrap();
        assert_eq!(session.current().rolls, rolls);
        assert_eq!(session.runtime().evaluator.imported_slot_rolls.len(), 1);
        let candidate_cfg = CharConfig::from_allocations(
            session.current().level,
            session.current().attributes,
            session.current().mastery,
        );
        let direct = EvaluationRuntime::from_model(
            &model.trees,
            &model.items,
            &devotions,
            &model.vocab,
            0xfeed_beef,
            RollMode::Imported,
            session.current(),
        )
        .unwrap();
        let expected_rolls = direct.evaluator().evaluate_target(
            session.current(),
            session.current().main_skill.as_deref(),
            &instance.target,
            &candidate_cfg,
        );
        assert_complete_result_identity(
            &expected_rolls,
            &session.evaluate().unwrap(),
            "imported roll replacement",
        );

        let mut improve_config =
            instance.search_config(std::time::Duration::from_secs(1), 91, false);
        improve_config.roll_mode = RollMode::Imported;
        assert!(matches!(
            session.improve(improve_config),
            Err(SessionError::UnsupportedOperation {
                operation: "improve"
            })
        ));
    }

    #[test]
    fn rotation_target_and_execution_configuration_have_standalone_parity() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let standalone = instance.evaluator();
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let target = TargetProfile {
            da: instance.target.da + 5.0,
            ..instance.target
        };
        let before_target = session.revisions();
        let target_revision = session.set_target(target).unwrap();
        assert!(target_revision.target);
        assert_eq!(session.revisions().character, before_target.character);
        assert_eq!(session.revisions().gear, before_target.gear);
        assert_eq!(session.revisions().skills, before_target.skills);
        assert_eq!(session.revisions().devotions, before_target.devotions);
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let expected_static =
            standalone.evaluate_target(&build, build.main_skill.as_deref(), &target, &cfg);
        assert_complete_result_identity(
            &expected_static,
            &session.evaluate().unwrap(),
            "target change",
        );

        let profile = ExecutionProfile::preset("rotation-perfect").unwrap();
        let before_execution = session.revisions();
        let rotation_revision = session
            .set_execution_profile(Some(profile.clone()))
            .unwrap();
        assert!(rotation_revision.execution && rotation_revision.rotation);
        assert_eq!(session.revisions().character, before_execution.character);
        assert_eq!(session.revisions().gear, before_execution.gear);
        assert_eq!(session.revisions().skills, before_execution.skills);
        assert_eq!(session.revisions().devotions, before_execution.devotions);
        let expected_rotation = gd_rotation::evaluate_rotation_targets(
            &standalone,
            &build,
            build.main_skill.as_deref(),
            &[target],
            &cfg,
            &gd_rotation::RotationConfig::for_profile(profile),
        )
        .into_iter()
        .next()
        .unwrap();
        assert_complete_result_identity(
            &expected_rotation,
            &session.evaluate().unwrap(),
            "execution rotation",
        );

        let invalid_profile = gd_evaluator::ensemble::ExecutionSpec {
            name: "invalid".into(),
            profile: ExecutionProfile {
                duration_seconds: 0.0,
                ..ExecutionProfile::default()
            },
            weight: 1.0,
        };
        assert!(matches!(
            session.set_execution_configuration(vec![invalid_profile], None, None, None, None,),
            Err(SessionError::Context(_))
        ));
        let execution = gd_evaluator::ensemble::ExecutionSpec::preset("rotation-perfect");
        let execution = vec![execution.unwrap()];
        session
            .set_execution_configuration(
                execution.clone(),
                Some(gd_evaluator::ensemble::Aggregation::WorstProfile),
                Some("celestial".into()),
                Some("rotation-perfect".into()),
                Some(0.5),
            )
            .unwrap();
        let mut operation = instance.search_config(std::time::Duration::from_secs(1), 17, true);
        operation.execution_profiles = execution;
        operation.execution_aggregation = Some(gd_evaluator::ensemble::Aggregation::WorstProfile);
        operation.execution_primary_target = Some("celestial".into());
        operation.execution_primary = Some("rotation-perfect".into());
        operation.execution_floor = Some(0.5);
        let mismatch = session.discover(
            &operation,
            &gd_search::diverse::DiverseConfig {
                chain_count: 1,
                workers: 1,
                ..Default::default()
            },
        );
        assert!(matches!(
            mismatch,
            Err(SessionError::OperationMismatch { .. })
        ));
    }

    #[test]
    fn complete_rotation_config_preserves_direct_rotation_identity() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let profile = ExecutionProfile::preset("practical").unwrap();
        let rotation = RotationConfig {
            duration_seconds: 12.0,
            max_actions_per_minute: Some(77.0),
            movement_uptime_loss: 0.2,
            movement_pause_seconds: 0.75,
            priority: vec![instance.main_skill.clone()],
            execution_profile: Some(profile),
            energy_model: gd_rotation::EnergyModel::AverageRate,
            rng_seed: 12345,
            use_filler: false,
        };
        let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
        let standalone = instance.evaluator();
        let expected = gd_rotation::evaluate_rotation_targets(
            &standalone,
            &build,
            build.main_skill.as_deref(),
            &[instance.target],
            &cfg,
            &rotation,
        )
        .into_iter()
        .next()
        .unwrap();

        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                rotation: Some(rotation.clone()),
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        assert_complete_result_identity(&expected, &session.evaluate().unwrap(), "custom rotation");
        let assumptions = session.assumptions();
        assert_eq!(assumptions.target, instance.target);
        assert_eq!(assumptions.rotation, Some(rotation.clone()));
        assert_eq!(assumptions.execution, None);
        assert_eq!(assumptions.roll_mode, RollMode::Nominal);
        assert_eq!(
            assumptions.roll_identity,
            gd_evaluator::hashes::roll_identity_hash(
                RollMode::Nominal,
                &session.runtime().evaluator().imported_slot_rolls
            )
        );
        assert!(assumptions.execution_profiles.is_empty());
        assert_eq!(assumptions.execution_aggregation, None);
        assert_eq!(assumptions.execution_primary_target, None);
        assert_eq!(assumptions.execution_primary, None);
        assert_eq!(assumptions.execution_floor, None);
        assert_eq!(assumptions.compiled_policy, None);
        assert_eq!(assumptions.policy_change_budgets, None);
        assert_eq!(
            assumptions.data_fingerprint,
            session.runtime().data_fingerprint()
        );
        assert_eq!(
            assumptions.evaluator_semantic_identity,
            gd_evaluator::hashes::semantics_identity_hash(assumptions.data_fingerprint)
        );

        let changed = RotationConfig {
            rng_seed: rotation.rng_seed + 1,
            ..rotation
        };
        let invalidation = session.set_rotation_config(Some(changed)).unwrap();
        assert!(invalidation.rotation);
        assert!(!invalidation.character);
        assert!(!invalidation.gear);
        assert!(!invalidation.skills);
        assert!(!invalidation.devotions);
        assert!(!invalidation.execution);
        session
            .set_execution_profile(Some(ExecutionProfile::preset("rotation-perfect").unwrap()))
            .unwrap();
        assert!(session.context().rotation.is_none());
        assert_eq!(
            session.context().execution,
            ExecutionProfile::preset("rotation-perfect")
        );
    }

    #[test]
    fn improve_delegation_matches_search_engine_on_deterministic_fixture() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let mut session_config =
            instance.search_config(std::time::Duration::from_secs(1), 23, false);
        session_config.budget_evals = Some(100);
        // Deliberately supply conflicting operation fields. The session's
        // current Build is authoritative for these inputs.
        session_config.classes = [2, 1];
        session_config.level = 1;
        session_config.main_skill = Some("alt".into());
        let session_outcome = session.improve(session_config).unwrap();
        // SearchOutcome already exposes the merged telemetry contract; the
        // session returns it directly instead of wrapping it in a new schema.
        let _: gd_evaluator::cache::WorkSnapshot = session_outcome.work;
        if let Some(stats) = &session_outcome.alns_stats {
            let _ = stats.joint_actions.as_ref();
        }

        let mut direct_config =
            instance.search_config(std::time::Duration::from_secs(1), 23, false);
        direct_config.budget_evals = Some(100);
        direct_config.classes = build.classes;
        direct_config.level = build.level;
        direct_config.main_skill = build.main_skill.clone();
        direct_config.initial_build = Some(build);
        direct_config.preserve_initial_build = true;
        let direct_evaluator = instance.evaluator();
        let items = direct_evaluator.items;
        let mut engine =
            gd_search::search::SearchEngine::try_new(direct_evaluator, direct_config).unwrap();
        let direct_outcome = engine.run(items);
        assert_eq!(session_outcome.builds.len(), direct_outcome.builds.len());
        assert_eq!(session_outcome.evals, direct_outcome.evals);
        assert_eq!(
            session_outcome.feasible_restarts,
            direct_outcome.feasible_restarts
        );
        for ((score_a, build_a, result_a), (score_b, build_b, result_b)) in session_outcome
            .builds
            .iter()
            .zip(direct_outcome.builds.iter())
        {
            assert_eq!(score_a, score_b);
            assert_eq!(build_a, build_b);
            assert_complete_result_identity(result_b, result_a, "improve delegation");
        }
    }

    #[test]
    fn candidate_session_evaluation_rejects_stale_source_fingerprint() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let candidate = CandidateBuild {
            build,
            owned_items: BTreeMap::new(),
            source_fingerprints: BTreeMap::from([(String::from("gdia"), String::from("fresh"))]),
        };
        let error = session
            .evaluate_candidate(
                &candidate,
                &BTreeMap::from([(String::from("gdia"), String::from("stale"))]),
            )
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Evaluator(message) if message.contains("fingerprint"))
        );
    }

    #[test]
    fn imported_session_improve_uses_candidate_aware_search_boundary() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let model = instance.synthetic.as_ref().unwrap();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Ring1, "fixture_ring".into())]),
                ..Default::default()
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let policy = gd_model::build_policy::CompiledBuildPolicy {
            gear: gd_model::build_policy::CompiledGearPolicy {
                base: BTreeMap::from([(
                    Slot::Ring1,
                    gd_model::build_policy::CompiledSlotBase::Frozen(Some("fixture_ring".into())),
                )]),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        runtime.evaluator.roll_mode = RollMode::Imported;
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            Some(policy.clone()),
        )
        .unwrap();
        let mut config = instance.search_config(std::time::Duration::from_millis(50), 17, false);
        config.roll_mode = RollMode::Imported;
        config.budget_evals = Some(2);
        config.locked_items = vec![gd_model::build_policy::LockSpec {
            fragment: "fixture_ring".into(),
            count: 1,
        }];
        config.policy = Some(policy);
        let source = InventorySource::Gdia {
            db_sha256: "session-source".into(),
            gdia_id: 17,
        };
        let candidate = CandidateBuild::from_owned_complete(
            build.clone(),
            BTreeMap::from([(
                Slot::Ring1,
                OwnedItemInstance {
                    instance_id: source.instance_id(),
                    source,
                    position: None,
                    base_record: "fixture_ring".into(),
                    prefix_record: String::new(),
                    suffix_record: String::new(),
                    modifier_record: String::new(),
                    transmute_record: String::new(),
                    component_record: String::new(),
                    relic_completion_bonus_record: String::new(),
                    augment_record: String::new(),
                    ascended_affix_record: String::new(),
                    ascended_affix_2h_record: String::new(),
                    item_seed: 0x1234,
                    component_seed: 0x5678,
                    augment_seed: 0x9abc,
                    seed_rerolls: 0,
                    affix_rerolls: 0,
                    stack_count: 1,
                },
            )]),
            BTreeMap::from([(String::from("gdia"), String::from("session-source"))]),
        )
        .unwrap();
        let mut mismatched = candidate.clone();
        mismatched.build.level += 1;
        assert!(matches!(
            session.improve_candidate(
                &mismatched,
                gd_search::search::SearchConfig::default(),
                &BTreeMap::from([(String::from("gdia"), String::from("session-source"))]),
                ImproveOptions::default(),
            ),
            Err(SessionError::OperationMismatch {
                field: "candidate_build"
            })
        ));
        let source_snapshot = gd_search::search::SearchSource::Owned {
            items: {
                let mut items = candidate.owned_items.values().cloned().collect::<Vec<_>>();
                let mut alternate = items[0].clone();
                alternate.source = InventorySource::Gdia {
                    db_sha256: "session-source".into(),
                    gdia_id: 18,
                };
                alternate.instance_id = alternate.source.instance_id();
                alternate.item_seed += 1;
                items.push(alternate);
                items
            },
            source_fingerprints: BTreeMap::from([(
                String::from("gdia"),
                String::from("session-source"),
            )]),
        };
        let outcome = session
            .improve_candidate_with_source(
                &candidate,
                config,
                source_snapshot,
                &BTreeMap::from([(String::from("gdia"), String::from("session-source"))]),
                ImproveOptions::default(),
            )
            .unwrap();
        assert_eq!(model.items.by_path.get("fixture_ring"), Some(&0));
        let returned = outcome
            .candidate_builds_aligned
            .first()
            .and_then(Option::as_ref)
            .expect("improve result retains exact candidate sidecar");
        assert_eq!(
            returned.owned_items[&Slot::Ring1].instance_id,
            candidate.owned_items[&Slot::Ring1].instance_id
        );
        assert_eq!(
            session
                .current_candidate()
                .and_then(|candidate| candidate.owned_items.get(&Slot::Ring1))
                .map(|item| item.instance_id.as_str()),
            Some("gdia:session-source:17")
        );
    }

    #[test]
    fn custom_rotation_is_required_and_compared_as_a_complete_search_identity() {
        use std::time::Duration;

        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let custom = RotationConfig {
            duration_seconds: 7.0,
            max_actions_per_minute: Some(73.0),
            movement_uptime_loss: 0.2,
            movement_pause_seconds: 0.75,
            priority: vec![instance.main_skill.clone()],
            execution_profile: None,
            energy_model: gd_rotation::EnergyModel::AverageRate,
            rng_seed: 0x1234,
            use_filler: false,
        };
        let context = SessionContext {
            target: instance.target,
            rotation: Some(custom.clone()),
            ..SessionContext::default()
        };

        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut improve_session =
            EvaluationSession::new(&mut runtime, build.clone(), context.clone(), None).unwrap();
        let mut improve_config = instance.search_config(Duration::from_millis(50), 23, false);
        improve_config.budget_evals = Some(4);
        improve_config.rotation = Some(custom.clone());
        assert!(improve_session.improve(improve_config).is_ok());

        let mut mismatch_fields = Vec::new();
        let mut changed = custom.clone();
        changed.priority.push("different-skill".into());
        mismatch_fields.push(changed);
        mismatch_fields.push(RotationConfig {
            energy_model: gd_rotation::EnergyModel::PerCast,
            ..custom.clone()
        });
        mismatch_fields.push(RotationConfig {
            rng_seed: custom.rng_seed + 1,
            ..custom.clone()
        });
        mismatch_fields.push(RotationConfig {
            use_filler: true,
            ..custom.clone()
        });
        mismatch_fields.push(RotationConfig {
            duration_seconds: custom.duration_seconds + 1.0,
            ..custom.clone()
        });
        mismatch_fields.push(RotationConfig {
            max_actions_per_minute: Some(74.0),
            ..custom.clone()
        });
        mismatch_fields.push(RotationConfig {
            movement_uptime_loss: 0.25,
            ..custom.clone()
        });
        for rotation in mismatch_fields {
            let mut config = instance.search_config(Duration::from_millis(50), 23, false);
            config.rotation = Some(rotation);
            assert!(matches!(
                improve_session.improve(config),
                Err(SessionError::OperationMismatch { field: "rotation" })
            ));
        }

        let mut discover_runtime = EvaluationRuntime::new(instance.evaluator());
        let discover_session =
            EvaluationSession::new(&mut discover_runtime, build, context, None).unwrap();
        let mut discover_config = instance.search_config(Duration::from_millis(50), 29, false);
        discover_config.budget_evals = Some(4);
        discover_config.rotation = Some(custom.clone());
        let diverse = gd_search::diverse::DiverseConfig {
            chain_count: 1,
            workers: 1,
            ..Default::default()
        };
        assert!(
            discover_session
                .discover(&discover_config, &diverse)
                .is_ok()
        );
        let mut mismatch = discover_config;
        mismatch.rotation = Some(RotationConfig {
            rng_seed: custom.rng_seed + 1,
            ..custom
        });
        assert!(matches!(
            discover_session.discover(&mismatch, &diverse),
            Err(SessionError::OperationMismatch { field: "rotation" })
        ));
    }

    #[test]
    fn no_op_and_target_invalidation_are_typed() {
        let trees = vec![tree(1), tree(2)];
        let items = ItemDb::default();
        let devotions = DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        };
        let vocab = StatVocab::default();
        let build = Build {
            classes: [1, 2],
            level: 1,
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::from_model(
            &trees,
            &items,
            &devotions,
            &vocab,
            0,
            RollMode::Nominal,
            &build,
        )
        .unwrap();
        let mut session =
            EvaluationSession::new(&mut runtime, build.clone(), SessionContext::default(), None)
                .unwrap();
        let before = session.revisions();
        assert_eq!(
            session.apply(Mutation::Attributes([0, 0, 0])).unwrap(),
            Invalidation::default()
        );
        assert_eq!(session.revisions(), before);
        let target = TargetProfile {
            da: 10.0,
            ..TargetProfile::default()
        };
        let changed = session.set_target(target).unwrap();
        assert!(changed.target);
        assert!(!changed.character);
        assert!(!changed.gear);
        let result = session.evaluate().unwrap();
        assert_eq!(result.dps_total(), 0.0);

        let before_invalid_main = session.revisions();
        assert!(matches!(
            session.set_main_skill(Some("missing-skill".to_string())),
            Err(SessionError::Evaluator(_))
        ));
        assert_eq!(session.current().main_skill, None);
        assert_eq!(session.revisions(), before_invalid_main);

        let candidate = session.current().clone();
        session.compare_named("same", candidate).unwrap();
        assert!(!session.comparisons()["same"].stale);
        session.set_attributes([1, 0, 0]).unwrap();
        assert!(session.comparisons()["same"].stale);
        let candidate = session.current().clone();
        session.compare_named("context", candidate).unwrap();
        assert!(!session.comparisons()["context"].stale);
        session.set_target(TargetProfile::default()).unwrap();
        assert!(session.comparisons()["same"].stale);
        assert!(session.comparisons()["context"].stale);
        session.set_roll_mode(RollMode::Imported).unwrap();
        assert!(session.comparisons()["context"].stale);
        session
            .replace_policy(Some(CompiledBuildPolicy::default()))
            .unwrap();
        assert!(session.comparisons()["context"].stale);

        let policy = CompiledBuildPolicy {
            baseline: Some(build.clone()),
            ..Default::default()
        };
        let mut anchored = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext::default(),
            Some(policy),
        )
        .unwrap();
        assert!(anchored.policy().is_some());
        assert!(matches!(anchored.set_main_skill(None), Ok(_)));
        let wrong_policy = CompiledBuildPolicy {
            baseline: Some(Build {
                level: 2,
                ..build.clone()
            }),
            ..Default::default()
        };
        assert!(matches!(
            anchored.replace_policy(Some(wrong_policy)),
            Err(SessionError::PolicyBaselineMismatch)
        ));

        let frozen = CompiledBuildPolicy {
            baseline: Some(build.clone()),
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                build.attributes,
            ),
            ..Default::default()
        };
        let mut policy_session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext::default(),
            Some(frozen),
        )
        .unwrap();
        let before = policy_session.current().clone();
        assert!(matches!(
            policy_session.set_attributes([1, 0, 0]),
            Err(SessionError::Policy(_))
        ));
        assert_eq!(policy_session.current(), &before);

        for mutation in [
            Mutation::Classes([9, 10]),
            Mutation::GearItem {
                slot: Slot::Ring1,
                path: Some("missing-item".into()),
            },
            Mutation::Prefix {
                slot: Slot::Ring1,
                path: Some("missing-prefix".into()),
            },
            Mutation::Suffix {
                slot: Slot::Ring1,
                path: Some("missing-suffix".into()),
            },
            Mutation::Component {
                slot: Slot::Ring1,
                path: Some("missing-component".into()),
            },
            Mutation::Augment {
                slot: Slot::Ring1,
                path: Some("missing-augment".into()),
            },
        ] {
            assert!(matches!(
                policy_session.apply(mutation),
                Err(SessionError::Structural(_))
            ));
        }
    }

    #[test]
    fn policy_without_baseline_is_valid_and_other_baseline_is_rejected() {
        let trees = vec![tree(1), tree(2)];
        let items = ItemDb::default();
        let devotions = DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        };
        let vocab = StatVocab::default();
        let build = Build {
            classes: [1, 2],
            level: 1,
            ..Build::default()
        };
        let policy = CompiledBuildPolicy {
            baseline: None,
            ..Default::default()
        };
        let mut runtime = EvaluationRuntime::from_model(
            &trees,
            &items,
            &devotions,
            &vocab,
            1,
            RollMode::Nominal,
            &build,
        )
        .unwrap();
        let mut session = EvaluationSession::new(
            &mut runtime,
            build.clone(),
            SessionContext::default(),
            Some(policy),
        )
        .unwrap();
        assert!(session.policy().is_some());
        let wrong = CompiledBuildPolicy {
            baseline: Some(Build { level: 2, ..build }),
            ..Default::default()
        };
        assert!(matches!(
            session.replace_policy(Some(wrong)),
            Err(SessionError::PolicyBaselineMismatch)
        ));
    }

    #[test]
    fn restrictive_policy_is_projected_into_improve_without_operation_override() {
        let instance = gd_search::bench::archive_front_instance();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let policy = CompiledBuildPolicy {
            baseline: Some(build.clone()),
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                build.attributes,
            ),
            ..Default::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            Some(policy),
        )
        .unwrap();
        let assumptions = session.assumptions();
        assert!(assumptions.compiled_policy.is_some());
        assert_eq!(
            assumptions.policy_change_budgets,
            assumptions
                .compiled_policy
                .as_ref()
                .map(|policy| policy.change_budgets.clone())
        );
        let mut config = instance.search_config(std::time::Duration::from_secs(1), 71, false);
        config.budget_evals = Some(4);
        let outcome = session.improve(config).unwrap();
        assert!(outcome.work.full_evaluator_requests > 0);
        assert!(
            outcome
                .policy_report
                .as_ref()
                .is_some_and(|report| report.feasible())
        );
        assert!(
            outcome
                .builds
                .iter()
                .all(|(_, candidate, _)| candidate.attributes == [0, 0, 0])
        );
    }

    #[test]
    fn improve_action_observations_are_opt_in_and_return_existing_schema() {
        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([
                    (Slot::Ring1, "fixture_ring".into()),
                    (Slot::Ring2, "fixture_ring".into()),
                ]),
                ..Default::default()
            },
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut runtime = EvaluationRuntime::new(instance.evaluator());
        let mut session = EvaluationSession::new(
            &mut runtime,
            build,
            SessionContext {
                target: instance.target,
                ..SessionContext::default()
            },
            None,
        )
        .unwrap();
        let mut config = instance.search_config(std::time::Duration::from_millis(50), 31, false);
        config.search_mode = gd_search::alns::SearchMode::Alns;
        config.kernel_repair = Some(gd_search::alns::KernelRepairConfig {
            min_free_slots: 2,
            max_free_slots: 2,
            min_base_changes: 2,
            max_base_changes: 2,
            max_iterations: 1,
            max_restarts: 1,
            joint_actions: true,
            ..Default::default()
        });
        let outcome = session
            .improve_with_options(
                config,
                ImproveOptions {
                    action_observations: true,
                },
            )
            .unwrap();
        let observations = outcome
            .alns_stats
            .and_then(|stats| stats.joint_actions)
            .and_then(|telemetry| telemetry.attempt_observations)
            .expect("explicit action observations");
        assert!(!observations.is_empty());
        let observation = observations[0];
        assert_eq!(
            observation.stages.total_wall_time, observation.wall_time,
            "stage boundary must reconcile with whole action"
        );
        assert!(
            observation.stages.archive.accepted + observation.stages.archive.rejected
                <= observation.stages.archive.attempts
        );
        assert!(
            observation.work.fold_cache_hits <= observation.work.fold_requests
                && observation.work.score_cache_hits <= observation.work.score_requests
                && observation.work.ledger_cache_hits <= observation.work.ledger_requests
        );
    }

    #[test]
    fn discover_operation_runs_through_identity_preserving_boundary() {
        use std::collections::HashMap;
        use std::time::Duration;

        let mut instance = gd_search::bench::archive_front_instance();
        add_identity_ring(instance.synthetic.as_mut().unwrap());
        let model = instance.synthetic.as_ref().unwrap();
        let build = Build {
            level: instance.level,
            classes: instance.classes,
            mastery: [3, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([(instance.main_skill.clone(), 1)]),
            },
            gear: gd_model::build_spec::GearChoice {
                items: HashMap::from([(Slot::Ring1, "fixture_ring".into())]),
                ..Default::default()
            },
            rolls: BTreeMap::from([("Ring 1".into(), SlotRollSeeds::default())]),
            main_skill: Some(instance.main_skill.clone()),
            ..Build::default()
        };
        let mut evaluator = gd_evaluator::build::Evaluator {
            trees: &model.trees,
            items: &model.items,
            vocab: &model.vocab,
            constellations: &model.constellations,
            star_stats: &model.star_stats,
            affinity: &model.affinity,
            devotion_names: &model.devotion_names,
            procs: &model.procs,
            sets: &model.items.sets,
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&model.vocab),
            roll_mode: RollMode::Imported,
            imported_slot_rolls: Arc::new(HashMap::new()),
            data_fingerprint: 0x1234_5678,
            hash_values: Default::default(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        assert_eq!(
            gd_model::build_spec::imported_slot_rolls(&model.items, &model.vocab, &build)
                .unwrap()
                .len(),
            1
        );
        let mut runtime = EvaluationRuntime::new(evaluator);
        let context = SessionContext {
            target: instance.target,
            ..SessionContext::default()
        };
        let policy = CompiledBuildPolicy {
            baseline: Some(build.clone()),
            attributes: gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(
                build.attributes,
            ),
            ..Default::default()
        };
        let session =
            EvaluationSession::new(&mut runtime, build.clone(), context, Some(policy.clone()))
                .unwrap();
        let mut config = instance.search_config(Duration::from_secs(1), 42, false);
        config.budget_evals = Some(100);
        config.roll_mode = RollMode::Imported;
        // Leave the operation policy implicit so the session must project its
        // persistent policy into discover.
        config.policy = None;
        let diverse = gd_search::diverse::DiverseConfig {
            chain_count: 1,
            workers: 1,
            ..Default::default()
        };
        let outcome = session.discover(&config, &diverse).unwrap();
        let mut direct_evaluator = instance.evaluator();
        direct_evaluator.roll_mode = RollMode::Imported;
        direct_evaluator.imported_slot_rolls = Arc::new(
            gd_model::build_spec::imported_slot_rolls(&model.items, &model.vocab, &build).unwrap(),
        );
        direct_evaluator.data_fingerprint = 0x1234_5678;
        let direct = gd_search::diverse::run_diverse_search_with_policy(
            &config,
            &direct_evaluator,
            &model.items,
            &diverse,
            Some(&policy),
        )
        .unwrap();
        assert_eq!(outcome.chains.len(), direct.chains.len());
        assert!(outcome.shared_stats.attempts > 0);
        assert!(direct.shared_stats.attempts > 0);
        assert_eq!(outcome.shared_stats.inserts, direct.shared_stats.inserts);
        assert_eq!(
            outcome.discovered.entries().len(),
            direct.discovered.entries().len()
        );
        assert_eq!(
            outcome.compacted.entries().len(),
            direct.compacted.entries().len()
        );
        assert_eq!(outcome.hv_discovered, direct.hv_discovered);
        assert_eq!(outcome.hv_compacted, direct.hv_compacted);
        let mut discovered_session = outcome
            .discovered
            .entries()
            .iter()
            .map(|entry| (entry.hash, entry.build.clone(), entry.point))
            .collect::<Vec<_>>();
        let mut discovered_direct = direct
            .discovered
            .entries()
            .iter()
            .map(|entry| (entry.hash, entry.build.clone(), entry.point))
            .collect::<Vec<_>>();
        discovered_session.sort_by_key(|entry| entry.0);
        discovered_direct.sort_by_key(|entry| entry.0);
        assert_eq!(discovered_session, discovered_direct);
        let mut compacted_session = outcome
            .compacted
            .entries()
            .iter()
            .map(|entry| (entry.hash, entry.build.clone(), entry.point))
            .collect::<Vec<_>>();
        let mut compacted_direct = direct
            .compacted
            .entries()
            .iter()
            .map(|entry| (entry.hash, entry.build.clone(), entry.point))
            .collect::<Vec<_>>();
        compacted_session.sort_by_key(|entry| entry.0);
        compacted_direct.sort_by_key(|entry| entry.0);
        assert_eq!(compacted_session, compacted_direct);
        assert_eq!(
            session.runtime().data_fingerprint(),
            direct_evaluator.data_fingerprint
        );
        for (_, build, _) in discovered_session {
            assert_eq!(
                gd_model::build_spec::imported_slot_rolls(&model.items, &model.vocab, &build)
                    .unwrap()
                    .len(),
                usize::from(build.gear.items.contains_key(&Slot::Ring1))
            );
        }
        assert!(
            outcome
                .discovered
                .entries()
                .iter()
                .all(|entry| entry.build.attributes == build.attributes)
        );

        let mut wrong_roll = instance.search_config(Duration::from_secs(1), 42, false);
        wrong_roll.roll_mode = RollMode::Nominal;
        assert!(matches!(
            session.discover(&wrong_roll, &diverse),
            Err(SessionError::OperationMismatch { field: "roll_mode" })
        ));
        let mut wrong_target = instance.search_config(Duration::from_secs(1), 42, false);
        wrong_target.roll_mode = RollMode::Imported;
        wrong_target.enemy_da += 1.0;
        assert!(matches!(
            session.discover(&wrong_target, &diverse),
            Err(SessionError::OperationMismatch { field: "target" })
        ));
        let mut wrong_policy = instance.search_config(Duration::from_secs(1), 42, false);
        wrong_policy.roll_mode = RollMode::Imported;
        wrong_policy.policy = Some(CompiledBuildPolicy::default());
        assert!(matches!(
            session.discover(&wrong_policy, &diverse),
            Err(SessionError::OperationMismatch { field: "policy" })
        ));
    }
}
