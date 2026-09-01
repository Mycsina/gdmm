//! Explicit, solver-independent feasibility models for gdmm.
//!
//! This crate deliberately stops at the optimization-plane boundary.  It
//! knows about canonical gear choices and additive defensive floors, but it
//! does not know about `Build`, the evaluator, rotations, ALNS, or quality.
//! A backend is given a deterministic binary linear model and returns a
//! selected-variable assignment.  Callers remain responsible for translating
//! that assignment to an ordinary `Build` and running the authoritative game
//! validator.

use gd_model::items::Slot;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

mod highs_backend;

pub use highs_backend::HighsBackend;

/// The nine player resistances used by the first kernel layer.  The order is
/// the order used by gdmm's character-sheet constraints, not the damage type
/// order: fire, cold, lightning, poison, pierce, aether, chaos, vitality,
/// bleeding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Resistance {
    Fire = 0,
    Cold = 1,
    Lightning = 2,
    Poison = 3,
    Pierce = 4,
    Aether = 5,
    Chaos = 6,
    Vitality = 7,
    Bleeding = 8,
}

pub const RESISTANCES: [Resistance; 9] = [
    Resistance::Fire,
    Resistance::Cold,
    Resistance::Lightning,
    Resistance::Poison,
    Resistance::Pierce,
    Resistance::Aether,
    Resistance::Chaos,
    Resistance::Vitality,
    Resistance::Bleeding,
];

pub type ResourceVector = [i64; 9];

/// Canonical slot order.  Do not use a hash-map iteration order when creating
/// models or fingerprints.
pub const CANONICAL_SLOTS: &[Slot] = gd_model::items::SLOTS;

/// A weapon's hand family.  `None` identifies shields/caster offhands and
/// non-weapons.  A one-handed weapon in OffHand still carries its family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeaponKind {
    Melee,
    Ranged,
}

/// The small item projection required by Layer 1.  Candidate domains are
/// constructed by an adapter which has already applied player eligibility and
/// policy.  In particular, no eligibility rule is inferred here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GearCandidate {
    pub id: String,
    pub slot: Slot,
    /// Additive contributions in [`RESISTANCES`] order.  Values are milli-
    /// percentage points, so 80% is represented by 80_000.  The gd-model
    /// adapter must normalize the game's `defensiveLife` field into the
    /// `Vitality` entry before creating this projection; the kernel does not
    /// parse raw character-sheet field names.
    pub resistances: ResourceVector,
    /// Every authoritative set containing this item. The solver must count a
    /// selected item in each membership; this is not limited to one set.
    pub set_memberships: Vec<String>,
    /// Legacy single-set field retained for source compatibility with the
    /// disposable prototype. New adapters must populate `set_memberships`.
    pub set: Option<String>,
    pub weapon_kind: Option<WeaponKind>,
    pub two_handed: bool,
    pub dual_wield_melee: bool,
    pub dual_wield_ranged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetTier {
    /// One-based exact active piece count.
    pub pieces: u16,
    pub resistances: ResourceVector,
    pub dual_wield_melee: bool,
    pub dual_wield_ranged: bool,
}

/// Explicit Layer-1 input.  The adapter must provide only candidates that are
/// player-eligible and policy-allowed; this crate does not duplicate those
/// semantic predicates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layer1Request {
    /// One non-empty candidate domain for each required slot, except OffHand
    /// may be empty because its explicit Empty decision is always compiled.
    pub domains: BTreeMap<Slot, Vec<GearCandidate>>,
    /// Forced candidate IDs by slot.
    pub fixed: BTreeMap<Slot, String>,
    /// Canonical slots fixed to the explicit Empty choice. Only OffHand is
    /// accepted; this is separate from candidate IDs so Empty is never a
    /// magic path string.
    pub empty_fixed: BTreeSet<Slot>,
    /// Candidate IDs excluded by policy.  Exclusion occurs before compilation.
    pub forbidden: BTreeSet<String>,
    /// Existing choices used only for the neutral change-count tie-break.
    pub baseline: BTreeMap<Slot, String>,
    /// Slots whose baseline choice is the explicit Empty decision.
    pub baseline_empty: BTreeSet<Slot>,
    /// Separate anchor for the maximum repair-distance row. Production
    /// adapters populate this from the immutable policy baseline, while
    /// `baseline` remains the incumbent-relative repair anchor.
    pub max_change_baseline: Option<BTreeMap<Slot, String>>,
    /// Explicit empty choices in `max_change_baseline`.
    pub max_change_baseline_empty: Option<BTreeSet<Slot>>,
    /// Minimum number of base decisions that must differ from the baseline.
    /// This is a solver-level no-good/alternative constraint, not a quality
    /// objective. `Some(1)` requires an actual repair.
    pub min_base_changes: Option<u32>,
    pub max_base_changes: Option<u32>,
    /// Additive non-gear contribution and required floor, in milli-percent.
    pub base_resistances: ResourceVector,
    pub resistance_floors: ResourceVector,
    /// Exact set-tier tables keyed by set identity.
    pub set_tiers: BTreeMap<String, Vec<SetTier>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    LessEqual,
    Equal,
    GreaterEqual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearTerm {
    pub variable: usize,
    pub coefficient: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryVariable {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearRow {
    pub name: String,
    pub terms: Vec<LinearTerm>,
    pub relation: Relation,
    pub rhs: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectiveSense {
    Minimize,
    Maximize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Objective {
    pub sense: ObjectiveSense,
    pub terms: Vec<LinearTerm>,
}

/// Deterministic binary linear model passed to any backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryLinearModel {
    pub variables: Vec<BinaryVariable>,
    pub rows: Vec<LinearRow>,
    /// The objective is a neutral feasibility tie-break only.  It is never a
    /// product-quality objective.
    pub objective: Objective,
    pub fingerprint: ModelFingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModelFingerprint(pub [u8; 32]);

impl ModelFingerprint {
    pub fn hex(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelStats {
    pub variables: usize,
    pub rows: usize,
    pub nonzeros: usize,
}

impl BinaryLinearModel {
    pub fn stats(&self) -> ModelStats {
        ModelStats {
            variables: self.variables.len(),
            rows: self.rows.len(),
            nonzeros: self.rows.iter().map(|r| r.terms.len()).sum(),
        }
    }
}

/// A deterministic backend limit.  Zero is invalid; `None` means unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SolveLimits {
    pub max_nodes: Option<u64>,
    pub max_iterations: Option<u64>,
    pub max_wall_time: Option<Duration>,
}

impl SolveLimits {
    fn validate(self) -> Result<(), RequestError> {
        if self.max_nodes == Some(0) || self.max_iterations == Some(0) {
            return Err(RequestError::InvalidLimits);
        }
        if self.max_wall_time.is_some_and(|d| d.is_zero()) {
            return Err(RequestError::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolveStatus {
    Solved,
    Infeasible,
    Limit,
    BackendFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackendTelemetry {
    /// HiGHS exposes MIP node counts through a 64-bit info API.  The
    /// maintained Rust wrapper does not provide a safe accessor for that API,
    /// so this remains explicitly unavailable until the wrapper does.
    pub nodes: Option<u64>,
    /// Simplex iterations are available through the wrapper's typed info API.
    /// `None` means the backend could not read that optional statistic.
    pub iterations: Option<u64>,
    pub wall_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BinaryAssignment {
    /// Backend values for binary variables.  Only 0.0 and 1.0 are accepted;
    /// retaining the numeric representation lets the kernel diagnose
    /// fractional/non-binary output instead of silently rounding it.
    pub selected: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendDiagnostics {
    pub operation: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendOutcome {
    Solved {
        assignment: BinaryAssignment,
        telemetry: BackendTelemetry,
    },
    Infeasible {
        diagnostics: BackendDiagnostics,
        telemetry: BackendTelemetry,
    },
    Limit {
        diagnostics: BackendDiagnostics,
        telemetry: BackendTelemetry,
    },
    BackendFailure {
        diagnostics: BackendDiagnostics,
        telemetry: BackendTelemetry,
    },
}

impl BackendOutcome {
    pub fn status(&self) -> SolveStatus {
        match self {
            Self::Solved { .. } => SolveStatus::Solved,
            Self::Infeasible { .. } => SolveStatus::Infeasible,
            Self::Limit { .. } => SolveStatus::Limit,
            Self::BackendFailure { .. } => SolveStatus::BackendFailure,
        }
    }
}

/// Backends implement this trait without knowing anything about gdmm's
/// evaluator or search strategy.  They must return one of the four closed
/// statuses and must not retry or fall back implicitly.
pub trait FeasibilityBackend {
    fn name(&self) -> &'static str;
    fn solve(
        &mut self,
        model: &BinaryLinearModel,
        limits: SolveLimits,
        sink: &mut dyn EventSink,
    ) -> BackendOutcome;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelEvent {
    RequestRejected,
    ModelCompiled(ModelStats),
    SolveRequested { fingerprint: ModelFingerprint },
    SolveFinished { status: SolveStatus },
}

pub trait EventSink {
    fn record(&mut self, event: KernelEvent);
}

#[derive(Debug, Default)]
pub struct VecEventSink(pub Vec<KernelEvent>);

impl EventSink for VecEventSink {
    fn record(&mut self, event: KernelEvent) {
        self.0.push(event);
    }
}

#[derive(Debug, Default)]
pub struct NullEventSink;

impl EventSink for NullEventSink {
    fn record(&mut self, _event: KernelEvent) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelTelemetry {
    pub model: ModelStats,
    pub solve_requests: u64,
    pub status: SolveStatus,
    pub backend: String,
    pub backend_telemetry: BackendTelemetry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GearChoice {
    Item(String),
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GearAssignment {
    pub choices: BTreeMap<Slot, GearChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelOutcome {
    Solved {
        assignment: GearAssignment,
        telemetry: KernelTelemetry,
    },
    Infeasible {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
    Limit {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
    BackendFailure {
        diagnostics: BackendDiagnostics,
        telemetry: KernelTelemetry,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    InvalidLimits,
    EmptyDomain { slot: Slot },
    CandidateSlotMismatch { slot: Slot, candidate: String },
    DuplicateCandidate { candidate: String },
    DuplicateSetTier { set: String, pieces: u16 },
    InvalidSetTier { set: String, pieces: u16 },
    UnknownFixedSlot { slot: Slot },
    FixedCandidateMissing { slot: Slot, candidate: String },
    FixedCandidateForbidden { slot: Slot, candidate: String },
    UnknownSet { set: String },
    MissingDomain { slot: Slot },
    MissingSetTier { set: String, pieces: u16 },
    EmptyFixedNonOffhand { slot: Slot },
    ConflictingFixedChoices { slot: Slot },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignmentError {
    pub operation: &'static str,
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for RequestError {}

#[derive(Debug, Clone)]
pub struct CompiledLayer1 {
    pub model: BinaryLinearModel,
    pub variables: Vec<VariableMeaning>,
    gear_memberships: BTreeMap<(Slot, String), Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariableMeaning {
    Gear { slot: Slot, candidate: String },
    EmptyOffHand,
    SetTier { set: String, pieces: u16 },
}

impl CompiledLayer1 {
    pub fn assignment(&self, backend: &BackendOutcome) -> Result<GearAssignment, AssignmentError> {
        let BackendOutcome::Solved { assignment, .. } = backend else {
            return Err(AssignmentError {
                operation: "translate_assignment",
                code: "WRONG_STATUS",
                message: "assignment requested from a non-solved backend outcome".into(),
            });
        };
        if assignment.selected.len() != self.variables.len() {
            return Err(AssignmentError {
                operation: "translate_assignment",
                code: "MALFORMED_ASSIGNMENT_LENGTH",
                message: format!(
                    "backend returned {} values for {} variables",
                    assignment.selected.len(),
                    self.variables.len()
                ),
            });
        }
        let mut choices = BTreeMap::new();
        let mut selected_tiers = BTreeMap::<String, u16>::new();
        for (selected, meaning) in assignment.selected.iter().zip(&self.variables) {
            if !(*selected == 0.0 || *selected == 1.0) {
                return Err(AssignmentError {
                    operation: "translate_assignment",
                    code: "MALFORMED_ASSIGNMENT_VALUE",
                    message: format!("backend returned non-binary value {selected}"),
                });
            }
            if *selected == 1.0 {
                match meaning {
                    VariableMeaning::Gear { slot, candidate } => {
                        if choices
                            .insert(*slot, GearChoice::Item(candidate.clone()))
                            .is_some()
                        {
                            return Err(AssignmentError {
                                operation: "translate_assignment",
                                code: "MALFORMED_ASSIGNMENT_MULTIPLE",
                                message: format!(
                                    "backend selected multiple candidates for {}",
                                    slot.name()
                                ),
                            });
                        }
                    }
                    VariableMeaning::EmptyOffHand => {
                        if choices.insert(Slot::OffHand, GearChoice::Empty).is_some() {
                            return Err(AssignmentError {
                                operation: "translate_assignment",
                                code: "MALFORMED_ASSIGNMENT_MULTIPLE",
                                message: "backend selected multiple offhand choices".into(),
                            });
                        }
                    }
                    VariableMeaning::SetTier { set, pieces } => {
                        if selected_tiers.insert(set.clone(), *pieces).is_some() {
                            return Err(AssignmentError {
                                operation: "translate_assignment",
                                code: "MALFORMED_ASSIGNMENT_MULTIPLE_SET_TIERS",
                                message: format!("backend selected multiple tiers for {set}"),
                            });
                        }
                    }
                }
            }
        }
        if choices.len() != self.gear_slots().len() {
            return Err(AssignmentError {
                operation: "translate_assignment",
                code: "MALFORMED_ASSIGNMENT_MISSING",
                message: format!(
                    "backend selected {} gear slots for {} required slots",
                    choices.len(),
                    self.gear_slots().len()
                ),
            });
        }
        let mut counts = BTreeMap::<String, u16>::new();
        for (slot, choice) in &choices {
            if let GearChoice::Item(item) = choice {
                for set in self
                    .gear_memberships
                    .get(&(*slot, item.clone()))
                    .into_iter()
                    .flatten()
                {
                    *counts.entry(set.clone()).or_default() += 1;
                }
            }
        }
        for (set, count) in &counts {
            if selected_tiers.get(set).copied() != Some(*count) {
                return Err(AssignmentError {
                    operation: "translate_assignment",
                    code: "MALFORMED_ASSIGNMENT_SET_TIER",
                    message: format!("selected set tier for {set} does not match {count} pieces"),
                });
            }
        }
        for (set, selected_pieces) in &selected_tiers {
            let count = choices
                .iter()
                .filter_map(|(slot, choice)| match choice {
                    GearChoice::Item(item) => self
                        .gear_memberships
                        .get(&(*slot, item.clone()))
                        .filter(|sets| sets.contains(set))
                        .map(|_| ()),
                    GearChoice::Empty => None,
                })
                .count() as u16;
            if *selected_pieces != count {
                return Err(AssignmentError {
                    operation: "translate_assignment",
                    code: "MALFORMED_ASSIGNMENT_SET_TIER",
                    message: format!("selected set tier for {set} does not match {count} pieces"),
                });
            }
        }
        Ok(GearAssignment { choices })
    }

    fn gear_slots(&self) -> BTreeSet<Slot> {
        self.variables
            .iter()
            .filter_map(|v| match v {
                VariableMeaning::Gear { slot, .. } => Some(*slot),
                VariableMeaning::EmptyOffHand => Some(Slot::OffHand),
                VariableMeaning::SetTier { .. } => None,
            })
            .collect()
    }
}

/// Compile and solve without fallback.  Request validation happens before the
/// backend is called; a malformed request therefore cannot consume solver
/// work.
pub fn solve_layer1(
    request: &Layer1Request,
    backend: &mut dyn FeasibilityBackend,
    limits: SolveLimits,
    sink: &mut dyn EventSink,
) -> Result<KernelOutcome, RequestError> {
    if let Err(error) = limits.validate() {
        sink.record(KernelEvent::RequestRejected);
        return Err(error);
    }
    let compiled = match compile_layer1(request) {
        Ok(model) => model,
        Err(error) => {
            sink.record(KernelEvent::RequestRejected);
            return Err(error);
        }
    };
    sink.record(KernelEvent::ModelCompiled(compiled.model.stats()));
    sink.record(KernelEvent::SolveRequested {
        fingerprint: compiled.model.fingerprint,
    });
    let outcome = backend.solve(&compiled.model, limits, sink);
    let (status, backend_telemetry, diagnostics) = match &outcome {
        BackendOutcome::Solved { telemetry, .. } => (SolveStatus::Solved, telemetry.clone(), None),
        BackendOutcome::Infeasible {
            diagnostics,
            telemetry,
        }
        | BackendOutcome::Limit {
            diagnostics,
            telemetry,
        }
        | BackendOutcome::BackendFailure {
            diagnostics,
            telemetry,
        } => (
            outcome.status(),
            telemetry.clone(),
            Some(diagnostics.clone()),
        ),
    };
    let base_telemetry = || KernelTelemetry {
        model: compiled.model.stats(),
        solve_requests: 1,
        status,
        backend: backend.name().to_string(),
        backend_telemetry: backend_telemetry.clone(),
    };
    match outcome {
        BackendOutcome::Solved { .. } => match compiled.assignment(&outcome) {
            Ok(assignment) => {
                sink.record(KernelEvent::SolveFinished {
                    status: SolveStatus::Solved,
                });
                Ok(KernelOutcome::Solved {
                    assignment,
                    telemetry: base_telemetry(),
                })
            }
            Err(error) => {
                let diagnostics = BackendDiagnostics {
                    operation: error.operation.into(),
                    code: error.code.into(),
                    message: error.message,
                };
                sink.record(KernelEvent::SolveFinished {
                    status: SolveStatus::BackendFailure,
                });
                Ok(KernelOutcome::BackendFailure {
                    diagnostics,
                    telemetry: KernelTelemetry {
                        status: SolveStatus::BackendFailure,
                        ..base_telemetry()
                    },
                })
            }
        },
        BackendOutcome::Infeasible { .. } => {
            sink.record(KernelEvent::SolveFinished { status });
            Ok(KernelOutcome::Infeasible {
                diagnostics: diagnostics.unwrap_or_else(|| BackendDiagnostics {
                    operation: "backend.solve".into(),
                    code: "MISSING_DIAGNOSTICS".into(),
                    message: "backend returned infeasible without diagnostics".into(),
                }),
                telemetry: base_telemetry(),
            })
        }
        BackendOutcome::Limit { .. } => {
            sink.record(KernelEvent::SolveFinished { status });
            Ok(KernelOutcome::Limit {
                diagnostics: diagnostics.unwrap_or_else(|| BackendDiagnostics {
                    operation: "backend.solve".into(),
                    code: "MISSING_DIAGNOSTICS".into(),
                    message: "backend returned limit without diagnostics".into(),
                }),
                telemetry: base_telemetry(),
            })
        }
        BackendOutcome::BackendFailure { .. } => {
            sink.record(KernelEvent::SolveFinished { status });
            Ok(KernelOutcome::BackendFailure {
                diagnostics: diagnostics.unwrap_or_else(|| BackendDiagnostics {
                    operation: "backend.solve".into(),
                    code: "MISSING_DIAGNOSTICS".into(),
                    message: "backend returned failure without diagnostics".into(),
                }),
                telemetry: base_telemetry(),
            })
        }
    }
}

pub fn compile_layer1(request: &Layer1Request) -> Result<CompiledLayer1, RequestError> {
    validate_request(request)?;
    let mut variables = Vec::new();
    let mut meanings = Vec::new();
    let mut gear_vars: BTreeMap<(Slot, String), usize> = BTreeMap::new();
    let mut empty_offhand = None;
    let mut gear_memberships = BTreeMap::new();
    let mut candidates: BTreeMap<Slot, Vec<GearCandidate>> = BTreeMap::new();
    for &slot in CANONICAL_SLOTS {
        let Some(domain) = request.domains.get(&slot) else {
            continue;
        };
        let mut sorted: Vec<_> = domain
            .iter()
            .filter(|c| !request.forbidden.contains(&c.id))
            .cloned()
            .collect();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        candidates.insert(slot, sorted.clone());
        for candidate in sorted {
            let id = variables.len();
            variables.push(BinaryVariable {
                name: format!("gear/{}/{}", slot.name(), candidate.id),
            });
            meanings.push(VariableMeaning::Gear {
                slot,
                candidate: candidate.id.clone(),
            });
            let candidate_id = candidate.id.clone();
            gear_vars.insert((slot, candidate_id.clone()), id);
            gear_memberships.insert(
                (slot, candidate_id),
                candidate_sets(&candidate).map(str::to_owned).collect(),
            );
        }
        if slot == Slot::OffHand {
            let id = variables.len();
            variables.push(BinaryVariable {
                name: "gear/OffHand/Empty".into(),
            });
            meanings.push(VariableMeaning::EmptyOffHand);
            empty_offhand = Some(id);
        }
    }

    let mut rows = Vec::new();
    for &slot in CANONICAL_SLOTS {
        let Some(domain) = candidates.get(&slot) else {
            continue;
        };
        let mut terms: Vec<_> = domain
            .iter()
            .map(|c| LinearTerm {
                variable: gear_vars[&(slot, c.id.clone())],
                coefficient: 1,
            })
            .collect();
        if let Some(empty) = empty_offhand.filter(|_| slot == Slot::OffHand) {
            terms.push(LinearTerm {
                variable: empty,
                coefficient: 1,
            });
        }
        rows.push(LinearRow {
            name: format!("slot/{}/exactly_one", slot.name()),
            terms,
            relation: Relation::Equal,
            rhs: 1,
        });
        if let Some(id) = request.fixed.get(&slot) {
            rows.push(LinearRow {
                name: format!("slot/{}/fixed", slot.name()),
                terms: vec![LinearTerm {
                    variable: gear_vars[&(slot, id.clone())],
                    coefficient: 1,
                }],
                relation: Relation::Equal,
                rhs: 1,
            });
        }
        if request.empty_fixed.contains(&slot) {
            if slot != Slot::OffHand {
                return Err(RequestError::EmptyFixedNonOffhand { slot });
            }
            let Some(empty) = empty_offhand else {
                unreachable!()
            };
            rows.push(LinearRow {
                name: "slot/OffHand/fixed_empty".into(),
                terms: vec![LinearTerm {
                    variable: empty,
                    coefficient: 1,
                }],
                relation: Relation::Equal,
                rhs: 1,
            });
        }
    }

    if let Some(max_changes) = request.max_base_changes {
        // The repair minimum is incumbent-relative, but the policy maximum
        // is anchored to the immutable policy baseline. Keep a fallback to
        // the legacy anchor for direct model callers that do not request the
        // split explicitly.
        let max_baseline = request
            .max_change_baseline
            .as_ref()
            .unwrap_or(&request.baseline);
        let max_baseline_empty = request
            .max_change_baseline_empty
            .as_ref()
            .unwrap_or(&request.baseline_empty);
        let mut terms: Vec<_> = candidates
            .iter()
            .flat_map(|(slot, domain)| {
                domain.iter().filter_map(|c| {
                    (max_baseline_empty.contains(slot) || max_baseline.get(slot) != Some(&c.id))
                        .then_some(LinearTerm {
                            variable: gear_vars[&(*slot, c.id.clone())],
                            coefficient: 1,
                        })
                })
            })
            .collect();
        if let Some(empty) = empty_offhand
            && !max_baseline_empty.contains(&Slot::OffHand)
        {
            terms.push(LinearTerm {
                variable: empty,
                coefficient: 1,
            });
        }
        rows.push(LinearRow {
            name: "base_change_budget".into(),
            terms,
            relation: Relation::LessEqual,
            rhs: i64::from(max_changes),
        });
    }

    if let Some(min_changes) = request.min_base_changes {
        let mut terms: Vec<_> = candidates
            .iter()
            .flat_map(|(slot, domain)| {
                domain.iter().filter_map(|c| {
                    (request.baseline_empty.contains(slot)
                        || request.baseline.get(slot) != Some(&c.id))
                    .then_some(LinearTerm {
                        variable: gear_vars[&(*slot, c.id.clone())],
                        coefficient: 1,
                    })
                })
            })
            .collect();
        if let Some(empty) = empty_offhand
            && !request.baseline_empty.contains(&Slot::OffHand)
        {
            terms.push(LinearTerm {
                variable: empty,
                coefficient: 1,
            });
        }
        rows.push(LinearRow {
            name: "base_change_minimum".into(),
            terms,
            relation: Relation::GreaterEqual,
            rhs: i64::from(min_changes),
        });
    }

    let used_sets: BTreeSet<String> = candidates
        .values()
        .flat_map(|domain| domain.iter().flat_map(candidate_sets).map(str::to_owned))
        .collect();
    let mut set_vars: BTreeMap<(String, u16), usize> = BTreeMap::new();
    for set in &used_sets {
        let Some(tiers) = request.set_tiers.get(set) else {
            return Err(RequestError::UnknownSet { set: set.clone() });
        };
        for tier in tiers {
            let id = variables.len();
            variables.push(BinaryVariable {
                name: format!("set/{}/tier-{}", set, tier.pieces),
            });
            meanings.push(VariableMeaning::SetTier {
                set: set.clone(),
                pieces: tier.pieces,
            });
            set_vars.insert((set.clone(), tier.pieces), id);
        }
        let Some(tiers) = request.set_tiers.get(set) else {
            return Err(RequestError::UnknownSet { set: set.clone() });
        };
        rows.push(LinearRow {
            name: format!("set/{set}/at_most_one_tier"),
            terms: tiers
                .iter()
                .map(|t| LinearTerm {
                    variable: set_vars[&(set.clone(), t.pieces)],
                    coefficient: 1,
                })
                .collect(),
            relation: Relation::LessEqual,
            rhs: 1,
        });
        let mut terms: Vec<_> = candidates
            .values()
            .flat_map(|domain| {
                domain.iter().filter_map(|c| {
                    candidate_belongs_to(c, set).then_some(LinearTerm {
                        variable: gear_vars[&(c.slot, c.id.clone())],
                        coefficient: 1,
                    })
                })
            })
            .collect();
        terms.extend(tiers.iter().map(|t| LinearTerm {
            variable: set_vars[&(set.clone(), t.pieces)],
            coefficient: -i64::from(t.pieces),
        }));
        rows.push(LinearRow {
            name: format!("set/{set}/exact_piece_tier"),
            terms,
            relation: Relation::Equal,
            rhs: 0,
        });
    }

    // Enforce main/offhand compatibility without materializing one row for
    // every pair.  The old pairwise encoding was quadratic in the two weapon
    // domains and made a real-data Layer-1 model millions of rows large.
    // Aggregated rows are equivalent because the OffHand exact-one row means
    // at most one offhand term can be selected.  Conditional same-kind
    // weapons require both a same-kind choice and an active set grant; the
    // two rows below encode those conditions separately.
    if let (Some(main), Some(off)) = (
        candidates.get(&Slot::MainHand),
        candidates.get(&Slot::OffHand),
    ) {
        let tier_grants_for_kind = |kind: WeaponKind| {
            used_sets
                .iter()
                .flat_map(|set| {
                    request
                        .set_tiers
                        .get(set)
                        .into_iter()
                        .flat_map(move |tiers| {
                            tiers.iter().filter(move |tier| match kind {
                                WeaponKind::Melee => tier.dual_wield_melee,
                                WeaponKind::Ranged => tier.dual_wield_ranged,
                            })
                        })
                        .map(move |tier| (set.clone(), tier.pieces))
                })
                .collect::<Vec<_>>()
        };
        for m in main {
            if m.two_handed {
                if let Some(empty) = empty_offhand {
                    rows.push(LinearRow {
                        name: format!("weapon/two_handed/{}/requires_empty", m.id),
                        terms: vec![
                            LinearTerm {
                                variable: gear_vars[&(Slot::MainHand, m.id.clone())],
                                coefficient: -1,
                            },
                            LinearTerm {
                                variable: empty,
                                coefficient: 1,
                            },
                        ],
                        relation: Relation::GreaterEqual,
                        rhs: 0,
                    });
                }
            }
            let main_variable = gear_vars[&(Slot::MainHand, m.id.clone())];
            let mut mismatch = Vec::new();
            let mut native = Vec::new();
            let mut conditional = Vec::new();
            for o in off {
                let off_variable = gear_vars[&(Slot::OffHand, o.id.clone())];
                if m.two_handed
                    || o.two_handed
                    || o.weapon_kind
                        .is_some_and(|kind| m.weapon_kind != Some(kind))
                {
                    mismatch.push(off_variable);
                    continue;
                }
                match o.weapon_kind {
                    None => native.push(off_variable),
                    Some(kind) => {
                        let native_dual_wield = match kind {
                            WeaponKind::Melee => m.dual_wield_melee || o.dual_wield_melee,
                            WeaponKind::Ranged => m.dual_wield_ranged || o.dual_wield_ranged,
                        };
                        if native_dual_wield {
                            native.push(off_variable);
                        } else {
                            conditional.push(off_variable);
                        }
                    }
                }
            }
            if !mismatch.is_empty() {
                let mut terms = vec![LinearTerm {
                    variable: main_variable,
                    coefficient: 1,
                }];
                terms.extend(mismatch.into_iter().map(|variable| LinearTerm {
                    variable,
                    coefficient: 1,
                }));
                rows.push(LinearRow {
                    name: format!("weapon/incompatible/{}", m.id),
                    terms,
                    relation: Relation::LessEqual,
                    rhs: 1,
                });
            }
            let tier_grants = m.weapon_kind.map(tier_grants_for_kind).unwrap_or_default();
            let mut availability = vec![LinearTerm {
                variable: main_variable,
                coefficient: 1,
            }];
            if let Some(empty) = empty_offhand {
                availability.push(LinearTerm {
                    variable: empty,
                    coefficient: -1,
                });
            }
            availability.extend(native.iter().copied().map(|variable| LinearTerm {
                variable,
                coefficient: -1,
            }));
            availability.extend(tier_grants.iter().map(|(set, pieces)| LinearTerm {
                variable: set_vars[&(set.clone(), *pieces)],
                coefficient: -1,
            }));
            rows.push(LinearRow {
                name: format!("weapon/compatible_or_grant/{}", m.id),
                terms: availability,
                relation: Relation::LessEqual,
                rhs: 0,
            });
            if !conditional.is_empty() {
                let mut availability = vec![LinearTerm {
                    variable: main_variable,
                    coefficient: 1,
                }];
                if let Some(empty) = empty_offhand {
                    availability.push(LinearTerm {
                        variable: empty,
                        coefficient: -1,
                    });
                }
                availability.extend(native.into_iter().map(|variable| LinearTerm {
                    variable,
                    coefficient: -1,
                }));
                availability.extend(conditional.into_iter().map(|variable| LinearTerm {
                    variable,
                    coefficient: -1,
                }));
                rows.push(LinearRow {
                    name: format!("weapon/compatible_same_kind/{}", m.id),
                    terms: availability,
                    relation: Relation::LessEqual,
                    rhs: 0,
                });
            }
        }
    }

    for (index, resistance) in RESISTANCES.iter().enumerate() {
        let mut terms = Vec::new();
        for domain in candidates.values() {
            for candidate in domain {
                if candidate.resistances[index] != 0 {
                    terms.push(LinearTerm {
                        variable: gear_vars[&(candidate.slot, candidate.id.clone())],
                        coefficient: candidate.resistances[index],
                    });
                }
            }
        }
        for (set, tiers) in &request.set_tiers {
            if !used_sets.contains(set) {
                continue;
            }
            for tier in tiers {
                if tier.resistances[index] != 0 {
                    terms.push(LinearTerm {
                        variable: set_vars[&(set.clone(), tier.pieces)],
                        coefficient: tier.resistances[index],
                    });
                }
            }
        }
        rows.push(LinearRow {
            name: format!("resistance/{resistance:?}/floor"),
            terms,
            relation: Relation::GreaterEqual,
            rhs: request.resistance_floors[index] - request.base_resistances[index],
        });
    }

    let objective = Objective {
        sense: ObjectiveSense::Minimize,
        terms: candidates
            .iter()
            .flat_map(|(slot, domain)| {
                domain.iter().filter_map(|c| {
                    (request.baseline_empty.contains(slot)
                        || request.baseline.get(slot) != Some(&c.id))
                    .then_some(LinearTerm {
                        variable: gear_vars[&(*slot, c.id.clone())],
                        coefficient: 1,
                    })
                })
            })
            .chain(
                empty_offhand
                    .into_iter()
                    .filter(|_| !request.baseline_empty.contains(&Slot::OffHand))
                    .map(|variable| LinearTerm {
                        variable,
                        coefficient: 1,
                    }),
            )
            .collect(),
    };
    let fingerprint = fingerprint(&variables, &rows, &objective);
    Ok(CompiledLayer1 {
        model: BinaryLinearModel {
            variables,
            rows,
            objective,
            fingerprint,
        },
        variables: meanings,
        gear_memberships,
    })
}

fn candidate_sets(candidate: &GearCandidate) -> impl Iterator<Item = &str> {
    if candidate.set_memberships.is_empty() {
        candidate
            .set
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .into_iter()
    } else {
        candidate
            .set_memberships
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .into_iter()
    }
}

fn candidate_belongs_to(candidate: &GearCandidate, set: &str) -> bool {
    candidate_sets(candidate).any(|candidate_set| candidate_set == set)
}

fn validate_request(request: &Layer1Request) -> Result<(), RequestError> {
    for &slot in CANONICAL_SLOTS {
        if !request.domains.contains_key(&slot) {
            return Err(RequestError::MissingDomain { slot });
        }
    }
    for (slot, domain) in &request.domains {
        if domain.is_empty() && *slot != Slot::OffHand {
            return Err(RequestError::EmptyDomain { slot: *slot });
        }
        let mut seen = BTreeSet::new();
        for candidate in domain {
            if candidate.slot != *slot {
                return Err(RequestError::CandidateSlotMismatch {
                    slot: *slot,
                    candidate: candidate.id.clone(),
                });
            }
            if !seen.insert(candidate.id.clone()) {
                return Err(RequestError::DuplicateCandidate {
                    candidate: candidate.id.clone(),
                });
            }
            for set in candidate_sets(candidate) {
                if !request.set_tiers.contains_key(set) {
                    return Err(RequestError::UnknownSet {
                        set: set.to_string(),
                    });
                }
            }
        }
        if *slot != Slot::OffHand && domain.iter().all(|c| request.forbidden.contains(&c.id)) {
            return Err(RequestError::EmptyDomain { slot: *slot });
        }
    }
    for (slot, candidate) in &request.fixed {
        let Some(domain) = request.domains.get(slot) else {
            return Err(RequestError::UnknownFixedSlot { slot: *slot });
        };
        if request.forbidden.contains(candidate) {
            return Err(RequestError::FixedCandidateForbidden {
                slot: *slot,
                candidate: candidate.clone(),
            });
        }
        if !domain.iter().any(|c| c.id == *candidate) {
            return Err(RequestError::FixedCandidateMissing {
                slot: *slot,
                candidate: candidate.clone(),
            });
        }
    }
    for &slot in &request.empty_fixed {
        if slot != Slot::OffHand {
            return Err(RequestError::EmptyFixedNonOffhand { slot });
        }
        if request.fixed.contains_key(&slot) {
            return Err(RequestError::ConflictingFixedChoices { slot });
        }
    }
    for (set, tiers) in &request.set_tiers {
        let mut previous = 0;
        let mut seen = BTreeSet::new();
        for tier in tiers {
            if tier.pieces == 0 {
                return Err(RequestError::InvalidSetTier {
                    set: set.clone(),
                    pieces: tier.pieces,
                });
            }
            if !seen.insert(tier.pieces) {
                return Err(RequestError::DuplicateSetTier {
                    set: set.clone(),
                    pieces: tier.pieces,
                });
            }
            if tier.pieces < previous {
                return Err(RequestError::InvalidSetTier {
                    set: set.clone(),
                    pieces: tier.pieces,
                });
            }
            previous = tier.pieces;
        }
        let max_attainable = effective_set_max_count(request, set);
        if max_attainable > 0 {
            for pieces in 1..=max_attainable {
                if !seen.contains(&pieces) {
                    return Err(RequestError::MissingSetTier {
                        set: set.clone(),
                        pieces,
                    });
                }
            }
        }
    }
    // A set candidate must have exact-tier data.  This also catches an empty
    // set table, which otherwise would make every such candidate impossible.
    let effective_sets: BTreeSet<String> = request
        .set_tiers
        .keys()
        .filter(|set| effective_set_max_count(request, set) > 0)
        .cloned()
        .collect();
    for set in effective_sets {
        if request.set_tiers.get(&set).is_none_or(Vec::is_empty) {
            return Err(RequestError::MissingSetTier { set, pieces: 1 });
        }
    }
    Ok(())
}

/// Count slots that can effectively contribute a piece after policy
/// exclusions and fixed decisions.  A slot contributes at most one piece,
/// matching the authoritative set counter over the final equipped loadout.
fn effective_set_max_count(request: &Layer1Request, set: &str) -> u16 {
    request
        .domains
        .iter()
        .filter(|(slot, domain)| {
            if let Some(fixed) = request.fixed.get(slot) {
                return domain.iter().any(|candidate| {
                    candidate.id == *fixed
                        && !request.forbidden.contains(&candidate.id)
                        && candidate_belongs_to(candidate, set)
                });
            }
            domain.iter().any(|candidate| {
                !request.forbidden.contains(&candidate.id) && candidate_belongs_to(candidate, set)
            })
        })
        .count() as u16
}

fn fingerprint(
    variables: &[BinaryVariable],
    rows: &[LinearRow],
    objective: &Objective,
) -> ModelFingerprint {
    let mut h = Sha256::new();
    h.update(b"gdmm-constraint-model-v1\0");
    for variable in variables {
        h.update(variable.name.as_bytes());
        h.update([0]);
    }
    for row in rows {
        h.update(row.name.as_bytes());
        h.update([0]);
        h.update([match row.relation {
            Relation::LessEqual => 0,
            Relation::Equal => 1,
            Relation::GreaterEqual => 2,
        }]);
        h.update(row.rhs.to_le_bytes());
        for term in &row.terms {
            h.update((term.variable as u64).to_le_bytes());
            h.update(term.coefficient.to_le_bytes());
        }
    }
    h.update([match objective.sense {
        ObjectiveSense::Minimize => 0,
        ObjectiveSense::Maximize => 1,
    }]);
    for term in &objective.terms {
        h.update((term.variable as u64).to_le_bytes());
        h.update(term.coefficient.to_le_bytes());
    }
    ModelFingerprint(h.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn candidate(id: &str, slot: Slot) -> GearCandidate {
        GearCandidate {
            id: id.into(),
            slot,
            resistances: [0; 9],
            set_memberships: Vec::new(),
            set: None,
            weapon_kind: None,
            two_handed: false,
            dual_wield_melee: false,
            dual_wield_ranged: false,
        }
    }

    fn request() -> Layer1Request {
        let mut domains = BTreeMap::from([(
            Slot::Head,
            vec![candidate("z", Slot::Head), candidate("a", Slot::Head)],
        )]);
        for &slot in CANONICAL_SLOTS {
            domains
                .entry(slot)
                .or_insert_with(|| vec![candidate("a", slot)]);
        }
        Layer1Request {
            domains,
            ..Default::default()
        }
    }

    fn baseline_all_non_offhand(mut request: Layer1Request) -> Layer1Request {
        for (&slot, domain) in &request.domains {
            if slot != Slot::OffHand {
                request.baseline.insert(slot, domain[0].id.clone());
            }
        }
        request
    }

    #[test]
    fn candidate_counts_in_every_authoritative_set_membership() {
        let mut r = request();
        r.domains.get_mut(&Slot::Head).unwrap()[0].set_memberships =
            vec!["set-a".into(), "set-b".into()];
        r.domains.get_mut(&Slot::Head).unwrap()[0].set = Some("stale-denormalized".into());
        r.set_tiers.insert(
            "set-a".into(),
            vec![SetTier {
                pieces: 1,
                resistances: [0; 9],
                dual_wield_melee: false,
                dual_wield_ranged: false,
            }],
        );
        r.set_tiers.insert(
            "set-b".into(),
            vec![SetTier {
                pieces: 1,
                resistances: [0; 9],
                dual_wield_melee: false,
                dual_wield_ranged: false,
            }],
        );
        let model = compile_layer1(&r).unwrap().model;
        let selected = model
            .variables
            .iter()
            .position(|v| v.name == "gear/Head/z")
            .unwrap();
        for set in ["set-a", "set-b"] {
            let row = model
                .rows
                .iter()
                .find(|row| row.name == format!("set/{set}/exact_piece_tier"))
                .unwrap();
            assert!(row.terms.iter().any(|term| term.variable == selected));
        }
    }

    #[test]
    fn ordering_and_fingerprint_are_deterministic() {
        let a = compile_layer1(&request()).unwrap();
        let mut r = request();
        r.domains.get_mut(&Slot::Head).unwrap().reverse();
        let b = compile_layer1(&r).unwrap();
        assert_eq!(a.model.fingerprint, b.model.fingerprint);
        assert_eq!(a.model.variables[0].name, "gear/Head/a");
    }

    #[test]
    fn fixed_policy_and_change_budget_are_rows() {
        let mut r = request();
        r.fixed.insert(Slot::Head, "a".into());
        r.forbidden.insert("z".into());
        r.baseline.insert(Slot::Head, "a".into());
        r.max_base_changes = Some(0);
        let m = compile_layer1(&r).unwrap().model;
        assert!(m.rows.iter().any(|r| r.name.ends_with("/fixed")));
        assert!(m.rows.iter().any(|r| r.name == "base_change_budget"));
    }

    #[test]
    fn maximum_change_budget_uses_policy_anchor_not_repair_incumbent() {
        let mut r = request();
        r.domains
            .insert(Slot::Head, vec![candidate("b", Slot::Head)]);
        let policy_baseline = baseline_all_non_offhand(request()).baseline;
        r.baseline = policy_baseline.clone();
        r.baseline.insert(Slot::Head, "b".into());
        r.max_change_baseline = Some(policy_baseline);
        r.max_change_baseline_empty = Some(BTreeSet::new());
        r.min_base_changes = Some(1);
        r.max_base_changes = Some(1);

        let mut backend = crate::HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink)
            .expect("request should compile");
        assert!(matches!(outcome, KernelOutcome::Infeasible { .. }));
    }

    #[test]
    fn minimum_base_change_is_an_explicit_no_good_row() {
        let mut r = baseline_all_non_offhand(request());
        r.baseline.insert(Slot::Head, "a".into());
        r.min_base_changes = Some(1);
        let m = compile_layer1(&r).unwrap().model;
        let row = m
            .rows
            .iter()
            .find(|row| row.name == "base_change_minimum")
            .expect("repair minimum row");
        assert_eq!(row.relation, Relation::GreaterEqual);
        assert_eq!(row.rhs, 1);
    }

    #[test]
    fn invalid_request_never_calls_backend_and_no_fallback() {
        struct Fake(Cell<u32>);
        impl FeasibilityBackend for Fake {
            fn name(&self) -> &'static str {
                "fake"
            }
            fn solve(
                &mut self,
                _: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                self.0.set(self.0.get() + 1);
                panic!("must not call")
            }
        }
        let mut backend = Fake(Cell::new(0));
        let mut sink = VecEventSink::default();
        let mut r = request();
        r.domains.get_mut(&Slot::Head).unwrap().clear();
        assert!(matches!(
            solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink),
            Err(RequestError::EmptyDomain { .. })
        ));
        assert_eq!(backend.0.get(), 0);
    }

    #[test]
    fn missing_canonical_slot_is_rejected_before_backend() {
        let mut r = request();
        r.domains.remove(&Slot::Feet);
        assert!(matches!(
            compile_layer1(&r),
            Err(RequestError::MissingDomain { slot: Slot::Feet })
        ));
    }

    #[test]
    fn set_tier_is_exact_and_contributes_floor() {
        let mut r = request();
        r.domains.get_mut(&Slot::Head).unwrap()[0].set = Some("s".into());
        r.domains.get_mut(&Slot::Head).unwrap()[1].set = Some("s".into());
        r.set_tiers.insert(
            "s".into(),
            vec![SetTier {
                pieces: 1,
                resistances: [100; 9],
                dual_wield_melee: false,
                dual_wield_ranged: false,
            }],
        );
        let m = compile_layer1(&r).unwrap().model;
        assert!(m.rows.iter().any(|x| x.name == "set/s/exact_piece_tier"));
        assert!(m.rows.iter().any(|x| x.name == "resistance/Fire/floor"));
    }

    #[test]
    fn duplicate_set_tiers_are_reported_as_duplicates() {
        let mut r = request();
        r.domains.get_mut(&Slot::Head).unwrap()[0].set = Some("s".into());
        r.set_tiers.insert(
            "s".into(),
            vec![
                SetTier {
                    pieces: 1,
                    resistances: [0; 9],
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                },
                SetTier {
                    pieces: 1,
                    resistances: [0; 9],
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                },
            ],
        );
        assert!(matches!(
            compile_layer1(&r),
            Err(RequestError::DuplicateSetTier { pieces: 1, .. })
        ));
    }

    #[test]
    fn forbidden_set_candidates_do_not_require_unreachable_tiers() {
        let mut r = request();
        let set_candidate = |id: &str, slot: Slot| {
            let mut c = candidate(id, slot);
            c.set = Some("unreachable".into());
            c
        };
        r.domains.insert(
            Slot::Head,
            vec![
                set_candidate("set-head", Slot::Head),
                candidate("head", Slot::Head),
            ],
        );
        r.domains.insert(
            Slot::Shoulders,
            vec![
                set_candidate("set-shoulders", Slot::Shoulders),
                candidate("shoulders", Slot::Shoulders),
            ],
        );
        r.domains.insert(
            Slot::Chest,
            vec![
                set_candidate("set-chest", Slot::Chest),
                candidate("chest", Slot::Chest),
            ],
        );
        r.forbidden.extend([
            "set-head".into(),
            "set-shoulders".into(),
            "set-chest".into(),
        ]);
        r.set_tiers.insert(
            "unreachable".into(),
            vec![SetTier {
                pieces: 1,
                resistances: [0; 9],
                dual_wield_melee: false,
                dual_wield_ranged: false,
            }],
        );
        assert!(compile_layer1(&r).is_ok());
    }

    #[test]
    fn two_hand_and_dual_wield_constraints_are_explicit() {
        let mut r = request();
        r.domains.remove(&Slot::MainHand);
        r.domains.remove(&Slot::OffHand);
        let mut main = candidate("main", Slot::MainHand);
        main.two_handed = true;
        let off = candidate("off", Slot::OffHand);
        r.domains.insert(Slot::MainHand, vec![main]);
        r.domains.insert(Slot::OffHand, vec![off]);
        let m = compile_layer1(&r).unwrap().model;
        assert!(
            m.rows
                .iter()
                .any(|x| x.name.contains("weapon/incompatible"))
        );
    }

    #[test]
    fn dual_wield_grant_and_set_grant_relax_only_matching_pairs() {
        let mut r = request();
        let mut main = candidate("main", Slot::MainHand);
        main.weapon_kind = Some(WeaponKind::Melee);
        let mut off = candidate("off", Slot::OffHand);
        off.weapon_kind = Some(WeaponKind::Melee);
        r.domains.insert(Slot::MainHand, vec![main]);
        r.domains.insert(Slot::OffHand, vec![off]);
        r.domains.get_mut(&Slot::Head).unwrap()[0].set = Some("duelist".into());
        r.domains.get_mut(&Slot::Shoulders).unwrap()[0].set = Some("duelist".into());
        r.set_tiers.insert(
            "duelist".into(),
            vec![
                SetTier {
                    pieces: 1,
                    resistances: [0; 9],
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                },
                SetTier {
                    pieces: 2,
                    resistances: [0; 9],
                    dual_wield_melee: true,
                    dual_wield_ranged: false,
                },
            ],
        );
        let m = compile_layer1(&r).unwrap().model;
        let row = m
            .rows
            .iter()
            .find(|x| x.name == "weapon/compatible_or_grant/main")
            .expect("set grant still has a guarded aggregate row");
        assert!(row.terms.iter().any(|t| t.coefficient == -1));

        let mut r = request();
        r.domains.remove(&Slot::MainHand);
        r.domains.remove(&Slot::OffHand);
        let mut main = candidate("main", Slot::MainHand);
        main.weapon_kind = Some(WeaponKind::Melee);
        main.dual_wield_melee = true;
        let mut off = candidate("off", Slot::OffHand);
        off.weapon_kind = Some(WeaponKind::Melee);
        r.domains.insert(Slot::MainHand, vec![main]);
        r.domains.insert(Slot::OffHand, vec![off]);
        let m = compile_layer1(&r).unwrap().model;
        assert!(
            !m.rows
                .iter()
                .any(|x| x.name.contains("weapon/incompatible"))
        );
    }

    #[test]
    fn solved_assignment_translates_only_to_gear_choices() {
        struct PickFirst;
        impl FeasibilityBackend for PickFirst {
            fn name(&self) -> &'static str {
                "pick-first"
            }
            fn solve(
                &mut self,
                model: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                let mut selected = vec![0.0; model.variables.len()];
                for (i, variable) in model.variables.iter().enumerate() {
                    if variable.name.ends_with("/a") {
                        selected[i] = 1.0;
                    }
                }
                BackendOutcome::Solved {
                    assignment: BinaryAssignment { selected },
                    telemetry: BackendTelemetry::default(),
                }
            }
        }
        let mut backend = PickFirst;
        let mut sink = VecEventSink::default();
        let outcome =
            solve_layer1(&request(), &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved {
            assignment,
            telemetry,
        } = outcome
        else {
            panic!("fake backend should solve")
        };
        assert_eq!(
            assignment.choices[&Slot::Head],
            GearChoice::Item("a".into())
        );
        assert_eq!(telemetry.solve_requests, 1);
    }

    #[test]
    fn malformed_backend_assignments_fail_closed_with_typed_diagnostics() {
        struct Malformed(&'static str);
        impl FeasibilityBackend for Malformed {
            fn name(&self) -> &'static str {
                "malformed"
            }
            fn solve(
                &mut self,
                model: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                let selected = match self.0 {
                    "short" => vec![0.0],
                    "fractional" => {
                        let mut values = vec![0.0; model.variables.len()];
                        values[0] = 0.5;
                        values
                    }
                    "multiple" => {
                        let mut values = vec![0.0; model.variables.len()];
                        values[0] = 1.0;
                        values[1] = 1.0;
                        values
                    }
                    "missing" => vec![0.0; model.variables.len()],
                    _ => unreachable!(),
                };
                BackendOutcome::Solved {
                    assignment: BinaryAssignment { selected },
                    telemetry: BackendTelemetry::default(),
                }
            }
        }
        for (kind, code) in [
            ("short", "MALFORMED_ASSIGNMENT_LENGTH"),
            ("fractional", "MALFORMED_ASSIGNMENT_VALUE"),
            ("multiple", "MALFORMED_ASSIGNMENT_MULTIPLE"),
            ("missing", "MALFORMED_ASSIGNMENT_MISSING"),
        ] {
            let mut backend = Malformed(kind);
            let mut sink = VecEventSink::default();
            let outcome =
                solve_layer1(&request(), &mut backend, SolveLimits::default(), &mut sink).unwrap();
            let KernelOutcome::BackendFailure {
                diagnostics,
                telemetry,
            } = outcome
            else {
                panic!("{kind} must fail closed")
            };
            assert_eq!(diagnostics.operation, "translate_assignment");
            assert_eq!(diagnostics.code, code);
            assert_eq!(telemetry.status, SolveStatus::BackendFailure);
            assert!(matches!(
                sink.0.last(),
                Some(KernelEvent::SolveFinished {
                    status: SolveStatus::BackendFailure
                })
            ));
        }
    }

    #[test]
    fn selected_set_tier_must_match_selected_gear_count() {
        struct MissingTier;
        impl FeasibilityBackend for MissingTier {
            fn name(&self) -> &'static str {
                "missing-tier"
            }
            fn solve(
                &mut self,
                model: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                let selected = model
                    .variables
                    .iter()
                    .map(|variable| {
                        ((variable.name.ends_with("/a")
                            && !variable.name.starts_with("gear/Off Hand/"))
                            || variable.name == "gear/OffHand/Empty") as u8
                            as f64
                    })
                    .collect();
                BackendOutcome::Solved {
                    assignment: BinaryAssignment { selected },
                    telemetry: BackendTelemetry::default(),
                }
            }
        }
        let mut request = request();
        request
            .domains
            .get_mut(&Slot::Head)
            .unwrap()
            .iter_mut()
            .find(|candidate| candidate.id == "a")
            .unwrap()
            .set_memberships = vec!["set".into()];
        request.set_tiers.insert(
            "set".into(),
            vec![SetTier {
                pieces: 1,
                resistances: [0; 9],
                dual_wield_melee: false,
                dual_wield_ranged: false,
            }],
        );
        let mut backend = MissingTier;
        let mut sink = VecEventSink::default();
        let outcome =
            solve_layer1(&request, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::BackendFailure { diagnostics, .. } = outcome else {
            panic!("missing selected set tier must fail closed: {outcome:?}")
        };
        assert_eq!(diagnostics.code, "MALFORMED_ASSIGNMENT_SET_TIER");
    }

    #[test]
    fn empty_offhand_is_explicit_and_two_hand_forces_it() {
        let mut r = request();
        r.domains.get_mut(&Slot::MainHand).unwrap()[0].two_handed = true;
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("two-handed main hand should permit empty offhand")
        };
        assert_eq!(assignment.choices[&Slot::OffHand], GearChoice::Empty);
    }

    #[test]
    fn one_hand_empty_and_frozen_empty_offhand_are_supported() {
        let mut r = request();
        r.empty_fixed.insert(Slot::OffHand);
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("frozen empty offhand should solve")
        };
        assert_eq!(assignment.choices[&Slot::OffHand], GearChoice::Empty);
    }

    #[test]
    fn empty_offhand_domain_may_have_zero_item_candidates() {
        let mut r = request();
        r.domains.insert(Slot::OffHand, Vec::new());
        r.domains.get_mut(&Slot::MainHand).unwrap()[0].two_handed = true;
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("empty offhand domain should compile")
        };
        assert_eq!(assignment.choices[&Slot::OffHand], GearChoice::Empty);
    }

    #[test]
    fn base_change_budget_counts_item_empty_transitions_both_directions() {
        let mut from_item = baseline_all_non_offhand(request());
        from_item.baseline.insert(Slot::OffHand, "a".into());
        from_item.max_base_changes = Some(0);
        from_item.empty_fixed.insert(Slot::OffHand);
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome =
            solve_layer1(&from_item, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        assert!(matches!(outcome, KernelOutcome::Infeasible { .. }));

        from_item.max_base_changes = Some(1);
        let outcome =
            solve_layer1(&from_item, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("one item-to-empty change should be allowed")
        };
        assert_eq!(assignment.choices[&Slot::OffHand], GearChoice::Empty);

        let mut from_empty = baseline_all_non_offhand(request());
        from_empty.baseline_empty.insert(Slot::OffHand);
        from_empty.max_base_changes = Some(0);
        from_empty.fixed.insert(Slot::OffHand, "a".into());
        let outcome =
            solve_layer1(&from_empty, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        assert!(matches!(outcome, KernelOutcome::Infeasible { .. }));

        from_empty.max_base_changes = Some(1);
        let outcome =
            solve_layer1(&from_empty, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("one empty-to-item change should be allowed")
        };
        assert_eq!(
            assignment.choices[&Slot::OffHand],
            GearChoice::Item("a".into())
        );

        let mut unchanged_empty = baseline_all_non_offhand(request());
        unchanged_empty.baseline_empty.insert(Slot::OffHand);
        unchanged_empty.max_base_changes = Some(0);
        unchanged_empty.empty_fixed.insert(Slot::OffHand);
        let outcome = solve_layer1(
            &unchanged_empty,
            &mut backend,
            SolveLimits::default(),
            &mut sink,
        )
        .unwrap();
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("empty-to-empty should be unchanged")
        };
        assert_eq!(assignment.choices[&Slot::OffHand], GearChoice::Empty);

        let mut unchanged_item = baseline_all_non_offhand(request());
        unchanged_item.baseline.insert(Slot::OffHand, "a".into());
        unchanged_item.max_base_changes = Some(0);
        unchanged_item.fixed.insert(Slot::OffHand, "a".into());
        let outcome = solve_layer1(
            &unchanged_item,
            &mut backend,
            SolveLimits::default(),
            &mut sink,
        )
        .unwrap();
        assert!(matches!(outcome, KernelOutcome::Solved { .. }));
    }

    #[test]
    fn nonempty_offhand_is_infeasible_with_two_handed_main() {
        let mut r = request();
        r.domains.get_mut(&Slot::MainHand).unwrap()[0].two_handed = true;
        r.fixed.insert(Slot::OffHand, "a".into());
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&r, &mut backend, SolveLimits::default(), &mut sink).unwrap();
        assert!(matches!(outcome, KernelOutcome::Infeasible { .. }));
    }

    #[test]
    fn invalid_limits_are_rejected_and_emit_an_event() {
        struct Never;
        impl FeasibilityBackend for Never {
            fn name(&self) -> &'static str {
                "never"
            }
            fn solve(
                &mut self,
                _: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                panic!("invalid limits must not call backend")
            }
        }
        let mut backend = Never;
        let mut sink = VecEventSink::default();
        let result = solve_layer1(
            &request(),
            &mut backend,
            SolveLimits {
                max_nodes: Some(0),
                ..Default::default()
            },
            &mut sink,
        );
        assert!(matches!(result, Err(RequestError::InvalidLimits)));
        assert_eq!(sink.0, vec![KernelEvent::RequestRejected]);
    }

    #[test]
    fn typed_backend_statuses_are_preserved() {
        struct Fake;
        impl FeasibilityBackend for Fake {
            fn name(&self) -> &'static str {
                "fake"
            }
            fn solve(
                &mut self,
                _: &BinaryLinearModel,
                _: SolveLimits,
                _: &mut dyn EventSink,
            ) -> BackendOutcome {
                BackendOutcome::Limit {
                    diagnostics: BackendDiagnostics {
                        operation: "solve".into(),
                        code: "LIMIT".into(),
                        message: "budget".into(),
                    },
                    telemetry: BackendTelemetry::default(),
                }
            }
        }
        let mut backend = Fake;
        let mut sink = NullEventSink;
        let out =
            solve_layer1(&request(), &mut backend, SolveLimits::default(), &mut sink).unwrap();
        assert!(matches!(out, KernelOutcome::Limit { .. }));
    }

    #[test]
    fn defensive_life_is_an_adapter_boundary() {
        // Layer 1 receives already-normalized vitality contributions.  Raw
        // `defensiveLife` must be mapped by the gd-model adapter, not here.
        let c = candidate("life", Slot::Head);
        assert_eq!(c.resistances[Resistance::Vitality as usize], 0);
    }
}
