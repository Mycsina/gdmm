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
use gd_model::build_spec::{Build, SlotRollSeeds};
use gd_model::charsheet::CharConfig;
use gd_model::damage::TargetProfile;
use gd_model::devotions::DevotionRules;
use gd_model::execution::ExecutionProfile;
use gd_model::items::Slot;
use gd_model::rolls::RollMode;
use gd_model::validation::{BuildValidator, BuildViolation, Severity};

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
        fork
    }
}

/// Context for one session's numerical question. Build remains target and
/// execution independent; these values stay in the context instead.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContext {
    pub target: TargetProfile,
    pub execution: Option<ExecutionProfile>,
}

impl Default for SessionContext {
    fn default() -> Self {
        Self {
            target: TargetProfile::default(),
            execution: None,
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
    OperationMismatch { field: &'static str },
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
    policy: Option<CompiledBuildPolicy>,
    context: SessionContext,
    revisions: RevisionKey,
    invalidation: Invalidation,
    cached: Option<CachedEvaluation>,
    comparisons: BTreeMap<String, NamedComparison>,
    baseline_revision: RevisionKey,
}

impl<'r, 'a> EvaluationSession<'r, 'a> {
    pub fn new(
        runtime: &'r mut EvaluationRuntime<'a>,
        baseline: Build,
        context: SessionContext,
        policy: Option<CompiledBuildPolicy>,
    ) -> Result<Self, SessionError> {
        if let Some(policy) = &policy
            && policy.baseline.as_ref() != Some(&baseline)
        {
            return Err(SessionError::PolicyBaselineMismatch);
        }
        let session = Self {
            runtime,
            current: baseline.clone(),
            baseline,
            policy,
            context,
            revisions: RevisionKey::default(),
            invalidation: Invalidation::default(),
            cached: None,
            comparisons: BTreeMap::new(),
            baseline_revision: RevisionKey::default(),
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
    pub fn baseline(&self) -> &Build {
        &self.baseline
    }
    pub fn current(&self) -> &Build {
        &self.current
    }
    pub fn context(&self) -> &SessionContext {
        &self.context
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
            gd_model::build_spec::imported_slot_rolls(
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
        }
        Ok(())
    }

    fn apply_to_build(&self, mut build: Build, mutation: &Mutation) -> Result<Build, SessionError> {
        match mutation {
            Mutation::Attributes(v) => build.attributes = *v,
            Mutation::Mastery { index, points } => {
                if *index >= 2 {
                    return Err(SessionError::Context("mastery index must be 0 or 1".into()));
                }
                build.mastery[*index] = *points;
            }
            Mutation::Classes(v) => build.classes = *v,
            Mutation::Skill { path, points } => {
                if *points == 0 {
                    build.skills.points.remove(path);
                } else {
                    build.skills.points.insert(path.clone(), *points);
                }
            }
            Mutation::Constellations(v) => {
                build.devotions.constellations = v.clone();
                build.devotions.stars.clear();
            }
            Mutation::DevotionStars(v) => {
                build.devotions.stars = v.clone();
                build.devotions.constellations.clear();
            }
            Mutation::GearItem { slot, path } => {
                set_slot(&mut build.gear.items, *slot, path.clone())
            }
            Mutation::Prefix { slot, path } => {
                set_slot(&mut build.gear.prefix, *slot, path.clone())
            }
            Mutation::Suffix { slot, path } => {
                set_slot(&mut build.gear.suffix, *slot, path.clone())
            }
            Mutation::Component { slot, path } => {
                set_slot(&mut build.gear.component, *slot, path.clone())
            }
            Mutation::Augment { slot, path } => {
                set_slot(&mut build.gear.augment, *slot, path.clone())
            }
            Mutation::RelicBonus(v) => build.gear.relic_bonus = v.clone(),
            Mutation::MainSkill(v) => build.main_skill = v.clone(),
            Mutation::ImportedRolls(v) => build.rolls = v.clone(),
        }
        self.validate_build(&build)?;
        Ok(build)
    }

    /// Apply one validated mutation through the ordinary incremental fold
    /// mutator. Imported rolls are a wholesale identity replacement.
    pub fn apply(&mut self, mutation: Mutation) -> Result<Invalidation, SessionError> {
        let old = self.current.clone();
        let candidate = self.apply_to_build(old.clone(), &mutation)?;
        if candidate == old {
            return Ok(Invalidation::default());
        }
        let old_gear_skills = self.gear_skill_signature(&old);
        let new_gear_skills = self.gear_skill_signature(&candidate);
        let imported = matches!(&mutation, Mutation::ImportedRolls(_));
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
            match &mutation {
                Mutation::Attributes(v) => delta.set_attributes(*v),
                Mutation::Mastery { index, points } => delta.set_mastery(*index, *points),
                Mutation::Classes(v) => delta.set_classes(*v),
                Mutation::Skill { path, points } => delta.set_skill_points(path, *points),
                Mutation::Constellations(v) => delta.set_constellations(v.clone()),
                Mutation::DevotionStars(v) => delta.set_stars(v.clone()),
                Mutation::GearItem { slot, path } => delta.set_gear_item(*slot, path.clone()),
                Mutation::Prefix { slot, path } => delta.set_gear_prefix(*slot, path.clone()),
                Mutation::Suffix { slot, path } => delta.set_gear_suffix(*slot, path.clone()),
                Mutation::Component { slot, path } => delta.set_gear_component(*slot, path.clone()),
                Mutation::Augment { slot, path } => delta.set_gear_augment(*slot, path.clone()),
                Mutation::RelicBonus(v) => delta.set_relic_bonus(v.clone()),
                Mutation::MainSkill(v) => delta.set_main_skill(v.clone()),
                Mutation::ImportedRolls(_) => unreachable!(),
            }
            let mut folded = delta.into_build();
            // BuildDelta's historical mutators intentionally operate on one
            // representation at a time. The session mutation is a complete
            // representation replacement, so preserve the validated
            // mutually-exclusive devotion state exactly.
            if matches!(
                &mutation,
                Mutation::Constellations(_) | Mutation::DevotionStars(_)
            ) {
                folded.devotions = candidate.devotions.clone();
            }
            self.current = folded;
        }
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
        if self.context.execution == profile {
            return Ok(Invalidation::default());
        }
        self.context.execution = profile;
        let changed = Invalidation {
            execution: true,
            rotation: true,
            ..Invalidation::default()
        };
        self.commit_invalidation(changed);
        Ok(changed)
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
            if policy.baseline.as_ref() != Some(&self.baseline) {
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
        let cfg = CharConfig::from_allocations(
            self.current.level,
            self.current.attributes,
            self.current.mastery,
        );
        let main = self.current.main_skill.as_deref();
        let result = match &self.context.execution {
            Some(profile) => gd_rotation::evaluate_rotation_targets(
                self.runtime.evaluator(),
                &self.current,
                main,
                &[self.context.target],
                &cfg,
                &gd_rotation::RotationConfig::for_profile(profile.clone()),
            )
            .into_iter()
            .next()
            .unwrap(),
            None => self.runtime.evaluator().evaluate_target(
                &self.current,
                main,
                &self.context.target,
                &cfg,
            ),
        };
        self.cached = Some(CachedEvaluation {
            revision: self.revisions,
            result: result.clone(),
        });
        Ok(result)
    }

    /// Compare the current build with a candidate using existing archive
    /// point and `ActionableDelta` construction.
    pub fn compare_named(
        &mut self,
        name: impl Into<String>,
        candidate: Build,
    ) -> Result<&NamedComparison, SessionError> {
        let name = name.into();
        let baseline_result = self.evaluate()?;
        let cfg =
            CharConfig::from_allocations(candidate.level, candidate.attributes, candidate.mastery);
        self.validate_build(&candidate)?;
        self.validate_roll_identity(&candidate)?;
        let main = candidate.main_skill.as_deref();
        let candidate_result = match &self.context.execution {
            Some(profile) => gd_rotation::evaluate_rotation_targets(
                self.runtime.evaluator(),
                &candidate,
                main,
                &[self.context.target],
                &cfg,
                &gd_rotation::RotationConfig::for_profile(profile.clone()),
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
        let comparison_rotation = self
            .context
            .execution
            .as_ref()
            .map(|p| gd_rotation::RotationConfig::for_profile(p.clone()));
        let point = |build: &Build, result: &BuildResult| {
            let build_cfg =
                CharConfig::from_allocations(build.level, build.attributes, build.mastery);
            gd_search::archive::archive_point(
                self.runtime.evaluator(),
                build,
                build.main_skill.as_deref(),
                &build_cfg,
                comparison_rotation.as_ref(),
                result.dps_total(),
                &result.metrics,
                result.sheet.energy_regen,
                result.energy_cost_per_sec,
                result.sheet.life,
            )
        };
        let baseline_point = point(&self.current, &baseline_result);
        let candidate_point = point(&candidate, &candidate_result);
        let delta = gd_search::delta::ActionableDelta::from_evaluated(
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
            // Search's selected target is a single target. Pack size is
            // intentionally not taken from SearchConfig's clear metadata.
            pack_size: 1.0,
            pack_radius: config.enemy_pack_radius,
        };
        if operation_target != self.context.target {
            return Err(SessionError::OperationMismatch { field: "target" });
        }
        if config.policy.as_ref() != self.policy.as_ref() && config.policy.is_some() {
            return Err(SessionError::OperationMismatch { field: "policy" });
        }
        match (&self.context.execution, &config.rotation) {
            (Some(expected), Some(actual)) if actual.effective_execution_profile() == *expected => {
            }
            (None, None) => {}
            (Some(_), _) => return Err(SessionError::OperationMismatch { field: "execution" }),
            (None, Some(_)) => return Err(SessionError::OperationMismatch { field: "execution" }),
        }
        Ok(())
    }

    /// Delegate improve to the existing SearchEngine. The fork is an
    /// ownership adapter only; search semantics remain in gd-search.
    pub fn improve(
        &mut self,
        mut config: gd_search::search::SearchConfig,
    ) -> Result<gd_search::search::SearchOutcome, SessionError> {
        self.validate_search_context(&config)?;
        config.initial_build = Some(self.current.clone());
        config.preserve_initial_build = true;
        if config.policy.is_none() {
            config.policy = self.policy.clone();
        }
        config.roll_mode = self.runtime.evaluator.roll_mode;
        let ev = self.runtime.fork_evaluator();
        let items = ev.items;
        let mut engine = gd_search::search::SearchEngine::try_new(ev, config)
            .map_err(SessionError::Evaluator)?;
        let outcome = engine.run(items);
        if let Some((_, build, _)) = outcome.builds.first() {
            self.validate_build(build)?;
            self.current = build.clone();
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

    /// Delegate discovery to the existing diverse-search operation.
    pub fn discover(
        &self,
        config: &gd_search::search::SearchConfig,
        diverse: &gd_search::diverse::DiverseConfig,
    ) -> Result<gd_search::diverse::DiverseOutcome, SessionError> {
        self.validate_search_context(config)?;
        let ev = self.runtime.fork_evaluator();
        let items = ev.items;
        gd_search::diverse::run_diverse_search(config, &ev, items, diverse)
            .map_err(SessionError::Evaluator)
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

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::clear::ClearMeta;
    use gd_model::devotions::DevotionDb;
    use gd_model::items::ItemDb;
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
                is_charge_skill: false,
            },
            skills: Vec::new(),
        }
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

        let changed = session
            .set_main_skill(Some("missing-skill".to_string()))
            .unwrap();
        assert!(changed.main_skill);
        assert!(changed.rotation);
        assert!(session.revisions().main_skill > before.main_skill);
        assert!(session.revisions().rotation > before.rotation);

        let candidate = session.current().clone();
        session.compare_named("same", candidate).unwrap();
        assert!(!session.comparisons()["same"].stale);
        session.set_target(TargetProfile::default()).unwrap();
        assert!(session.comparisons()["same"].stale);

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
    }

    #[test]
    fn policy_without_matching_baseline_is_rejected() {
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
        assert!(matches!(
            EvaluationSession::new(&mut runtime, build, SessionContext::default(), Some(policy)),
            Err(SessionError::PolicyBaselineMismatch)
        ));
    }
}
