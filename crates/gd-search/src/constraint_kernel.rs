//! Production Layer-1 feasibility service.
//!
//! This module is the adapter between the ordinary gdmm model and the
//! solver-independent model in `gd-constraints`.  The adapter owns all game
//! data projection and all authoritative gates.  The backend only sees a
//! binary model and can never become an alternate game validator.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use gd_constraints::{
    BackendDiagnostics, CANONICAL_SLOTS, FeasibilityBackend, GearAssignment, GearCandidate,
    GearChoice, KernelEvent, KernelOutcome, KernelTelemetry, Layer1Request, ModelStats,
    RESISTANCES, Resistance, ResourceVector, SetTier, SolveLimits, SolveStatus, WeaponKind,
};
use gd_evaluator::build::{Evaluator, fold_build_base};
use gd_evaluator::quality::{BuildConstraints, ConstraintReport};
use gd_model::build_policy::{CompiledBuildPolicy, CompiledSlotBase};
use gd_model::build_spec::Build;
use gd_model::charsheet::{self, CharConfig};
use gd_model::damage;
use gd_model::items::{self, Item, ItemDb, SetRecord, Slot};
use gd_model::validation::{BuildValidator, BuildViolation};

/// Candidate input for one canonical slot.  Candidate semantics always come
/// from the authoritative `ItemDb`; callers provide record paths only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer1Candidates(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layer1Error {
    InvalidRequest { code: &'static str, message: String },
    UnsupportedPolicy { code: &'static str, message: String },
    UnsupportedConstraint { code: &'static str, message: String },
    UnsupportedField { code: &'static str, message: String },
    Translation { code: &'static str, message: String },
    AuthoritativeRejection { code: &'static str, message: String },
}

impl std::fmt::Display for Layer1Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest { code, message }
            | Self::UnsupportedPolicy { code, message }
            | Self::UnsupportedConstraint { code, message }
            | Self::UnsupportedField { code, message }
            | Self::Translation { code, message }
            | Self::AuthoritativeRejection { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

impl std::error::Error for Layer1Error {}

/// All context needed to solve and validate one Layer-1 request.
pub struct Layer1ServiceRequest<'a> {
    pub template: Build,
    pub candidates: BTreeMap<Slot, Layer1Candidates>,
    /// Base decisions fixed by the caller (for repair, usually the slots not
    /// selected for destruction). Policy pins are merged with these and a
    /// conflicting pin is rejected before solver work begins.
    pub fixed: BTreeMap<Slot, String>,
    /// Repair-owned slots whose complete per-slot state must survive base
    /// translation byte-for-byte. Ordinary Layer-1 callers leave this empty.
    pub preserve_all: BTreeSet<Slot>,
    pub policy: Option<&'a CompiledBuildPolicy>,
    pub baseline: Option<&'a Build>,
    pub constraints: &'a BuildConstraints,
    pub evaluator: &'a Evaluator<'a>,
    pub character: &'a CharConfig,
    pub validator: &'a BuildValidator<'a>,
    pub limits: SolveLimits,
}

/// Disposition of non-modeled per-slot state during translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateDisposition {
    PreservedFrozen,
    PreservedIndependentlyFrozen,
    ClearedFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotDisposition {
    pub prefix: StateDisposition,
    pub suffix: StateDisposition,
    pub ascended: StateDisposition,
    pub component: StateDisposition,
    pub augment: StateDisposition,
    pub rolls: StateDisposition,
    pub relic_bonus: StateDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranslationDisposition {
    pub slots: BTreeMap<Slot, SlotDisposition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthoritativeGates {
    pub complete: bool,
    pub validator: bool,
    pub policy: bool,
    pub requirements: bool,
    pub constraint_report: bool,
    pub set_parity: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Layer1Validated {
    pub build: Build,
    pub gates: AuthoritativeGates,
    pub translation: TranslationDisposition,
    pub constraint_report: ConstraintReport,
    pub telemetry: KernelTelemetry,
}

#[derive(Debug, Clone)]
pub enum Layer1Outcome {
    Validated(Layer1Validated),
    InvalidRequest {
        error: Layer1Error,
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
    TranslationFailure {
        error: Layer1Error,
        telemetry: KernelTelemetry,
    },
    AuthoritativeRejection {
        error: Layer1Error,
        gates: AuthoritativeGates,
        build: Build,
        translation: TranslationDisposition,
        telemetry: KernelTelemetry,
    },
}

/// A bounded base-gear repair request. Candidate domains are supplied only
/// for `free_slots`; every other slot is fixed to the authoritative baseline.
/// This API deliberately exposes no evaluator quality or search strategy.
pub struct RestrictedRepairRequest<'a> {
    pub baseline: &'a Build,
    pub free_slots: BTreeSet<Slot>,
    pub candidates: BTreeMap<Slot, Layer1Candidates>,
    pub policy: Option<&'a CompiledBuildPolicy>,
    pub constraints: &'a BuildConstraints,
    pub evaluator: &'a Evaluator<'a>,
    pub character: &'a CharConfig,
    pub validator: &'a BuildValidator<'a>,
    pub limits: SolveLimits,
    /// Minimum number of base decisions that must differ from the baseline.
    /// `None` preserves the original restricted-repair contract of one
    /// required change.
    pub min_base_changes: Option<u32>,
    /// Optional maximum number of base decisions that may differ from the
    /// baseline. `None` means no repair-distance ceiling.
    pub max_base_changes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairChangedSlot {
    pub slot: Slot,
    pub baseline: GearChoice,
    pub repaired: GearChoice,
}

#[derive(Debug, Clone)]
pub struct RepairValidated {
    pub build: Build,
    pub assignment: GearAssignment,
    pub changed_slots: Vec<RepairChangedSlot>,
    pub dispositions: TranslationDisposition,
    pub gates: AuthoritativeGates,
    pub constraint_report: ConstraintReport,
    pub telemetry: KernelTelemetry,
}

#[derive(Debug, Clone)]
pub enum RepairOutcome {
    Repaired(RepairValidated),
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
    InvalidBaseline {
        error: Layer1Error,
    },
    InvalidRequest {
        error: Layer1Error,
    },
    TranslationFailure {
        error: Layer1Error,
        telemetry: KernelTelemetry,
    },
    AuthoritativeRejection {
        error: Layer1Error,
        gates: AuthoritativeGates,
        build: Build,
        dispositions: TranslationDisposition,
        telemetry: KernelTelemetry,
    },
}

/// A repair stage that can consume a pending base-gear assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositionStage {
    Addons,
    Attributes,
    Skills,
}

impl CompositionStage {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Addons => "addons",
            Self::Attributes => "attributes",
            Self::Skills => "skills",
        }
    }
}

/// Explicit authorization for the existing specialized repair stages.
/// `false` means that the stage cannot run for this composition request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompositionStages {
    pub addons: bool,
    pub attributes: bool,
    pub skills: bool,
}

impl CompositionStages {
    pub const fn allows(self, stage: CompositionStage) -> bool {
        match stage {
            CompositionStage::Addons => self.addons,
            CompositionStage::Attributes => self.attributes,
            CompositionStage::Skills => self.skills,
        }
    }
}

/// One non-level item requirement deficit that a downstream attribute stage
/// can repair. Item level requirements never appear here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeRequirementDeficit {
    pub slot: Slot,
    pub item: String,
    pub strength: u32,
    pub dexterity: u32,
    pub intelligence: u32,
}

/// A base-gear assignment that passed kernel-owned gates and can enter the
/// explicitly authorized specialized repair stages.
#[derive(Debug, Clone)]
pub struct CompositionKernelCandidate {
    pub build: Build,
    pub assignment: GearAssignment,
    pub changed_slots: Vec<RepairChangedSlot>,
    pub dispositions: TranslationDisposition,
    pub gates: AuthoritativeGates,
    pub attribute_deficits: Vec<AttributeRequirementDeficit>,
    pub telemetry: KernelTelemetry,
}

/// A composition-aware base-gear request. The strict [`ConstraintKernel::repair`]
/// path remains unchanged for callers that require every gate immediately.
pub struct CompositionRepairRequest<'a> {
    pub repair: RestrictedRepairRequest<'a>,
    pub stages: CompositionStages,
}

#[derive(Debug, Clone)]
pub enum CompositionKernelOutcome {
    Candidate(Box<CompositionKernelCandidate>),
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
    InvalidRequest {
        error: Layer1Error,
    },
    StageNotPermitted {
        stage: CompositionStage,
        message: String,
    },
    KernelRejection {
        error: Layer1Error,
        gates: AuthoritativeGates,
        build: Build,
        dispositions: TranslationDisposition,
        telemetry: KernelTelemetry,
    },
}

/// Solver-independent service boundary.  `B` is deliberately supplied by
/// the caller so tests and a future backend can replace HiGHS without
/// changing model extraction or authoritative validation.
#[derive(Debug, Clone)]
pub struct ConstraintKernel<B> {
    backend: B,
}

impl<B> ConstraintKernel<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B: FeasibilityBackend> ConstraintKernel<B> {
    pub fn solve(&mut self, request: &Layer1ServiceRequest<'_>) -> Layer1Outcome {
        let started = Instant::now();
        let model_request = match extract_request(request) {
            Ok(r) => r,
            Err(error) => return Layer1Outcome::InvalidRequest { error },
        };
        let meter = request.evaluator.cache.work_meter();
        let mut sink = WorkMeterEventSink { meter };
        let solved = match gd_constraints::solve_layer1(
            &model_request,
            &mut self.backend,
            request.limits,
            &mut sink,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return Layer1Outcome::InvalidRequest {
                    error: Layer1Error::InvalidRequest {
                        code: "MODEL_REQUEST",
                        message: error.to_string(),
                    },
                };
            }
        };
        match solved {
            KernelOutcome::Infeasible {
                diagnostics,
                telemetry,
            } => Layer1Outcome::Infeasible {
                diagnostics,
                telemetry,
            },
            KernelOutcome::Limit {
                diagnostics,
                telemetry,
            } => Layer1Outcome::Limit {
                diagnostics,
                telemetry,
            },
            KernelOutcome::BackendFailure {
                diagnostics,
                telemetry,
            } => Layer1Outcome::BackendFailure {
                diagnostics,
                telemetry,
            },
            KernelOutcome::Solved {
                assignment,
                telemetry,
            } => {
                request.evaluator.cache.record_kernel_translation();
                let (build, disposition) = match translate_build(request, &assignment) {
                    Ok(value) => value,
                    Err(error) => {
                        return Layer1Outcome::TranslationFailure { error, telemetry };
                    }
                };
                let (gates, report) = authoritative_gates(request, &model_request, &build, true);
                if gates.complete
                    && gates.validator
                    && gates.policy
                    && gates.requirements
                    && gates.constraint_report
                    && gates.set_parity
                {
                    Layer1Outcome::Validated(Layer1Validated {
                        build,
                        gates,
                        translation: disposition,
                        constraint_report: report.expect("complete gate computes a report"),
                        telemetry,
                    })
                } else {
                    Layer1Outcome::AuthoritativeRejection {
                        error: Layer1Error::AuthoritativeRejection {
                            code: "GATE_FAILED",
                            message: gates.violations.join("; "),
                        },
                        gates,
                        build,
                        translation: disposition,
                        telemetry,
                    }
                }
            }
        }
        .with_elapsed(started.elapsed())
    }

    /// Solve one restricted base-gear repair. The baseline is validated
    /// before the backend is called; backend failures and all authoritative
    /// gate failures are returned without fallback or retry.
    pub fn repair(&mut self, request: &RestrictedRepairRequest<'_>) -> RepairOutcome {
        let meter = request.evaluator.cache.work_meter();
        meter.record_kernel_repair_request();
        if request.free_slots.is_empty() {
            return RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "EMPTY_FREE_SLOTS",
                    message: "restricted repair requires at least one free slot".into(),
                },
            };
        }
        if let Some(&slot) = CANONICAL_SLOTS.iter().find(|&&slot| {
            slot != Slot::OffHand && !request.baseline.gear.items.contains_key(&slot)
        }) {
            return RepairOutcome::InvalidBaseline {
                error: Layer1Error::InvalidRequest {
                    code: "INCOMPLETE_BASELINE",
                    message: format!("baseline lacks required slot {}", slot.name()),
                },
            };
        }
        for (&slot, path) in &request.baseline.gear.items {
            let Some(item) = find_item(request.evaluator.items, path) else {
                return RepairOutcome::InvalidBaseline {
                    error: Layer1Error::InvalidRequest {
                        code: "UNKNOWN_BASELINE_ITEM",
                        message: format!("baseline item {path} is not in ItemDb"),
                    },
                };
            };
            if !items::item_fills_slot(item, slot)
                || !request.evaluator.items.is_player_usable(path)
            {
                return RepairOutcome::InvalidBaseline {
                    error: Layer1Error::InvalidRequest {
                        code: "ILLEGAL_BASELINE_ITEM",
                        message: format!(
                            "baseline item {path} cannot legally fill {}",
                            slot.name()
                        ),
                    },
                };
            }
        }
        if !request.baseline.gear.items.contains_key(&Slot::OffHand) {
            let has_offhand_state = request.baseline.gear.prefix.contains_key(&Slot::OffHand)
                || request.baseline.gear.suffix.contains_key(&Slot::OffHand)
                || request.baseline.gear.ascended.contains_key(&Slot::OffHand)
                || request.baseline.gear.component.contains_key(&Slot::OffHand)
                || request.baseline.gear.augment.contains_key(&Slot::OffHand)
                || request
                    .baseline
                    .rolls
                    .keys()
                    .any(|name| Slot::OffHand.name().eq_ignore_ascii_case(name));
            if has_offhand_state {
                return RepairOutcome::InvalidBaseline {
                    error: Layer1Error::InvalidRequest {
                        code: "ABSENT_OFFHAND_STATE",
                        message: "an absent OffHand cannot carry per-slot state".into(),
                    },
                };
            }
        }
        let service = match restricted_service_request(request) {
            Ok(service) => service,
            Err(error) => return RepairOutcome::InvalidRequest { error },
        };
        let mut model_request = match extract_request(&service) {
            Ok(model) => model,
            Err(error) => return RepairOutcome::InvalidRequest { error },
        };
        let minimum = request.min_base_changes.unwrap_or(1);
        if minimum == 0 {
            return RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "ZERO_MIN_BASE_CHANGES",
                    message: "restricted repair requires at least one base change".into(),
                },
            };
        }
        let maximum = effective_max_base_changes(
            request.max_base_changes,
            request
                .policy
                .and_then(|policy| policy.change_budgets.max_gear_base_changes),
        );
        if maximum.is_some_and(|maximum| minimum > maximum) {
            return RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "MIN_EXCEEDS_EFFECTIVE_MAX",
                    message: format!(
                        "minimum base changes {minimum} exceed the effective maximum {}",
                        maximum.expect("checked Some")
                    ),
                },
            };
        }
        if minimum as usize > request.free_slots.len() {
            return RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "MIN_EXCEEDS_FREE_SLOTS",
                    message: format!(
                        "minimum base changes {minimum} exceed {} free slots",
                        request.free_slots.len()
                    ),
                },
            };
        }
        model_request.min_base_changes = Some(minimum);
        model_request.max_base_changes = maximum;
        let (baseline_gates, _) =
            authoritative_gates(&service, &model_request, request.baseline, false);
        if !baseline_gates.complete
            || !baseline_gates.validator
            || !baseline_gates.policy
            || !baseline_gates.requirements
            || !baseline_gates.constraint_report
        {
            return RepairOutcome::InvalidBaseline {
                error: Layer1Error::InvalidRequest {
                    code: "INVALID_BASELINE",
                    message: baseline_gates.violations.join("; "),
                },
            };
        }
        let mut sink = WorkMeterEventSink { meter };
        let solved = match gd_constraints::solve_layer1(
            &model_request,
            &mut self.backend,
            service.limits,
            &mut sink,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return RepairOutcome::InvalidRequest {
                    error: Layer1Error::InvalidRequest {
                        code: "MODEL_REQUEST",
                        message: error.to_string(),
                    },
                };
            }
        };
        let KernelOutcome::Solved {
            assignment,
            telemetry,
        } = solved
        else {
            return match solved {
                KernelOutcome::Infeasible {
                    diagnostics,
                    telemetry,
                } => RepairOutcome::Infeasible {
                    diagnostics,
                    telemetry,
                },
                KernelOutcome::Limit {
                    diagnostics,
                    telemetry,
                } => RepairOutcome::Limit {
                    diagnostics,
                    telemetry,
                },
                KernelOutcome::BackendFailure {
                    diagnostics,
                    telemetry,
                } => RepairOutcome::BackendFailure {
                    diagnostics,
                    telemetry,
                },
                KernelOutcome::Solved { .. } => unreachable!(),
            };
        };
        request.evaluator.cache.record_kernel_translation();
        let (build, dispositions) = match translate_build(&service, &assignment) {
            Ok(value) => value,
            Err(error) => return RepairOutcome::TranslationFailure { error, telemetry },
        };
        let changed_slots = changed_slots(request.baseline, &assignment);
        if changed_slots.is_empty() {
            return RepairOutcome::TranslationFailure {
                error: Layer1Error::Translation {
                    code: "NO_BASE_CHANGE",
                    message: "solver returned the unchanged baseline despite the repair no-good"
                        .into(),
                },
                telemetry,
            };
        }
        let (gates, report) = authoritative_gates(&service, &model_request, &build, true);
        if gates.complete
            && gates.validator
            && gates.policy
            && gates.requirements
            && gates.constraint_report
            && gates.set_parity
        {
            RepairOutcome::Repaired(RepairValidated {
                build,
                assignment,
                changed_slots,
                dispositions,
                gates,
                constraint_report: report.expect("complete gate computes a report"),
                telemetry,
            })
        } else {
            RepairOutcome::AuthoritativeRejection {
                error: Layer1Error::AuthoritativeRejection {
                    code: "GATE_FAILED",
                    message: gates.violations.join("; "),
                },
                gates,
                build,
                dispositions,
                telemetry,
            }
        }
    }

    /// Solve base gear for a composition-aware repair. The strict repair
    /// method remains the default. This path accepts only an attribute
    /// requirement deficit as an intermediate state for a named downstream
    /// stage; level requirements and all other kernel failures remain hard.
    pub fn repair_composed(
        &mut self,
        request: &CompositionRepairRequest<'_>,
    ) -> CompositionKernelOutcome {
        if let Some(stage) = disallowed_requested_stage(request) {
            return CompositionKernelOutcome::StageNotPermitted {
                stage,
                message: format!(
                    "the compiled build policy does not permit the {} repair stage",
                    stage.name()
                ),
            };
        }
        let outcome = self.repair(&request.repair);
        match outcome {
            RepairOutcome::Repaired(value) => {
                if effective_skill_signature(request.repair.evaluator, request.repair.baseline)
                    != effective_skill_signature(request.repair.evaluator, &value.build)
                    && !request.stages.skills
                {
                    return CompositionKernelOutcome::StageNotPermitted {
                        stage: CompositionStage::Skills,
                        message: "the repair changes effective skill bonuses, but the skill stage is not authorized".into(),
                    };
                }
                CompositionKernelOutcome::Candidate(Box::new(CompositionKernelCandidate {
                    build: value.build,
                    assignment: value.assignment,
                    changed_slots: value.changed_slots,
                    dispositions: value.dispositions,
                    gates: value.gates,
                    attribute_deficits: Vec::new(),
                    telemetry: value.telemetry,
                }))
            }
            RepairOutcome::Infeasible {
                diagnostics,
                telemetry,
            } => CompositionKernelOutcome::Infeasible {
                diagnostics,
                telemetry,
            },
            RepairOutcome::Limit {
                diagnostics,
                telemetry,
            } => CompositionKernelOutcome::Limit {
                diagnostics,
                telemetry,
            },
            RepairOutcome::BackendFailure {
                diagnostics,
                telemetry,
            } => CompositionKernelOutcome::BackendFailure {
                diagnostics,
                telemetry,
            },
            RepairOutcome::InvalidBaseline { error } | RepairOutcome::InvalidRequest { error } => {
                CompositionKernelOutcome::InvalidRequest { error }
            }
            RepairOutcome::TranslationFailure {
                error,
                telemetry: _,
            } => CompositionKernelOutcome::InvalidRequest { error },
            RepairOutcome::AuthoritativeRejection {
                error,
                gates,
                build,
                dispositions,
                telemetry,
            } => match attribute_requirement_deficits(&request.repair, &build) {
                Ok(attribute_deficits) if !attribute_deficits.is_empty() => {
                    if !request.stages.attributes {
                        return CompositionKernelOutcome::StageNotPermitted {
                            stage: CompositionStage::Attributes,
                            message: "the repair requires attribute changes, but the attribute stage is not authorized".into(),
                        };
                    }
                    let service = match restricted_service_request(&request.repair) {
                        Ok(service) => service,
                        Err(error) => return CompositionKernelOutcome::InvalidRequest { error },
                    };
                    let model_request = match extract_request(&service) {
                        Ok(model_request) => model_request,
                        Err(error) => return CompositionKernelOutcome::InvalidRequest { error },
                    };
                    let hard_gates = kernel_hard_gates(&service, &model_request, &build);
                    if hard_gates.complete
                        && hard_gates.validator
                        && hard_gates.policy
                        && hard_gates.set_parity
                    {
                        let assignment = match assignment_from_build(&build) {
                            Ok(assignment) => assignment,
                            Err(error) => {
                                return CompositionKernelOutcome::KernelRejection {
                                    error,
                                    gates: hard_gates,
                                    build,
                                    dispositions,
                                    telemetry,
                                };
                            }
                        };
                        let changed_slots = changed_slots(request.repair.baseline, &assignment);
                        if effective_skill_signature(
                            request.repair.evaluator,
                            request.repair.baseline,
                        ) != effective_skill_signature(request.repair.evaluator, &build)
                            && !request.stages.skills
                        {
                            return CompositionKernelOutcome::StageNotPermitted {
                                stage: CompositionStage::Skills,
                                message: "the repair changes effective skill bonuses, but the skill stage is not authorized".into(),
                            };
                        }
                        return CompositionKernelOutcome::Candidate(Box::new(
                            CompositionKernelCandidate {
                                build,
                                assignment,
                                changed_slots,
                                dispositions,
                                gates: hard_gates,
                                attribute_deficits,
                                telemetry,
                            },
                        ));
                    }
                    CompositionKernelOutcome::KernelRejection {
                        error: Layer1Error::AuthoritativeRejection {
                            code: "KERNEL_HARD_GATE_FAILED",
                            message: hard_gates.violations.join("; "),
                        },
                        gates: hard_gates,
                        build,
                        dispositions,
                        telemetry,
                    }
                }
                Ok(_) => CompositionKernelOutcome::KernelRejection {
                    error,
                    gates,
                    build,
                    dispositions,
                    telemetry,
                },
                Err(requirement_error) => CompositionKernelOutcome::KernelRejection {
                    error: requirement_error,
                    gates,
                    build,
                    dispositions,
                    telemetry,
                },
            },
        }
    }
}

fn effective_skill_signature(evaluator: &Evaluator<'_>, build: &Build) -> Vec<(String, u8)> {
    let mut signature = Vec::new();
    for tree in evaluator.trees {
        signature.push((
            tree.mastery.path.clone(),
            evaluator.gear_skill_bonus(build, &tree.mastery.path),
        ));
        signature.extend(tree.skills.iter().map(|skill| {
            (
                skill.path.clone(),
                evaluator.gear_skill_bonus(build, &skill.path),
            )
        }));
    }
    signature.sort();
    signature
}

/// Adapts solver-independent kernel events to the shared evaluator/search
/// work meter. The adapter lives here, at gd-search's ordinary Build
/// boundary; gd-constraints remains independent of evaluator types.
struct WorkMeterEventSink {
    meter: std::sync::Arc<gd_evaluator::cache::WorkMeter>,
}

impl gd_constraints::EventSink for WorkMeterEventSink {
    fn record(&mut self, event: KernelEvent) {
        match event {
            KernelEvent::RequestRejected => {}
            KernelEvent::ModelCompiled(ModelStats { .. }) => {
                self.meter.record_kernel_model_build();
            }
            KernelEvent::SolveRequested { .. } => {
                self.meter.record_kernel_solve_request();
            }
            KernelEvent::SolveFinished { status } => match status {
                SolveStatus::Solved => {}
                SolveStatus::Infeasible => self.meter.record_kernel_infeasible(),
                SolveStatus::Limit => self.meter.record_kernel_limit(),
                SolveStatus::BackendFailure => self.meter.record_kernel_backend_failure(),
            },
        }
    }
}

// Keep the timing observation available to callers without adding timing to
// the stable backend telemetry contract.  The current implementation records
// backend wall time there; this helper intentionally does not change outcomes.
trait OutcomeElapsed {
    fn with_elapsed(self, _elapsed: std::time::Duration) -> Self;
}
impl OutcomeElapsed for Layer1Outcome {
    fn with_elapsed(self, _elapsed: std::time::Duration) -> Self {
        self
    }
}

fn restricted_service_request<'a>(
    request: &'a RestrictedRepairRequest<'a>,
) -> Result<Layer1ServiceRequest<'a>, Layer1Error> {
    for slot in request.candidates.keys() {
        if !request.free_slots.contains(slot) {
            return Err(Layer1Error::InvalidRequest {
                code: "DOMAIN_FOR_NONFREE_SLOT",
                message: format!(
                    "candidate domain supplied for non-free slot {}",
                    slot.name()
                ),
            });
        }
    }
    let mut candidates = BTreeMap::new();
    let mut fixed = BTreeMap::new();
    let mut preserve_all = BTreeSet::new();
    for &slot in CANONICAL_SLOTS {
        if request.free_slots.contains(&slot) {
            let Some(domain) = request.candidates.get(&slot) else {
                return Err(Layer1Error::InvalidRequest {
                    code: "MISSING_FREE_DOMAIN",
                    message: format!("missing candidate domain for free slot {}", slot.name()),
                });
            };
            candidates.insert(slot, domain.clone());
        } else if let Some(path) = request.baseline.gear.items.get(&slot) {
            candidates.insert(slot, Layer1Candidates(vec![path.clone()]));
            fixed.insert(slot, path.clone());
            preserve_all.insert(slot);
        } else if slot == Slot::OffHand {
            candidates.insert(slot, Layer1Candidates(Vec::new()));
            preserve_all.insert(slot);
        } else {
            return Err(Layer1Error::InvalidRequest {
                code: "INCOMPLETE_BASELINE",
                message: format!("baseline lacks required slot {}", slot.name()),
            });
        }
    }
    Ok(Layer1ServiceRequest {
        template: request.baseline.clone(),
        candidates,
        fixed,
        preserve_all,
        policy: request.policy,
        baseline: Some(request.baseline),
        constraints: request.constraints,
        evaluator: request.evaluator,
        character: request.character,
        validator: request.validator,
        limits: request.limits,
    })
}

fn changed_slots(baseline: &Build, assignment: &GearAssignment) -> Vec<RepairChangedSlot> {
    CANONICAL_SLOTS
        .iter()
        .filter_map(|&slot| {
            let baseline_choice = baseline
                .gear
                .items
                .get(&slot)
                .cloned()
                .map(GearChoice::Item)
                .unwrap_or(GearChoice::Empty);
            let repaired = assignment.choices.get(&slot)?.clone();
            (baseline_choice != repaired).then_some(RepairChangedSlot {
                slot,
                baseline: baseline_choice,
                repaired,
            })
        })
        .collect()
}

fn assignment_from_build(build: &Build) -> Result<GearAssignment, Layer1Error> {
    let mut choices = BTreeMap::new();
    for &slot in CANONICAL_SLOTS {
        if let Some(path) = build.gear.items.get(&slot) {
            choices.insert(slot, GearChoice::Item(path.clone()));
        } else if slot == Slot::OffHand {
            choices.insert(slot, GearChoice::Empty);
        } else {
            return Err(Layer1Error::Translation {
                code: "MISSING_SLOT",
                message: format!("build omitted {}", slot.name()),
            });
        }
    }
    Ok(GearAssignment { choices })
}

fn disallowed_requested_stage(request: &CompositionRepairRequest<'_>) -> Option<CompositionStage> {
    let policy = request.repair.policy?;
    if request.stages.addons
        && request.repair.free_slots.iter().all(|slot| {
            policy.components.frozen.contains_key(slot) && policy.augments.frozen.contains_key(slot)
        })
    {
        return Some(CompositionStage::Addons);
    }
    if request.stages.attributes
        && matches!(
            policy.attributes,
            gd_model::build_policy::CompiledAttributePolicy::FrozenToBaseline(_)
        )
    {
        return Some(CompositionStage::Attributes);
    }
    if request.stages.skills && skill_stage_frozen(policy, request.repair.evaluator) {
        return Some(CompositionStage::Skills);
    }
    None
}

fn skill_stage_frozen(policy: &CompiledBuildPolicy, evaluator: &Evaluator<'_>) -> bool {
    let Some(baseline) = policy.baseline.as_ref() else {
        return false;
    };
    evaluator
        .trees
        .iter()
        .enumerate()
        .all(|(tree_index, tree)| {
            let bar_is_exact = policy
                .skills
                .pins
                .get(&tree.mastery.path)
                .is_some_and(|pins| {
                    pins.len() == 1
                        && matches!(pins[0], gd_model::build_policy::SkillPinKind::Exact(value)
                        if u16::from(value)
                            == baseline
                                .mastery
                                .get(tree_index)
                                .copied()
                                .unwrap_or_default())
                });
            let skills_are_exact = tree.skills.iter().all(|skill| {
                policy.skills.pins.get(&skill.path).is_some_and(|pins| {
                    pins.len() == 1
                        && matches!(pins[0], gd_model::build_policy::SkillPinKind::Exact(value)
                        if value == baseline.skills.points.get(&skill.path).copied().unwrap_or(0))
                })
            });
            bar_is_exact && skills_are_exact
        })
}

fn attribute_requirement_deficits(
    request: &RestrictedRepairRequest<'_>,
    build: &Build,
) -> Result<Vec<AttributeRequirementDeficit>, Layer1Error> {
    let mut deficits = Vec::new();
    for (&slot, path) in &build.gear.items {
        let Some(item) = find_item(request.evaluator.items, path) else {
            return Err(Layer1Error::AuthoritativeRejection {
                code: "UNKNOWN_ITEM",
                message: format!("unknown item path {path}"),
            });
        };
        let mut without_item = build.clone();
        without_item.gear.items.remove(&slot);
        let (base, _, _) = fold_build_base(request.evaluator, &without_item, request.character);
        if request.character.level < item.reqs[0] {
            return Err(Layer1Error::AuthoritativeRejection {
                code: "LEVEL_REQUIREMENT",
                message: format!(
                    "{} in {} requires level {}, current level {}",
                    item.path,
                    slot.name(),
                    item.reqs[0],
                    request.character.level
                ),
            });
        }
        let stat = |name: &str| {
            request
                .evaluator
                .vocab
                .get(name)
                .and_then(|index| base.get(index as usize))
                .copied()
                .unwrap_or(0.0)
        };
        let strength = item.reqs[1];
        let dexterity = item.reqs[2];
        let intelligence = item.reqs[3];
        let missing_strength = (strength as f32 - stat("characterStrength")).max(0.0);
        let missing_dexterity = (dexterity as f32 - stat("characterDexterity")).max(0.0);
        let missing_intelligence = (intelligence as f32 - stat("characterIntelligence")).max(0.0);
        if missing_strength > 0.0 || missing_dexterity > 0.0 || missing_intelligence > 0.0 {
            deficits.push(AttributeRequirementDeficit {
                slot,
                item: item.path.clone(),
                strength,
                dexterity,
                intelligence,
            });
        }
    }
    Ok(deficits)
}

fn kernel_hard_gates(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
) -> AuthoritativeGates {
    let meter = request.evaluator.cache.work_meter();
    let mut gates = AuthoritativeGates {
        complete: CANONICAL_SLOTS
            .iter()
            .all(|slot| *slot == Slot::OffHand || build.gear.items.contains_key(slot)),
        ..AuthoritativeGates::default()
    };
    meter.record_kernel_completeness_gate();
    if !gates.complete {
        gates.violations.push("missing required gear slot".into());
        return gates;
    }
    meter.record_kernel_validator_gate();
    let violations = request.validator.validate(build);
    gates.validator = violations
        .iter()
        .all(|violation| violation.severity != gd_model::validation::Severity::Error);
    record_violations(&mut gates, violations);
    gates.policy = request.policy.is_none_or(|policy| {
        policy.is_valid(
            build,
            request.evaluator.items,
            request.evaluator.trees,
            request.evaluator.constellations,
        )
    });
    meter.record_kernel_policy_gate();
    if !gates.policy {
        gates
            .violations
            .push("compiled build policy rejected build".into());
    }
    gates.set_parity = set_parity(request, model_request, build);
    meter.record_kernel_set_parity_check();
    if !gates.set_parity {
        gates
            .violations
            .push("set-tier projection differs from evaluator fold".into());
    }
    gates
}

fn effective_max_base_changes(
    request_limit: Option<u32>,
    policy_limit: Option<u32>,
) -> Option<u32> {
    match (request_limit, policy_limit) {
        (Some(request), Some(policy)) => Some(request.min(policy)),
        (Some(request), None) => Some(request),
        (None, Some(policy)) => Some(policy),
        (None, None) => None,
    }
}

fn extract_request(request: &Layer1ServiceRequest<'_>) -> Result<Layer1Request, Layer1Error> {
    reject_unsupported(request)?;
    let mut domains = BTreeMap::new();
    for &slot in CANONICAL_SLOTS {
        let Some(input) = request.candidates.get(&slot) else {
            return Err(Layer1Error::InvalidRequest {
                code: "MISSING_DOMAIN",
                message: format!("missing candidate domain for {}", slot.name()),
            });
        };
        let mut candidates = input
            .0
            .iter()
            .map(|path| {
                authoritative_candidate(request.evaluator, request.evaluator.vocab, slot, path)
            })
            .collect::<Result<Vec<_>, _>>()?;
        filter_fixed_addons(request, slot, &mut candidates)?;
        if candidates.is_empty() && slot != Slot::OffHand {
            return Err(Layer1Error::InvalidRequest {
                code: "EMPTY_DOMAIN",
                message: format!("empty candidate domain for {}", slot.name()),
            });
        }
        domains.insert(slot, candidates);
    }

    let mut fixed = BTreeMap::new();
    let mut empty_fixed = BTreeSet::new();
    let mut forbidden = BTreeSet::new();
    if let Some(policy) = request.policy {
        for (&slot, state) in &policy.gear.base {
            match state {
                CompiledSlotBase::Free => {}
                CompiledSlotBase::Frozen(path) => {
                    if let Some(path) = path {
                        fixed.insert(slot, path.clone());
                    } else if slot == Slot::OffHand {
                        empty_fixed.insert(slot);
                    } else {
                        return Err(Layer1Error::UnsupportedPolicy {
                            code: "FROZEN_EMPTY_BASE",
                            message: format!("policy requires an item in {}", slot.name()),
                        });
                    }
                }
                CompiledSlotBase::Required(path) => {
                    fixed.insert(slot, path.clone());
                }
            }
        }
    }
    for (slot, path) in &request.fixed {
        if let Some(existing) = fixed.get(slot)
            && existing != path
        {
            return Err(Layer1Error::InvalidRequest {
                code: "CONFLICTING_FIXED_DECISION",
                message: format!(
                    "fixed decision for {} conflicts with compiled policy",
                    slot.name()
                ),
            });
        }
        fixed.insert(*slot, path.clone());
    }
    // A baseline is used only for the neutral change-count tie-break.  The
    // policy itself remains authoritative after translation.
    let baseline = request
        .baseline
        .map(|build| {
            CANONICAL_SLOTS
                .iter()
                .filter_map(|slot| build.gear.items.get(slot).map(|p| (*slot, p.clone())))
                .collect()
        })
        .unwrap_or_default();
    let baseline_empty = request
        .baseline
        .filter(|build| !build.gear.items.contains_key(&Slot::OffHand))
        .map(|_| BTreeSet::from([Slot::OffHand]))
        .unwrap_or_default();
    let (max_change_baseline, max_change_baseline_empty) = request
        .policy
        .and_then(|policy| policy.baseline.as_ref())
        .map(|baseline| {
            let items = CANONICAL_SLOTS
                .iter()
                .filter_map(|slot| baseline.gear.items.get(slot).map(|p| (*slot, p.clone())))
                .collect();
            let empty = if !baseline.gear.items.contains_key(&Slot::OffHand) {
                BTreeSet::from([Slot::OffHand])
            } else {
                BTreeSet::new()
            };
            (Some(items), Some(empty))
        })
        .unwrap_or((None, None));
    let mut base_resistances = [0_i64; 9];
    let mut base = vec![0.0; request.evaluator.vocab.len()];
    charsheet::fold_character(&mut base, request.evaluator.vocab, request.character);
    request
        .evaluator
        .fold_skills(&mut base, &mut [], &request.template);
    request
        .evaluator
        .fold_devotions(&mut base, &mut [], &request.template);
    add_resistance_vector(&mut base_resistances, &base, request.evaluator);
    add_fixed_state_resistances(&mut base_resistances, request)?;
    let mut resistance_floors = [0_i64; 9];
    let adjustment = request.constraints.difficulty.resistance_adjustment();
    for (index, &resistance) in RESISTANCES.iter().enumerate() {
        let damage_type = resistance_damage_type(resistance);
        let floor = request.constraints.min_resists[damage_type as usize];
        resistance_floors[index] = if floor <= 0.0 {
            0
        } else {
            ((floor - adjustment[damage_type as usize]) * 1000.0).round() as i64
        };
    }
    let set_tiers = extract_set_tiers(
        request.evaluator.sets,
        request.evaluator.items,
        request.evaluator.vocab,
        &domains,
    )?;
    // The explicit model has no representation for legacy fragment locks.
    // Keep all candidate identities available and let the authoritative policy
    // gate reject a violating complete build.
    let _ = &mut forbidden;
    let max_base_changes = request
        .policy
        .and_then(|p| p.change_budgets.max_gear_base_changes);
    model_request_for(
        domains,
        fixed,
        empty_fixed,
        forbidden,
        baseline,
        baseline_empty,
        max_change_baseline,
        max_change_baseline_empty,
        None,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    )
}

fn model_request_for(
    domains: BTreeMap<Slot, Vec<GearCandidate>>,
    fixed: BTreeMap<Slot, String>,
    empty_fixed: BTreeSet<Slot>,
    forbidden: BTreeSet<String>,
    baseline: BTreeMap<Slot, String>,
    baseline_empty: BTreeSet<Slot>,
    max_change_baseline: Option<BTreeMap<Slot, String>>,
    max_change_baseline_empty: Option<BTreeSet<Slot>>,
    min_base_changes: Option<u32>,
    max_base_changes: Option<u32>,
    base_resistances: ResourceVector,
    resistance_floors: ResourceVector,
    set_tiers: BTreeMap<String, Vec<SetTier>>,
) -> Result<Layer1Request, Layer1Error> {
    Ok(Layer1Request {
        domains,
        fixed,
        empty_fixed,
        forbidden,
        baseline,
        baseline_empty,
        max_change_baseline,
        max_change_baseline_empty,
        min_base_changes,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    })
}

fn reject_unsupported(request: &Layer1ServiceRequest<'_>) -> Result<(), Layer1Error> {
    let c = request.constraints;
    if c.min_resists[damage::PHYS as usize] > 0.0 {
        return Err(Layer1Error::UnsupportedConstraint {
            code: "PHYSICAL_RESISTANCE_FLOOR",
            message: "Layer 1 does not model a positive physical-resistance floor".into(),
        });
    }
    let mut fixed_base = vec![0.0; request.evaluator.vocab.len()];
    charsheet::fold_character(&mut fixed_base, request.evaluator.vocab, request.character);
    request
        .evaluator
        .fold_skills(&mut fixed_base, &mut [], &request.template);
    request
        .evaluator
        .fold_devotions(&mut fixed_base, &mut [], &request.template);
    for (index, value) in fixed_base.iter().enumerate() {
        let name = request.evaluator.vocab.name(index as u16);
        if *value != 0.0 && is_layer1_resistance_modifier(name) {
            return Err(Layer1Error::UnsupportedField {
                code: "FIXED_DEFENSIVE_MODIFIER",
                message: format!("{name} is not exact in the additive Layer-1 model"),
            });
        }
    }
    let unsupported_constraint = c.min_overcap.iter().any(|v| *v != 0.0)
        || c.max_overcap.iter().any(|v| *v != 0.0)
        || c.min_life != 0.0
        || c.min_da != 0.0
        || c.min_armor != 0.0
        || c.min_absorption != 0.0
        || c.max_energy_deficit_per_second.is_some()
        || c.max_burst_deficit_seconds.is_some()
        || c.max_recovery_seconds.is_some()
        || c.actives_range.is_some()
        || c.max_rotation_buttons.is_some()
        || c.max_ground_targeted.is_some()
        || c.require_movement_skill
        || c.max_apm.is_some();
    if unsupported_constraint {
        return Err(Layer1Error::UnsupportedConstraint {
            code: "NON_LAYER1_FLOOR",
            message: "Layer 1 supports only the nine additive resistance floors".into(),
        });
    }
    if let Some(policy) = request.policy {
        if policy.change_budgets.max_component_changes.is_some()
            || policy.change_budgets.max_augment_changes.is_some()
        {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "NON_BASE_CHANGE_BUDGET",
                message: "Layer 1 models only the base-gear change budget".into(),
            });
        }
        if !policy.gear.legacy_locks.is_empty() {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "LEGACY_LOCK",
                message: "legacy item-name locks are not represented by Layer 1".into(),
            });
        }
        if let Some(expected) = policy.gear.relic_bonus.as_ref() {
            if !is_base_fixed(request, Slot::Relic) {
                return Err(Layer1Error::UnsupportedPolicy {
                    code: "FREE_RELIC_BONUS",
                    message: "a frozen relic bonus with a free relic base is unsupported".into(),
                });
            }
            let actual = request.template.gear.relic_bonus.as_ref();
            let expected = expected.as_ref();
            if actual != expected {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_RELIC_BONUS_MISMATCH",
                    message: format!(
                        "template relic bonus {:?} does not match frozen policy {:?}",
                        actual, expected
                    ),
                });
            }
            if let Some(bonus) = expected {
                let base_path = request.fixed.get(&Slot::Relic).or_else(|| {
                    match policy.gear.base.get(&Slot::Relic) {
                        Some(
                            CompiledSlotBase::Frozen(Some(path)) | CompiledSlotBase::Required(path),
                        ) => Some(path),
                        _ => None,
                    }
                });
                let base = base_path.and_then(|path| find_item(request.evaluator.items, path));
                let Some(base) = base else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "RELIC_BONUS_INAPPLICABLE",
                        message: "frozen relic bonus has no resolved relic base".into(),
                    });
                };
                if !items::relic_bonus_matches_item(request.evaluator.items, bonus, base) {
                    return Err(Layer1Error::InvalidRequest {
                        code: "RELIC_BONUS_INAPPLICABLE",
                        message: format!("relic bonus {bonus} is not legal for {}", base.path),
                    });
                }
                let Some(record) = request
                    .evaluator
                    .items
                    .relic_bonuses
                    .iter()
                    .find(|item| item.path == *bonus)
                else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "UNKNOWN_RELIC_BONUS",
                        message: format!("relic bonus {bonus} is not in ItemDb"),
                    });
                };
                if record.reqs[0] > request.character.level {
                    return Err(Layer1Error::InvalidRequest {
                        code: "RELIC_BONUS_LEVEL",
                        message: format!("relic bonus {bonus} requires level {}", record.reqs[0]),
                    });
                }
            }
        }
        for (&slot, expected) in &policy.gear.prefix {
            if request.template.gear.prefix.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_PREFIX_MISMATCH",
                    message: format!("template prefix in {} does not match policy", slot.name()),
                });
            }
        }
        for (&slot, expected) in &policy.gear.suffix {
            if request.template.gear.suffix.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_SUFFIX_MISMATCH",
                    message: format!("template suffix in {} does not match policy", slot.name()),
                });
            }
        }
        for (&slot, expected) in &policy.gear.ascended {
            if request.template.gear.ascended.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "POLICY_TEMPLATE_MISMATCH",
                    message: format!(
                        "frozen Ascended bonus in {} differs from template",
                        slot.name()
                    ),
                });
            }
        }
        for (&slot, expected) in &policy.components.frozen {
            if request.template.gear.component.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_COMPONENT_MISMATCH",
                    message: format!(
                        "template component in {} does not match policy",
                        slot.name()
                    ),
                });
            }
        }
        for (&slot, expected) in &policy.augments.frozen {
            if request.template.gear.augment.get(&slot) != expected.as_ref() {
                return Err(Layer1Error::InvalidRequest {
                    code: "FROZEN_AUGMENT_MISMATCH",
                    message: format!("template augment in {} does not match policy", slot.name()),
                });
            }
        }
    }
    for &slot in CANONICAL_SLOTS {
        let has_roll_identity = request
            .template
            .rolls
            .keys()
            .any(|name| slot.name().eq_ignore_ascii_case(name));
        let preserve_roll_identity = is_full_frozen(request, slot)
            || (request
                .policy
                .is_some_and(|policy| policy.gear.prefix.contains_key(&slot))
                && request
                    .policy
                    .is_some_and(|policy| policy.gear.suffix.contains_key(&slot)));
        if has_roll_identity && preserve_roll_identity && !request.preserve_all.contains(&slot) {
            return Err(Layer1Error::UnsupportedField {
                code: "IMPORTED_ROLL_IDENTITY",
                message: format!(
                    "imported roll identity must be preserved in {}",
                    slot.name()
                ),
            });
        }
    }
    Ok(())
}

fn is_base_fixed(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    request.fixed.contains_key(&slot)
        || request
            .policy
            .and_then(|policy| policy.gear.base.get(&slot))
            .is_some_and(|state| !matches!(state, CompiledSlotBase::Free))
}

fn is_full_frozen(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    request.preserve_all.contains(&slot)
        || request
            .policy
            .and_then(|policy| policy.gear.base.get(&slot))
            .is_some_and(|state| matches!(state, CompiledSlotBase::Frozen(_)))
            && request
                .policy
                .is_some_and(|policy| policy.components.frozen.contains_key(&slot))
            && request
                .policy
                .is_some_and(|policy| policy.augments.frozen.contains_key(&slot))
}

fn preserve_affixes(request: &Layer1ServiceRequest<'_>, slot: Slot) -> bool {
    request.preserve_all.contains(&slot)
        || is_full_frozen(request, slot)
        || request
            .policy
            .is_some_and(|policy| policy.gear.prefix.contains_key(&slot))
        || request
            .policy
            .is_some_and(|policy| policy.gear.suffix.contains_key(&slot))
}

fn filter_fixed_addons(
    request: &Layer1ServiceRequest<'_>,
    slot: Slot,
    candidates: &mut Vec<GearCandidate>,
) -> Result<(), Layer1Error> {
    let Some(policy) = request.policy else {
        return Ok(());
    };
    let prefix = policy.gear.prefix.get(&slot);
    let suffix = policy.gear.suffix.get(&slot);
    let ascended = policy.gear.ascended.get(&slot);
    let component = policy.components.frozen.get(&slot);
    let augment = policy.augments.frozen.get(&slot);
    if slot == Slot::OffHand && candidates.is_empty() {
        if prefix.is_some()
            || suffix.is_some()
            || ascended.is_some()
            || component.is_some()
            || augment.is_some()
        {
            return Err(Layer1Error::UnsupportedPolicy {
                code: "EMPTY_OFFHAND_ADDON_PIN",
                message: "an absent offhand cannot preserve an affix, component, or augment".into(),
            });
        }
        return Ok(());
    }
    let fixed_base = is_base_fixed(request, slot);
    let old = std::mem::take(candidates);
    let mut filtered = Vec::with_capacity(old.len());
    for candidate in old {
        let Some(item) = find_item(request.evaluator.items, &candidate.id) else {
            continue;
        };
        let affix_ok =
            |value: Option<&Option<String>>, is_prefix: bool| -> Result<bool, Layer1Error> {
                let Some(value) = value else { return Ok(true) };
                let Some(path) = value else { return Ok(true) };
                let Some(affix) = request.evaluator.find_affix(path) else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "UNKNOWN_AFFIX",
                        message: format!("frozen affix {path} is not in ItemDb"),
                    });
                };
                Ok(affix.reqs[0] <= request.character.level
                    && items::affix_reachable(request.evaluator.items, path, is_prefix, item)
                    && items::ascended_affix_allowed_on(request.evaluator.items, path, item)
                    && matches!(
                        item.classification,
                        items::Classification::Common
                            | items::Classification::Magical
                            | items::Classification::Rare
                    )
                    && affix.jitter >= 0.0)
            };
        let addon_ok = |value: Option<&Option<String>>, pool: &str| -> Result<bool, Layer1Error> {
            let Some(value) = value else { return Ok(true) };
            let Some(path) = value else { return Ok(true) };
            let addon = if pool == "component" {
                request.evaluator.find_component(path)
            } else {
                request.evaluator.find_augment(path)
            }
            .ok_or_else(|| Layer1Error::InvalidRequest {
                code: "UNKNOWN_ADDON",
                message: format!("frozen {pool} {path} is not in ItemDb"),
            })?;
            Ok(addon.reqs[0] <= request.character.level && items::addon_matches_item(addon, item))
        };
        let ascended_ok = match ascended {
            None | Some(None) => true,
            Some(Some(path)) => request.evaluator.find_affix(path).is_some_and(|affix| {
                affix.reqs[0] <= request.character.level
                    && items::affix_ascended_tier(request.evaluator.items, path).is_some()
                    && items::ascended_affix_allowed_on(request.evaluator.items, path, item)
            }),
        };
        if !affix_ok(prefix, true)?
            || !affix_ok(suffix, false)?
            || !ascended_ok
            || !addon_ok(component, "component")?
            || !addon_ok(augment, "augment")?
        {
            continue;
        }
        // A caller-fixed base is a base-only decision.  Independent policy
        // addon pins still apply, but stale template addons are not retained.
        let _ = fixed_base;
        filtered.push(candidate);
    }
    if filtered.is_empty() {
        return Err(Layer1Error::InvalidRequest {
            code: "ADDON_FILTER_EMPTY",
            message: format!(
                "fixed addon policy leaves no candidates for {}",
                slot.name()
            ),
        });
    }
    *candidates = filtered;
    Ok(())
}

fn add_fixed_state_resistances(
    output: &mut ResourceVector,
    request: &Layer1ServiceRequest<'_>,
) -> Result<(), Layer1Error> {
    for &slot in CANONICAL_SLOTS {
        let base_fixed = is_base_fixed(request, slot);
        let policy = request.policy;
        // Frozen slots preserve all state. BaseFrozen preserves only
        // independently frozen layers. A required/request-fixed base clears
        // non-modeled state unless a layer is independently frozen by policy.
        let fully_frozen = request.preserve_all.contains(&slot)
            || policy
                .and_then(|p| p.gear.base.get(&slot))
                .is_some_and(|state| matches!(state, CompiledSlotBase::Frozen(_)))
                && policy.is_some_and(|p| {
                    p.components.frozen.contains_key(&slot) && p.augments.frozen.contains_key(&slot)
                });
        let keep_prefix = fully_frozen || policy.is_some_and(|p| p.gear.prefix.contains_key(&slot));
        let keep_suffix = fully_frozen || policy.is_some_and(|p| p.gear.suffix.contains_key(&slot));
        let keep_ascended =
            fully_frozen || policy.is_some_and(|p| p.gear.ascended.contains_key(&slot));
        let keep_component =
            fully_frozen || policy.is_some_and(|p| p.components.frozen.contains_key(&slot));
        let keep_augment =
            fully_frozen || policy.is_some_and(|p| p.augments.frozen.contains_key(&slot));
        if !base_fixed
            && !(keep_prefix || keep_suffix || keep_ascended || keep_component || keep_augment)
        {
            continue;
        }
        if keep_prefix {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.prefix.get(&slot),
                "prefix",
            )?;
        }
        if keep_suffix {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.suffix.get(&slot),
                "suffix",
            )?;
        }
        if keep_ascended {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.ascended.get(&slot),
                "ascended",
            )?;
        }
        if keep_component {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.component.get(&slot),
                "component",
            )?;
        }
        if keep_augment {
            add_optional_addon(
                output,
                request,
                slot,
                request.template.gear.augment.get(&slot),
                "augment",
            )?;
        }
        if slot == Slot::Relic
            && (fully_frozen || policy.is_some_and(|p| p.gear.relic_bonus.is_some()))
        {
            if let Some(path) = request.template.gear.relic_bonus.as_deref() {
                let Some(item) = request
                    .evaluator
                    .items
                    .relic_bonuses
                    .iter()
                    .find(|i| i.path == path)
                else {
                    return Err(Layer1Error::InvalidRequest {
                        code: "UNKNOWN_RELIC_BONUS",
                        message: format!("frozen relic bonus {path} is not in ItemDb"),
                    });
                };
                add_raw_resistances(output, &item.stats, request.evaluator.vocab)?;
            }
        }
    }
    Ok(())
}

fn add_optional_addon(
    output: &mut ResourceVector,
    request: &Layer1ServiceRequest<'_>,
    slot: Slot,
    path: Option<&String>,
    kind: &str,
) -> Result<(), Layer1Error> {
    let Some(path) = path else { return Ok(()) };
    let item = match kind {
        "prefix" | "suffix" | "ascended" => request.evaluator.find_affix(path),
        "component" => request.evaluator.find_component(path),
        "augment" => request.evaluator.find_augment(path),
        _ => None,
    }
    .ok_or_else(|| Layer1Error::InvalidRequest {
        code: "UNKNOWN_ADDON",
        message: format!("{kind} {path} in {} is not in ItemDb", slot.name()),
    })?;
    add_raw_resistances(output, &item.stats, request.evaluator.vocab)
}

fn authoritative_candidate(
    evaluator: &Evaluator<'_>,
    vocab: &gd_model::vocab::StatVocab,
    slot: Slot,
    path: &str,
) -> Result<GearCandidate, Layer1Error> {
    let items = evaluator.items;
    let item = find_item(items, path).ok_or_else(|| Layer1Error::InvalidRequest {
        code: "UNKNOWN_ITEM",
        message: format!("unknown item path {path}"),
    })?;
    if !items::item_fills_slot(item, slot) {
        return Err(Layer1Error::InvalidRequest {
            code: "SLOT_MISMATCH",
            message: format!("item {path} cannot fill {}", slot.name()),
        });
    }
    if !items.is_player_usable(&item.path) {
        return Err(Layer1Error::InvalidRequest {
            code: "NON_PLAYER_ITEM",
            message: format!("item {path} is not player-usable"),
        });
    }
    let mut resistances = [0_i64; 9];
    add_item_resistances(&mut resistances, &item.stats, vocab)?;
    let weapon_kind = items::one_hand_weapon_kind(item).map(|kind| match kind {
        items::OneHandWeaponKind::Melee => WeaponKind::Melee,
        items::OneHandWeaponKind::Ranged => WeaponKind::Ranged,
    });
    Ok(GearCandidate {
        id: item.path.clone(),
        slot,
        resistances,
        // Item::set is a denormalized convenience field. The evaluator's
        // precomputed SetRecord.members index is authoritative for all
        // memberships, including items in more than one set.
        set_memberships: evaluator
            .item_sets
            .get(&item.path)
            .cloned()
            .unwrap_or_default(),
        set: None,
        weapon_kind,
        two_handed: item.two_hand,
        dual_wield_melee: item.dual_wield_melee,
        dual_wield_ranged: item.dual_wield_ranged,
    })
}

fn extract_set_tiers(
    sets: &std::collections::HashMap<String, SetRecord>,
    items: &ItemDb,
    vocab: &gd_model::vocab::StatVocab,
    domains: &BTreeMap<Slot, Vec<GearCandidate>>,
) -> Result<BTreeMap<String, Vec<SetTier>>, Layer1Error> {
    let used: BTreeSet<String> = domains
        .values()
        .flat_map(|domain| {
            domain
                .iter()
                .flat_map(|candidate| candidate.set_memberships.iter().cloned())
        })
        .collect();
    used.into_iter()
        .map(|path| {
            let record = sets.get(&path).ok_or_else(|| Layer1Error::InvalidRequest {
                code: "UNKNOWN_SET",
                message: format!("candidate set {path} has no SetRecord"),
            })?;
            // Set-granted dual-wield is only projected when the evaluator's
            // membership index and the validator's legacy Item::set mapping
            // describe the same pieces. Resistance tiers remain exact from
            // SetRecord.members regardless of this grant check.
            let grant_safe = domains
                .values()
                .flatten()
                .filter(|candidate| candidate.set_memberships.iter().any(|set| set == &path))
                .all(|candidate| {
                    find_item(items, &candidate.id).and_then(|item| item.set.as_deref())
                        == Some(path.as_str())
                });
            let mut tiers = record
                .stats
                .iter()
                .enumerate()
                .map(|(index, stats)| -> Result<SetTier, Layer1Error> {
                    let mut resistances = [0_i64; 9];
                    // Set tiers are part of the same exact Layer-1 projection.
                    add_raw_resistances(&mut resistances, stats, vocab)?;
                    Ok(SetTier {
                        pieces: (index + 1) as u16,
                        resistances,
                        dual_wield_melee: grant_safe
                            && record.dual_wield_melee.get(index).copied().unwrap_or(false),
                        dual_wield_ranged: grant_safe
                            && record
                                .dual_wield_ranged
                                .get(index)
                                .copied()
                                .unwrap_or(false),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            // Some authoritative set records omit trailing thresholds with
            // no granted stats. The validator treats those thresholds as a
            // zero-stat tier, while the solver requires an explicit exact
            // tier for every attainable piece count. Pad only to the number
            // of candidate members; this preserves set semantics and avoids
            // inventing grants.
            let max_pieces = domains
                .values()
                .flatten()
                .filter(|candidate| candidate.set_memberships.iter().any(|set| set == &path))
                .count() as u16;
            for pieces in (tiers.len() as u16 + 1)..=max_pieces {
                tiers.push(SetTier {
                    pieces,
                    resistances: [0; 9],
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                });
            }
            Ok((path, tiers))
        })
        .collect()
}

fn add_item_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) -> Result<(), Layer1Error> {
    add_raw_resistances(output, stats, vocab)
}

fn add_raw_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) -> Result<(), Layer1Error> {
    for &(index, value) in stats {
        let name = vocab.name(index);
        if is_layer1_resistance_modifier(name) {
            return Err(Layer1Error::UnsupportedField {
                code: "DEFENSIVE_MODIFIER",
                message: format!("{name} is not additive in Layer 1"),
            });
        }
        add_resistance_stat(output, name, value);
    }
    Ok(())
}

/// Layer 1 rejects only modifiers that can change its nine additive
/// resistance floors. Other defensive modifiers (armor, absorption, block,
/// and similar evaluator-owned fields) are intentionally outside this model
/// and are harmless while those hard floors remain disabled.
fn is_layer1_resistance_modifier(name: &str) -> bool {
    matches!(
        name,
        "defensiveFireModifier"
            | "defensiveColdModifier"
            | "defensiveLightningModifier"
            | "defensivePoisonModifier"
            | "defensivePierceModifier"
            | "defensiveAetherModifier"
            | "defensiveChaosModifier"
            | "defensiveLifeModifier"
            | "defensiveBleedingModifier"
            | "defensiveElementalResistanceModifier"
            | "defensiveAllResistanceModifier"
    )
}

fn add_resistance_stat(output: &mut ResourceVector, name: &str, value: f32) {
    let factor = (value * 1000.0).round() as i64;
    let all = |out: &mut ResourceVector, v: i64| out.iter_mut().for_each(|x| *x += v);
    if name == "defensiveAllResistance" {
        all(output, factor);
    } else if name == "defensiveElementalResistance" {
        for index in [0, 1, 2] {
            output[index] += factor;
        }
    } else {
        let index = match name {
            "defensiveFire" => Some(0),
            "defensiveCold" => Some(1),
            "defensiveLightning" => Some(2),
            "defensivePoison" => Some(3),
            "defensivePierce" => Some(4),
            "defensiveAether" => Some(5),
            "defensiveChaos" => Some(6),
            "defensiveLife" => Some(7),
            "defensiveBleeding" => Some(8),
            _ => None,
        };
        if let Some(index) = index {
            output[index] += factor;
        }
    }
}

fn add_resistance_vector(output: &mut ResourceVector, base: &[f32], evaluator: &Evaluator<'_>) {
    for (index, resistance) in RESISTANCES.iter().enumerate() {
        let name = match resistance {
            Resistance::Fire => "defensiveFire",
            Resistance::Cold => "defensiveCold",
            Resistance::Lightning => "defensiveLightning",
            Resistance::Poison => "defensivePoison",
            Resistance::Pierce => "defensivePierce",
            Resistance::Aether => "defensiveAether",
            Resistance::Chaos => "defensiveChaos",
            Resistance::Vitality => "defensiveLife",
            Resistance::Bleeding => "defensiveBleeding",
        };
        let direct = evaluator
            .vocab
            .get(name)
            .map(|i| base[i as usize])
            .unwrap_or(0.0);
        let elemental = (index < 3)
            .then(|| {
                evaluator
                    .vocab
                    .get("defensiveElementalResistance")
                    .map(|i| base[i as usize])
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let all = evaluator
            .vocab
            .get("defensiveAllResistance")
            .map(|i| base[i as usize])
            .unwrap_or(0.0);
        output[index] = ((direct + elemental + all) * 1000.0).round() as i64;
    }
}

fn resistance_damage_type(resistance: Resistance) -> u8 {
    match resistance {
        Resistance::Fire => damage::FIRE,
        Resistance::Cold => damage::COLD,
        Resistance::Lightning => damage::LIGHTNING,
        Resistance::Poison => damage::POISON,
        Resistance::Pierce => damage::PIERCE,
        Resistance::Aether => damage::AETHER,
        Resistance::Chaos => damage::CHAOS,
        Resistance::Vitality => damage::VITALITY,
        Resistance::Bleeding => damage::BLEEDING,
    }
}

fn translate_build(
    request: &Layer1ServiceRequest<'_>,
    assignment: &GearAssignment,
) -> Result<(Build, TranslationDisposition), Layer1Error> {
    let mut build = request.template.clone();
    let mut disposition = TranslationDisposition::default();
    for &slot in CANONICAL_SLOTS {
        let Some(choice) = assignment.choices.get(&slot) else {
            return Err(Layer1Error::Translation {
                code: "MISSING_SLOT",
                message: format!("assignment omitted {}", slot.name()),
            });
        };
        if matches!(choice, GearChoice::Empty) {
            if slot != Slot::OffHand {
                return Err(Layer1Error::Translation {
                    code: "EMPTY_NON_OFFHAND",
                    message: format!("empty assignment is not valid for {}", slot.name()),
                });
            }
            build.gear.items.remove(&slot);
            build.gear.prefix.remove(&slot);
            build.gear.suffix.remove(&slot);
            build.gear.ascended.remove(&slot);
            build.gear.component.remove(&slot);
            build.gear.augment.remove(&slot);
            build
                .rolls
                .retain(|name, _| !slot.name().eq_ignore_ascii_case(name));
            disposition.slots.insert(
                slot,
                SlotDisposition {
                    prefix: StateDisposition::ClearedFree,
                    suffix: StateDisposition::ClearedFree,
                    ascended: StateDisposition::ClearedFree,
                    component: StateDisposition::ClearedFree,
                    augment: StateDisposition::ClearedFree,
                    rolls: StateDisposition::ClearedFree,
                    relic_bonus: StateDisposition::ClearedFree,
                },
            );
            continue;
        }
        let GearChoice::Item(path) = choice else {
            unreachable!()
        };
        let full_frozen = is_full_frozen(request, slot);
        let preserve_prefix = preserve_affixes(request, slot)
            && request
                .policy
                .is_some_and(|p| p.gear.prefix.contains_key(&slot) || full_frozen);
        let preserve_suffix = preserve_affixes(request, slot)
            && request
                .policy
                .is_some_and(|p| p.gear.suffix.contains_key(&slot) || full_frozen);
        let preserve_ascended = request.preserve_all.contains(&slot)
            || request
                .policy
                .is_some_and(|p| p.gear.ascended.contains_key(&slot) || full_frozen);
        let preserve_component = full_frozen
            || request
                .policy
                .is_some_and(|p| p.components.frozen.contains_key(&slot));
        let preserve_augment = full_frozen
            || request
                .policy
                .is_some_and(|p| p.augments.frozen.contains_key(&slot));
        build.gear.items.insert(slot, path.clone());
        if full_frozen {
            disposition.slots.insert(
                slot,
                SlotDisposition {
                    prefix: StateDisposition::PreservedFrozen,
                    suffix: StateDisposition::PreservedFrozen,
                    ascended: StateDisposition::PreservedFrozen,
                    component: StateDisposition::PreservedFrozen,
                    augment: StateDisposition::PreservedFrozen,
                    rolls: StateDisposition::PreservedFrozen,
                    relic_bonus: StateDisposition::PreservedFrozen,
                },
            );
        } else {
            if !preserve_prefix {
                build.gear.prefix.remove(&slot);
            }
            if !preserve_suffix {
                build.gear.suffix.remove(&slot);
            }
            if !preserve_ascended {
                build.gear.ascended.remove(&slot);
            }
            if !preserve_augment {
                build.gear.augment.remove(&slot);
            }
            if !preserve_component {
                build.gear.component.remove(&slot);
            }
            let rolls = if !(preserve_prefix && preserve_suffix) {
                build
                    .rolls
                    .retain(|name, _| !slot.name().eq_ignore_ascii_case(name));
                StateDisposition::ClearedFree
            } else {
                StateDisposition::PreservedIndependentlyFrozen
            };
            let relic_bonus = if slot == Slot::Relic
                && request.policy.is_none_or(|p| p.gear.relic_bonus.is_none())
            {
                build.gear.relic_bonus = None;
                StateDisposition::ClearedFree
            } else {
                StateDisposition::PreservedIndependentlyFrozen
            };
            disposition.slots.insert(
                slot,
                SlotDisposition {
                    prefix: if preserve_prefix {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    suffix: if preserve_suffix {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    ascended: if preserve_ascended {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    component: if preserve_component {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    augment: if preserve_augment {
                        StateDisposition::PreservedIndependentlyFrozen
                    } else {
                        StateDisposition::ClearedFree
                    },
                    rolls,
                    relic_bonus,
                },
            );
        }
    }
    Ok((build, disposition))
}

fn authoritative_gates(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
    check_set_parity: bool,
) -> (AuthoritativeGates, Option<ConstraintReport>) {
    let meter = request.evaluator.cache.work_meter();
    let mut gates = AuthoritativeGates {
        complete: CANONICAL_SLOTS
            .iter()
            .all(|slot| *slot == Slot::OffHand || build.gear.items.contains_key(slot)),
        ..AuthoritativeGates::default()
    };
    meter.record_kernel_completeness_gate();
    if !gates.complete {
        gates.violations.push("missing required gear slot".into());
        return (gates, None);
    }
    meter.record_kernel_validator_gate();
    let violations = request.validator.validate(build);
    gates.validator = violations
        .iter()
        .all(|v| v.severity != gd_model::validation::Severity::Error);
    record_violations(&mut gates, violations);
    gates.policy = request.policy.is_none_or(|policy| {
        policy.is_valid(
            build,
            request.evaluator.items,
            request.evaluator.trees,
            request.evaluator.constellations,
        )
    });
    meter.record_kernel_policy_gate();
    if !gates.policy {
        gates
            .violations
            .push("compiled build policy rejected build".into());
    }

    gates.requirements = build.gear.items.iter().all(|(slot, path)| {
        let Some(item) = find_item(request.evaluator.items, path) else {
            return false;
        };
        let mut without_item = build.clone();
        // Requirements are evaluated against the complete candidate with the
        // item under test removed. This preserves the existing search rule:
        // an item cannot satisfy its own requirement, but other equipped
        // gear, sets, skills, and devotions may do so.
        without_item.gear.items.remove(slot);
        let (base, _, _) = fold_build_base(request.evaluator, &without_item, request.character);
        crate::search::item_requirements_met(
            item,
            &base,
            request.evaluator.vocab,
            request.character.level,
        )
    });
    meter.record_kernel_requirement_gate();
    if !gates.requirements {
        gates
            .violations
            .push("authoritative item requirements rejected build".into());
    }

    if gates.validator && gates.policy && gates.requirements {
        // Quality is evaluator-owned and is reached only after every cheap
        // structural/policy/requirements gate passes.
        let result = request.evaluator.evaluate_target(
            build,
            build.main_skill.as_deref(),
            &gd_model::damage::TargetProfile::default(),
            request.character,
        );
        let report = request.constraints.evaluate(&result);
        meter.record_kernel_constraint_report_gate();
        gates.constraint_report = report.feasible;
        if !gates.constraint_report {
            gates
                .violations
                .push("authoritative constraint report rejected build".into());
        }
        if check_set_parity {
            meter.record_kernel_set_parity_check();
            gates.set_parity = set_parity(request, model_request, build);
        } else {
            gates.set_parity = true;
        }
        if !gates.set_parity {
            gates
                .violations
                .push("set-tier projection differs from evaluator fold".into());
        }
        (gates, Some(report))
    } else {
        (gates, None)
    }
}

fn set_parity(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
) -> bool {
    let (base, _, _) = fold_build_base(request.evaluator, build, request.character);
    let mut expected = model_request.base_resistances;
    for path in build.gear.items.values() {
        if let Some(candidate) = model_request
            .domains
            .values()
            .flat_map(|domain| domain.iter())
            .find(|candidate| &candidate.id == path)
        {
            for (idx, value) in candidate.resistances.iter().enumerate() {
                expected[idx] += value;
            }
        }
    }
    let mut counts = BTreeMap::<String, usize>::new();
    for path in build.gear.items.values() {
        if let Some(sets) = request.evaluator.item_sets.get(path) {
            for set in sets {
                *counts.entry(set.clone()).or_default() += 1;
            }
        }
    }
    for (set, count) in counts {
        if let Some(tier) = model_request
            .set_tiers
            .get(&set)
            .and_then(|tiers| tiers.get(count.saturating_sub(1)))
        {
            for (idx, value) in tier.resistances.iter().enumerate() {
                expected[idx] += value;
            }
        }
    }
    let sheet =
        charsheet::compute_sheet_refs(&base, &charsheet::sheet_refs(request.evaluator.vocab));
    RESISTANCES.iter().enumerate().all(|(idx, resistance)| {
        let type_index = resistance_damage_type(*resistance) as usize;
        (sheet.resists[type_index] * 1000.0 - expected[idx] as f32).abs() <= 1.0
    })
}

fn record_violations(gates: &mut AuthoritativeGates, violations: Vec<BuildViolation>) {
    gates
        .violations
        .extend(violations.into_iter().map(|v| v.to_string()));
}

fn find_item<'a>(items: &'a ItemDb, path: &str) -> Option<&'a Item> {
    items.items.iter().find(|item| {
        item.path == path
            || item.path.strip_suffix(".dbr").is_some_and(|head| {
                head.len() > path.len()
                    && head.ends_with(path)
                    && head.as_bytes()[head.len() - path.len() - 1] == b'/'
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::build_spec::SlotRollSeeds;
    use gd_model::clear::ClearMeta;
    use gd_model::devotions::DevotionRules;
    use gd_model::items::Classification;
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::rc::Rc;

    fn test_item(path: &str, slot: Slot) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Magical,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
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
        }
    }

    fn test_skill() -> Skill {
        Skill {
            path: String::new(),
            type_name: String::new(),
            name: String::new(),
            tier: 0,
            mastery_req: 0,
            max_level: 0,
            ultimate: 0,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![Vec::new()],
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
            clear_meta: ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            is_charge_skill: false,
        }
    }

    struct TestFixture {
        evaluator: &'static Evaluator<'static>,
        validator: &'static BuildValidator<'static>,
        character: &'static CharConfig,
        constraints: &'static BuildConstraints,
        template: Build,
        candidates: BTreeMap<Slot, Layer1Candidates>,
    }

    fn test_fixture() -> &'static TestFixture {
        test_fixture_with_two_hand(false)
    }

    fn test_fixture_with_two_hand(two_handed: bool) -> &'static TestFixture {
        let mut items = Vec::new();
        let mut template = Build {
            level: 100,
            classes: [1, 2],
            ..Build::default()
        };
        let mut candidates = BTreeMap::new();
        for &slot in CANONICAL_SLOTS {
            let path = format!("test/{}", slot.name());
            let mut item = test_item(&path, slot);
            item.two_hand = two_handed && slot == Slot::MainHand;
            items.push(item);
            template.gear.items.insert(slot, path.clone());
            candidates.insert(slot, Layer1Candidates(vec![path]));
        }
        let alt_head = test_item("test/Head-alt", Slot::Head);
        items.push(alt_head);
        let mut attr_head = test_item("test/Head-attr", Slot::Head);
        attr_head.reqs[1] = 100;
        items.push(attr_head);
        let mut skill_head = test_item("test/Head-skill", Slot::Head);
        // The fixture mastery has an empty path. This gives the direct
        // composition API a small effective-skill transition without adding
        // a second evaluator fixture.
        skill_head.skill_bonuses = vec![(String::new(), 1)];
        items.push(skill_head);
        let alt_chest = test_item("test/Chest-alt", Slot::Chest);
        items.push(alt_chest);
        let chest_path = template.gear.items[&Slot::Chest].clone();
        items
            .iter_mut()
            .find(|item| item.path == chest_path)
            .unwrap()
            .set = Some("stale/item-field".into());
        let mut sets = HashMap::new();
        for set_path in ["set/one", "set/two"] {
            sets.insert(
                set_path.into(),
                SetRecord {
                    path: set_path.into(),
                    name: set_path.into(),
                    members: vec![chest_path.clone()],
                    stats: vec![Vec::new()],
                    conversions: Vec::new(),
                    skill_bonuses: vec![Vec::new()],
                    mastery_bonuses: vec![Vec::new()],
                    skill_modifiers: vec![Vec::new()],
                    granted_skills: vec![Vec::new()],
                    dual_wield_melee: vec![false],
                    dual_wield_ranged: vec![false],
                },
            );
        }
        let mut high_component = test_item("component/high", Slot::Chest);
        high_component.reqs[0] = 101;
        high_component.augment_slots = vec![("chest".into(), true)];
        let mut high_prefix = test_item("records/items/lootaffixes/prefix/high", Slot::Chest);
        high_prefix.reqs[0] = 101;
        high_prefix.jitter = 0.0;
        let mut preserved_component = test_item("component/preserved", Slot::Chest);
        preserved_component.augment_slots = vec![("chest".into(), true)];
        let mut preserved_augment = test_item("augment/preserved", Slot::Chest);
        preserved_augment.augment_slots = vec![("chest".into(), true)];
        let preserved_prefix = test_item("records/items/lootaffixes/prefix/preserved", Slot::Chest);
        let preserved_suffix = test_item("records/items/lootaffixes/suffix/preserved", Slot::Chest);
        let mut preserved_relic_bonus = test_item("relic-bonus/preserved", Slot::Relic);
        preserved_relic_bonus.stats = Vec::new();
        if let Some(relic) = items.iter_mut().find(|item| item.slot == Slot::Relic) {
            relic.links.push((
                "bonusTableName".into(),
                "records/items/lootaffixes/armor".into(),
            ));
        }
        let db = Box::leak(Box::new(ItemDb {
            items,
            sets,
            components: vec![high_component, preserved_component],
            augments: vec![preserved_augment],
            prefixes: vec![high_prefix, preserved_prefix],
            suffixes: vec![preserved_suffix],
            relic_bonuses: vec![preserved_relic_bonus],
            ..ItemDb::default()
        }));
        for (index, item) in db.items.iter_mut().enumerate() {
            item.id = index as u32;
            db.by_path.insert(item.path.clone(), index as u32);
            db.by_slot[item.slot as usize].push(index as u32);
        }
        db.component_by_path.insert("component/high".into(), 0);
        db.affix_by_path
            .insert("records/items/lootaffixes/prefix/high".into(), (0, 0));
        db.affix_by_path
            .insert("records/items/lootaffixes/prefix/preserved".into(), (0, 1));
        db.affix_by_path
            .insert("records/items/lootaffixes/suffix/preserved".into(), (1, 0));
        db.component_by_path.insert("component/preserved".into(), 1);
        db.augment_by_path.insert("augment/preserved".into(), 0);
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/armor".into(),
            vec![
                "relic-bonus/preserved".into(),
                "records/items/lootaffixes/prefix/high".into(),
                "records/items/lootaffixes/prefix/preserved".into(),
                "records/items/lootaffixes/suffix/preserved".into(),
            ],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/prefix/prefixtables/prefixb01_armor_all.dbr".into(),
            vec![
                "records/items/lootaffixes/prefix/high".into(),
                "records/items/lootaffixes/prefix/preserved".into(),
            ],
        );
        db.relic_bonus_tables.insert(
            "records/items/lootaffixes/suffix/suffixtables/suffixb01_armor_all.dbr".into(),
            vec!["records/items/lootaffixes/suffix/preserved".into()],
        );
        let vocab = Box::leak(Box::new(StatVocab::new()));
        let trees: &'static [ClassTree] = Box::leak(
            vec![
                ClassTree {
                    id: 1,
                    name: "one".into(),
                    mastery: test_skill(),
                    skills: Vec::new(),
                },
                ClassTree {
                    id: 2,
                    name: "two".into(),
                    mastery: test_skill(),
                    skills: Vec::new(),
                },
            ]
            .into_boxed_slice(),
        );
        let constellations = Box::leak(Box::new(HashMap::new()));
        let affinity = Box::leak(Box::new(HashMap::new()));
        let names = Box::leak(Box::new(HashMap::new()));
        let mut evaluator = Evaluator {
            trees,
            items: db,
            vocab,
            constellations,
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity,
            devotion_names: names,
            procs: Box::leak(Box::new(HashMap::new())),
            sets: &db.sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: Default::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        evaluator.build_index();
        let evaluator = Box::leak(Box::new(evaluator));
        let validator = Box::leak(Box::new(BuildValidator::new(
            trees,
            db,
            DevotionRules::new(constellations, affinity, names),
        )));
        let character = Box::leak(Box::new(CharConfig::from_allocations(100, [0; 3], [0; 2])));
        let mut constraints_value = BuildConstraints::default();
        constraints_value.min_resists = [0.0; gd_model::damage::N_TYPES];
        let constraints = Box::leak(Box::new(constraints_value));
        Box::leak(Box::new(TestFixture {
            evaluator,
            validator,
            character,
            constraints,
            template,
            candidates,
        }))
    }

    fn make_request(fixture: &'static TestFixture) -> Layer1ServiceRequest<'static> {
        Layer1ServiceRequest {
            template: fixture.template.clone(),
            candidates: fixture.candidates.clone(),
            fixed: BTreeMap::new(),
            preserve_all: BTreeSet::new(),
            policy: None,
            baseline: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum BackendMode {
        Solved,
        EmptyOffhand,
        Infeasible,
        Limit,
        Failure,
        Malformed,
    }

    #[derive(Debug, Clone)]
    struct FakeBackend {
        mode: BackendMode,
        calls: Rc<Cell<u32>>,
    }

    impl FakeBackend {
        fn diagnostics(code: &str) -> BackendDiagnostics {
            BackendDiagnostics {
                operation: "test.backend".into(),
                code: code.into(),
                message: code.into(),
            }
        }
    }

    impl FeasibilityBackend for FakeBackend {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn solve(
            &mut self,
            model: &gd_constraints::BinaryLinearModel,
            _limits: SolveLimits,
            _sink: &mut dyn gd_constraints::EventSink,
        ) -> gd_constraints::BackendOutcome {
            self.calls.set(self.calls.get() + 1);
            let telemetry = gd_constraints::BackendTelemetry {
                nodes: None,
                iterations: None,
                wall_time_ms: 0,
            };
            match self.mode {
                BackendMode::Solved | BackendMode::EmptyOffhand => {
                    let empty_offhand = matches!(self.mode, BackendMode::EmptyOffhand);
                    gd_constraints::BackendOutcome::Solved {
                        assignment: gd_constraints::BinaryAssignment {
                            selected: {
                                let mut selected = vec![0.0; model.variables.len()];
                                let mut slots = BTreeSet::new();
                                for (index, variable) in model.variables.iter().enumerate() {
                                    let parts: Vec<_> = variable.name.split('/').collect();
                                    let is_empty = parts.get(2) == Some(&"Empty");
                                    if parts.first() == Some(&"gear")
                                        && if is_empty {
                                            empty_offhand
                                                && parts.get(1) == Some(&"OffHand")
                                                && slots.insert("OffHand")
                                        } else {
                                            !(empty_offhand && parts.get(1) == Some(&"Off Hand"))
                                                && slots.insert(
                                                    parts.get(1).copied().unwrap_or_default(),
                                                )
                                        }
                                    {
                                        selected[index] = 1.0;
                                    } else if parts.first() == Some(&"set")
                                        && variable.name.ends_with("tier-1")
                                    {
                                        selected[index] = 1.0;
                                    }
                                }
                                selected
                            },
                        },
                        telemetry,
                    }
                }
                BackendMode::Malformed => gd_constraints::BackendOutcome::Solved {
                    assignment: gd_constraints::BinaryAssignment { selected: vec![] },
                    telemetry,
                },
                BackendMode::Infeasible => gd_constraints::BackendOutcome::Infeasible {
                    diagnostics: Self::diagnostics("INFEASIBLE"),
                    telemetry,
                },
                BackendMode::Limit => gd_constraints::BackendOutcome::Limit {
                    diagnostics: Self::diagnostics("LIMIT"),
                    telemetry,
                },
                BackendMode::Failure => gd_constraints::BackendOutcome::BackendFailure {
                    diagnostics: Self::diagnostics("FAILURE"),
                    telemetry,
                },
            }
        }
    }

    #[test]
    fn layer_one_resistance_projection_matches_canonical_expansion() {
        let mut values = [0_i64; 9];
        add_resistance_stat(&mut values, "defensiveFire", 10.0);
        add_resistance_stat(&mut values, "defensiveLife", 11.0);
        add_resistance_stat(&mut values, "defensiveElementalResistance", 12.0);
        add_resistance_stat(&mut values, "defensiveAllResistance", 13.0);
        assert_eq!(values[0], 35_000);
        assert_eq!(values[1], 25_000);
        assert_eq!(values[2], 25_000);
        assert_eq!(values[7], 24_000);
        assert_eq!(values[8], 13_000);
    }

    #[test]
    fn defensive_modifiers_are_not_accepted_as_additive_fields() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let index = vocab.intern("defensiveFireModifier");
        let mut values = [0_i64; 9];
        let error = add_raw_resistances(&mut values, &[(index, 5.0)], &vocab).unwrap_err();
        assert!(matches!(
            error,
            Layer1Error::UnsupportedField {
                code: "DEFENSIVE_MODIFIER",
                ..
            }
        ));
    }

    fn fixture_assignment(fixture: &'static TestFixture) -> GearAssignment {
        GearAssignment {
            choices: fixture
                .template
                .gear
                .items
                .iter()
                .map(|(&slot, path)| (slot, GearChoice::Item(path.clone())))
                .collect(),
        }
    }

    fn fixed_relic_policy(bonus: Option<Option<&str>>) -> CompiledBuildPolicy {
        let mut policy = CompiledBuildPolicy::default();
        policy.gear.base.insert(
            Slot::Relic,
            CompiledSlotBase::Frozen(Some("test/Relic".into())),
        );
        policy.gear.relic_bonus = bonus.map(|bonus| bonus.map(str::to_owned));
        policy
    }

    #[test]
    fn relic_bonus_policy_is_checked_before_solver_and_free_bonus_is_cleared() {
        let fixture = test_fixture();
        let empty = fixed_relic_policy(Some(None));
        let mut service_request = make_request(fixture);
        service_request.policy = Some(&empty);
        assert!(reject_unsupported(&service_request).is_ok());

        let mut service_request = make_request(fixture);
        service_request.policy = Some(&empty);
        service_request.template.gear.relic_bonus = Some("stale".into());
        assert!(matches!(
            reject_unsupported(&service_request),
            Err(Layer1Error::InvalidRequest {
                code: "FROZEN_RELIC_BONUS_MISMATCH",
                ..
            })
        ));

        let changed = fixed_relic_policy(Some(Some("changed")));
        let mut service_request = make_request(fixture);
        service_request.template.gear.relic_bonus = Some("expected".into());
        service_request.policy = Some(&changed);
        assert!(matches!(
            reject_unsupported(&service_request),
            Err(Layer1Error::InvalidRequest {
                code: "FROZEN_RELIC_BONUS_MISMATCH",
                ..
            })
        ));

        let mut service_request = make_request(fixture);
        service_request.policy = None;
        service_request.template.gear.relic_bonus = Some("stale".into());
        let (translated, disposition) =
            translate_build(&service_request, &fixture_assignment(fixture)).unwrap();
        assert_eq!(translated.gear.relic_bonus, None);
        assert_eq!(
            disposition.slots[&Slot::Relic].relic_bonus,
            StateDisposition::ClearedFree
        );
    }

    #[test]
    fn frozen_addons_require_authoritative_level() {
        let fixture = test_fixture();
        let mut service_request = make_request(fixture);
        let mut policy = CompiledBuildPolicy::default();
        policy
            .components
            .frozen
            .insert(Slot::Chest, Some("component/high".into()));
        service_request.policy = Some(&policy);

        let item = fixture
            .evaluator
            .items
            .items
            .iter()
            .find(|item| item.slot == Slot::Chest)
            .unwrap();
        let mut candidates = vec![
            authoritative_candidate(
                fixture.evaluator,
                fixture.evaluator.vocab,
                Slot::Chest,
                &item.path,
            )
            .unwrap(),
        ];
        assert!(matches!(
            filter_fixed_addons(&service_request, Slot::Chest, &mut candidates),
            Err(Layer1Error::InvalidRequest {
                code: "ADDON_FILTER_EMPTY",
                ..
            })
        ));

        let mut prefix_candidates = vec![
            authoritative_candidate(
                fixture.evaluator,
                fixture.evaluator.vocab,
                Slot::Chest,
                &item.path,
            )
            .unwrap(),
        ];
        let mut prefix_policy = policy.clone();
        prefix_policy.components.frozen.clear();
        prefix_policy.gear.prefix.insert(
            Slot::Chest,
            Some("records/items/lootaffixes/prefix/high".into()),
        );
        let mut request2 = make_request(fixture);
        request2.policy = Some(&prefix_policy);
        assert!(matches!(
            filter_fixed_addons(&request2, Slot::Chest, &mut prefix_candidates),
            Err(Layer1Error::InvalidRequest {
                code: "ADDON_FILTER_EMPTY",
                ..
            })
        ));
    }

    #[test]
    fn translation_clears_free_rolls_and_preserves_full_frozen_state() {
        let fixture = test_fixture();
        let assignment = fixture_assignment(fixture);
        let mut request = make_request(fixture);
        request.template.gear.prefix.insert(Slot::Chest, "p".into());
        request.template.gear.suffix.insert(Slot::Chest, "s".into());
        request
            .template
            .gear
            .component
            .insert(Slot::Chest, "c".into());
        request
            .template
            .gear
            .augment
            .insert(Slot::Chest, "a".into());
        request
            .template
            .rolls
            .insert("Chest".into(), Default::default());
        let (free, free_state) = translate_build(&request, &assignment).unwrap();
        assert!(free.gear.prefix.get(&Slot::Chest).is_none());
        assert!(free.gear.suffix.get(&Slot::Chest).is_none());
        assert!(free.gear.component.get(&Slot::Chest).is_none());
        assert!(free.gear.augment.get(&Slot::Chest).is_none());
        assert!(free.rolls.is_empty());
        assert_eq!(
            free_state.slots[&Slot::Chest].rolls,
            StateDisposition::ClearedFree
        );

        let mut policy = CompiledBuildPolicy::default();
        policy.gear.base.insert(
            Slot::Chest,
            CompiledSlotBase::Frozen(Some("test/Chest".into())),
        );
        policy
            .components
            .frozen
            .insert(Slot::Chest, Some("c".into()));
        policy.augments.frozen.insert(Slot::Chest, Some("a".into()));
        policy.gear.prefix.insert(Slot::Chest, Some("p".into()));
        policy.gear.suffix.insert(Slot::Chest, Some("s".into()));
        request.policy = Some(&policy);
        let (frozen, frozen_state) = translate_build(&request, &assignment).unwrap();
        assert_eq!(frozen.gear.prefix.get(&Slot::Chest), Some(&"p".into()));
        assert_eq!(frozen.gear.suffix.get(&Slot::Chest), Some(&"s".into()));
        assert_eq!(frozen.gear.component.get(&Slot::Chest), Some(&"c".into()));
        assert_eq!(frozen.gear.augment.get(&Slot::Chest), Some(&"a".into()));
        assert_eq!(frozen.rolls.len(), 1);
        assert_eq!(
            frozen_state.slots[&Slot::Chest].component,
            StateDisposition::PreservedFrozen
        );
    }

    #[test]
    fn translation_covers_base_and_independent_disposition_matrix() {
        let fixture = test_fixture();
        let assignment = fixture_assignment(fixture);
        let mut template = fixture.template.clone();
        template.gear.prefix.insert(Slot::Chest, "p".into());
        template.gear.suffix.insert(Slot::Chest, "s".into());
        template.gear.ascended.insert(Slot::Chest, "x".into());
        template.gear.component.insert(Slot::Chest, "c".into());
        template.gear.augment.insert(Slot::Chest, "a".into());

        let mut policy = CompiledBuildPolicy::default();
        policy.gear.base.insert(
            Slot::Chest,
            CompiledSlotBase::Frozen(Some("test/Chest".into())),
        );
        policy.gear.prefix.insert(Slot::Chest, Some("p".into()));
        policy.gear.suffix.insert(Slot::Chest, Some("s".into()));
        policy.gear.ascended.insert(Slot::Chest, Some("x".into()));
        let mut base_affixes = make_request(fixture);
        base_affixes.template = template.clone();
        base_affixes.policy = Some(&policy);
        let (build, state) = translate_build(&base_affixes, &assignment).unwrap();
        assert_eq!(build.gear.prefix.get(&Slot::Chest), Some(&"p".into()));
        assert_eq!(build.gear.ascended.get(&Slot::Chest), Some(&"x".into()));
        assert!(build.gear.component.get(&Slot::Chest).is_none());
        assert_eq!(
            state.slots[&Slot::Chest].prefix,
            StateDisposition::PreservedIndependentlyFrozen
        );

        let mut independent = CompiledBuildPolicy::default();
        independent
            .components
            .frozen
            .insert(Slot::Chest, Some("c".into()));
        independent
            .augments
            .frozen
            .insert(Slot::Chest, Some("a".into()));
        independent
            .gear
            .prefix
            .insert(Slot::Chest, Some("p".into()));
        independent
            .gear
            .suffix
            .insert(Slot::Chest, Some("s".into()));
        independent
            .gear
            .ascended
            .insert(Slot::Chest, Some("x".into()));
        let mut independent_request = make_request(fixture);
        independent_request.template = template;
        independent_request.policy = Some(&independent);
        let (build, state) = translate_build(&independent_request, &assignment).unwrap();
        assert_eq!(build.gear.component.get(&Slot::Chest), Some(&"c".into()));
        assert_eq!(build.gear.augment.get(&Slot::Chest), Some(&"a".into()));
        assert_eq!(build.gear.ascended.get(&Slot::Chest), Some(&"x".into()));
        assert_eq!(
            state.slots[&Slot::Chest].component,
            StateDisposition::PreservedIndependentlyFrozen
        );
        assert_eq!(
            state.slots[&Slot::Chest].prefix,
            StateDisposition::PreservedIndependentlyFrozen
        );
        assert_eq!(
            state.slots[&Slot::Chest].ascended,
            StateDisposition::PreservedIndependentlyFrozen
        );
    }

    #[test]
    fn imported_rolls_are_rejected_when_preservation_is_required_and_cleared_when_free() {
        let fixture = test_fixture();
        let mut request = make_request(fixture);
        request
            .template
            .rolls
            .insert("Chest".into(), Default::default());
        request.template.gear.prefix.insert(Slot::Chest, "p".into());
        request.template.gear.suffix.insert(Slot::Chest, "s".into());
        let mut policy = CompiledBuildPolicy::default();
        policy.gear.prefix.insert(Slot::Chest, Some("p".into()));
        policy.gear.suffix.insert(Slot::Chest, Some("s".into()));
        request.policy = Some(&policy);
        assert!(matches!(
            reject_unsupported(&request),
            Err(Layer1Error::UnsupportedField {
                code: "IMPORTED_ROLL_IDENTITY",
                ..
            })
        ));
        let mut free_request = make_request(fixture);
        free_request
            .template
            .rolls
            .insert("Chest".into(), Default::default());
        let (build, state) = translate_build(&free_request, &fixture_assignment(fixture)).unwrap();
        assert!(build.rolls.is_empty());
        assert_eq!(
            state.slots[&Slot::Chest].rolls,
            StateDisposition::ClearedFree
        );
    }

    #[test]
    fn unsupported_policy_and_constraint_fields_fail_closed() {
        let fixture = test_fixture();
        let mut policy = CompiledBuildPolicy::default();
        policy
            .gear
            .legacy_locks
            .push(gd_model::build_policy::LockSpec {
                fragment: "fragment".into(),
                count: 1,
            });
        let mut request = make_request(fixture);
        request.policy = Some(&policy);
        assert!(matches!(
            reject_unsupported(&request),
            Err(Layer1Error::UnsupportedPolicy {
                code: "LEGACY_LOCK",
                ..
            })
        ));

        let mut constraints = (*fixture.constraints).clone();
        constraints.min_life = 1.0;
        let mut request = make_request(fixture);
        request.constraints = Box::leak(Box::new(constraints));
        assert!(matches!(
            reject_unsupported(&request),
            Err(Layer1Error::UnsupportedConstraint {
                code: "NON_LAYER1_FLOOR",
                ..
            })
        ));

        let mut physical = (*fixture.constraints).clone();
        physical.min_resists[damage::PHYS as usize] = 1.0;
        let mut request = make_request(fixture);
        request.constraints = Box::leak(Box::new(physical));
        assert!(matches!(
            reject_unsupported(&request),
            Err(Layer1Error::UnsupportedConstraint {
                code: "PHYSICAL_RESISTANCE_FLOOR",
                ..
            })
        ));
    }

    #[test]
    fn fake_backend_assignment_reaches_authoritative_gates() {
        let fixture = test_fixture();
        let calls = Rc::new(Cell::new(0));
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::Solved,
            calls: calls.clone(),
        });
        let outcome = kernel.solve(&make_request(fixture));
        assert!(matches!(outcome, Layer1Outcome::Validated(_)));
        assert_eq!(calls.get(), 1);
        if let Layer1Outcome::Validated(value) = outcome {
            assert!(value.gates.complete);
            assert!(value.gates.validator);
            assert!(value.gates.policy);
            assert!(value.gates.requirements);
            assert!(value.gates.constraint_report);
            assert!(value.gates.set_parity);
        }
    }

    #[test]
    fn restricted_repair_requires_and_reports_an_actual_base_change() {
        let fixture = test_fixture();
        fixture.evaluator.cache.enable_work_meter();
        fixture.evaluator.cache.reset_work_meter().unwrap();
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let request = RestrictedRepairRequest {
            baseline: &fixture.template,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
            )]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: Some(1),
        };
        let RepairOutcome::Repaired(value) = kernel.repair(&request) else {
            panic!("restricted repair should find the alternate head")
        };
        assert_eq!(value.changed_slots.len(), 1);
        assert_eq!(value.changed_slots[0].slot, Slot::Head);
        assert_eq!(value.build.gear.items[&Slot::Head], "test/Head-alt");
        let work = fixture.evaluator.cache.work_snapshot();
        assert_eq!(work.kernel_repair_requests, 1);
        assert_eq!(work.kernel_solve_requests, 1);
        assert_eq!(work.kernel_translations, 1);
        for &slot in CANONICAL_SLOTS {
            if slot != Slot::Head {
                assert_eq!(
                    value.build.gear.items.get(&slot),
                    fixture.template.gear.items.get(&slot)
                );
                assert_eq!(
                    value.dispositions.slots[&slot].component,
                    StateDisposition::PreservedFrozen
                );
            }
        }
    }

    #[test]
    fn composed_kernel_rejects_attribute_deficit_without_explicit_stage() {
        let fixture = test_fixture();
        let candidates = BTreeMap::from([(
            Slot::Head,
            Layer1Candidates(vec!["test/Head".into(), "test/Head-attr".into()]),
        )]);
        let request = CompositionRepairRequest {
            repair: RestrictedRepairRequest {
                baseline: &fixture.template,
                free_slots: BTreeSet::from([Slot::Head]),
                candidates,
                policy: None,
                constraints: fixture.constraints,
                evaluator: fixture.evaluator,
                character: fixture.character,
                validator: fixture.validator,
                limits: SolveLimits::default(),
                min_base_changes: Some(1),
                max_base_changes: Some(1),
            },
            stages: CompositionStages::default(),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair_composed(&request),
            CompositionKernelOutcome::StageNotPermitted {
                stage: CompositionStage::Attributes,
                ..
            }
        ));
    }

    #[test]
    fn composed_kernel_rejects_effective_skill_change_without_explicit_stage() {
        let fixture = test_fixture();
        let candidates = BTreeMap::from([(
            Slot::Head,
            Layer1Candidates(vec!["test/Head".into(), "test/Head-skill".into()]),
        )]);
        let request = CompositionRepairRequest {
            repair: RestrictedRepairRequest {
                baseline: &fixture.template,
                free_slots: BTreeSet::from([Slot::Head]),
                candidates,
                policy: None,
                constraints: fixture.constraints,
                evaluator: fixture.evaluator,
                character: fixture.character,
                validator: fixture.validator,
                limits: SolveLimits::default(),
                min_base_changes: Some(1),
                max_base_changes: Some(1),
            },
            stages: CompositionStages::default(),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair_composed(&request),
            CompositionKernelOutcome::StageNotPermitted {
                stage: CompositionStage::Skills,
                ..
            }
        ));
    }

    #[test]
    fn restricted_repair_rejects_empty_free_set_and_unchanged_domain() {
        let fixture = test_fixture();
        let request = RestrictedRepairRequest {
            baseline: &fixture.template,
            free_slots: BTreeSet::new(),
            candidates: BTreeMap::new(),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: None,
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair(&request),
            RepairOutcome::InvalidRequest { .. }
        ));

        let request = RestrictedRepairRequest {
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(Slot::Head, Layer1Candidates(vec!["test/Head".into()]))]),
            ..request
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair(&request),
            RepairOutcome::Infeasible { .. }
        ));
    }

    #[test]
    fn restricted_repair_statuses_are_typed_and_never_fallback() {
        let fixture = test_fixture();
        for mode in [
            BackendMode::Infeasible,
            BackendMode::Limit,
            BackendMode::Failure,
            BackendMode::Malformed,
        ] {
            let calls = Rc::new(Cell::new(0));
            let request = RestrictedRepairRequest {
                baseline: &fixture.template,
                free_slots: BTreeSet::from([Slot::Head]),
                candidates: BTreeMap::from([(
                    Slot::Head,
                    Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
                )]),
                policy: None,
                constraints: fixture.constraints,
                evaluator: fixture.evaluator,
                character: fixture.character,
                validator: fixture.validator,
                limits: SolveLimits::default(),
                min_base_changes: None,
                max_base_changes: Some(1),
            };
            let mut kernel = ConstraintKernel::new(FakeBackend {
                mode,
                calls: calls.clone(),
            });
            let outcome = kernel.repair(&request);
            assert_eq!(calls.get(), 1, "repair mode {mode:?}");
            assert!(matches!(
                (mode, outcome),
                (BackendMode::Infeasible, RepairOutcome::Infeasible { .. })
                    | (BackendMode::Limit, RepairOutcome::Limit { .. })
                    | (BackendMode::Failure, RepairOutcome::BackendFailure { .. })
                    | (BackendMode::Malformed, RepairOutcome::BackendFailure { .. })
            ));
        }
    }

    #[test]
    fn restricted_repair_max_zero_conflicts_with_minimum_change() {
        let fixture = test_fixture();
        let request = RestrictedRepairRequest {
            baseline: &fixture.template,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
            )]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: Some(0),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair(&request),
            RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "MIN_EXCEEDS_EFFECTIVE_MAX",
                    ..
                }
            }
        ));
    }

    #[test]
    fn restricted_repair_enforces_requested_multi_slot_minimum() {
        let fixture = test_fixture();
        let request = RestrictedRepairRequest {
            baseline: &fixture.template,
            free_slots: BTreeSet::from([Slot::Head, Slot::Chest]),
            candidates: BTreeMap::from([
                (
                    Slot::Head,
                    Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
                ),
                (
                    Slot::Chest,
                    Layer1Candidates(vec!["test/Chest".into(), "test/Chest-alt".into()]),
                ),
            ]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: Some(2),
            max_base_changes: Some(2),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let RepairOutcome::Repaired(value) = kernel.repair(&request) else {
            panic!("two-slot repair must solve")
        };
        assert_eq!(value.changed_slots.len(), 2);
        assert_eq!(
            value
                .changed_slots
                .iter()
                .map(|change| change.slot)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([Slot::Head, Slot::Chest])
        );
        assert!(value.gates.complete);
        assert!(value.gates.validator);
        assert!(value.gates.policy);
        assert!(value.gates.requirements);
        assert!(value.gates.constraint_report);
        assert!(value.gates.set_parity);
    }

    #[test]
    fn restricted_repair_minimum_cannot_widen_policy_budget() {
        let fixture = test_fixture();
        let mut policy = CompiledBuildPolicy::default();
        policy.change_budgets.max_gear_base_changes = Some(1);
        let request = RestrictedRepairRequest {
            baseline: &fixture.template,
            free_slots: BTreeSet::from([Slot::Head, Slot::Chest]),
            candidates: BTreeMap::from([
                (
                    Slot::Head,
                    Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
                ),
                (
                    Slot::Chest,
                    Layer1Candidates(vec!["test/Chest".into(), "test/Chest-alt".into()]),
                ),
            ]),
            policy: Some(&policy),
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: Some(2),
            max_base_changes: Some(2),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        assert!(matches!(
            kernel.repair(&request),
            RepairOutcome::InvalidRequest {
                error: Layer1Error::InvalidRequest {
                    code: "MIN_EXCEEDS_EFFECTIVE_MAX",
                    ..
                }
            }
        ));
    }

    #[test]
    fn restricted_repair_max_is_intersection_of_request_and_policy() {
        let cases = [
            (Some(2), Some(1), Some(1)),
            (Some(1), Some(2), Some(1)),
            (None, Some(1), Some(1)),
            (Some(1), None, Some(1)),
        ];
        for (request_limit, policy_limit, expected) in cases {
            assert_eq!(
                effective_max_base_changes(request_limit, policy_limit),
                expected,
                "request={request_limit:?} policy={policy_limit:?}"
            );
        }

        let fixture = test_fixture();
        let mut policy = CompiledBuildPolicy::default();
        policy.change_budgets.max_gear_base_changes = Some(1);
        let mut service = make_request(fixture);
        service.policy = Some(&policy);
        let mut model = extract_request(&service).unwrap();
        model.max_base_changes = effective_max_base_changes(Some(2), Some(1));
        let compiled = gd_constraints::compile_layer1(&model).unwrap();
        assert_eq!(
            compiled
                .model
                .rows
                .iter()
                .find(|row| row.name == "base_change_budget")
                .map(|row| row.rhs),
            Some(1)
        );
    }

    #[test]
    fn restricted_repair_rejects_state_on_absent_offhand_before_backend() {
        let fixture = test_fixture_with_two_hand(true);
        let mut baseline = fixture.template.clone();
        baseline.gear.items.remove(&Slot::OffHand);
        let request = RestrictedRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
            )]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: None,
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.repair(&request);
        assert!(matches!(outcome, RepairOutcome::Repaired(_)));

        baseline
            .gear
            .component
            .insert(Slot::OffHand, "invalid-offhand-state".into());
        let request = RestrictedRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
            )]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: None,
        };
        let calls = Rc::new(Cell::new(0));
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::Solved,
            calls: calls.clone(),
        });
        assert!(matches!(
            kernel.repair(&request),
            RepairOutcome::InvalidBaseline {
                error: Layer1Error::InvalidRequest {
                    code: "ABSENT_OFFHAND_STATE",
                    ..
                }
            }
        ));
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn restricted_repair_preserves_populated_nonfree_state_exactly() {
        let fixture = test_fixture();
        let mut baseline = fixture.template.clone();
        baseline.gear.prefix.insert(
            Slot::Chest,
            "records/items/lootaffixes/prefix/preserved".into(),
        );
        baseline.gear.suffix.insert(
            Slot::Chest,
            "records/items/lootaffixes/suffix/preserved".into(),
        );
        baseline
            .gear
            .component
            .insert(Slot::Chest, "component/preserved".into());
        baseline
            .gear
            .augment
            .insert(Slot::Chest, "augment/preserved".into());
        baseline.gear.relic_bonus = Some("relic-bonus/preserved".into());
        baseline
            .rolls
            .insert("Chest".into(), SlotRollSeeds::default());
        let request = RestrictedRepairRequest {
            baseline: &baseline,
            free_slots: BTreeSet::from([Slot::Head]),
            candidates: BTreeMap::from([(
                Slot::Head,
                Layer1Candidates(vec!["test/Head".into(), "test/Head-alt".into()]),
            )]),
            policy: None,
            constraints: fixture.constraints,
            evaluator: fixture.evaluator,
            character: fixture.character,
            validator: fixture.validator,
            limits: SolveLimits::default(),
            min_base_changes: None,
            max_base_changes: Some(1),
        };
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.repair(&request);
        let RepairOutcome::Repaired(value) = outcome else {
            panic!("populated-state repair should solve: {outcome:?}")
        };
        assert_eq!(value.changed_slots.len(), 1);
        assert_eq!(value.changed_slots[0].slot, Slot::Head);
        assert_eq!(value.build.classes, baseline.classes);
        assert_eq!(value.build.mastery, baseline.mastery);
        assert_eq!(value.build.attributes, baseline.attributes);
        assert_eq!(value.build.skills, baseline.skills);
        assert_eq!(value.build.devotions, baseline.devotions);
        assert_eq!(value.build.main_skill, baseline.main_skill);
        assert_eq!(value.build.gear.relic_bonus, baseline.gear.relic_bonus);
        for &slot in CANONICAL_SLOTS {
            if slot == Slot::Head {
                continue;
            }
            assert_eq!(
                value.build.gear.items.get(&slot),
                baseline.gear.items.get(&slot)
            );
            assert_eq!(
                value.build.gear.prefix.get(&slot),
                baseline.gear.prefix.get(&slot)
            );
            assert_eq!(
                value.build.gear.suffix.get(&slot),
                baseline.gear.suffix.get(&slot)
            );
            assert_eq!(
                value.build.gear.component.get(&slot),
                baseline.gear.component.get(&slot)
            );
            assert_eq!(
                value.build.gear.augment.get(&slot),
                baseline.gear.augment.get(&slot)
            );
        }
        assert_eq!(value.build.rolls, baseline.rolls);
        assert_eq!(
            value.dispositions.slots[&Slot::Chest].prefix,
            StateDisposition::PreservedFrozen
        );
        assert_eq!(
            value.dispositions.slots[&Slot::Chest].rolls,
            StateDisposition::PreservedFrozen
        );
    }

    #[test]
    fn fake_backend_empty_offhand_translates_to_complete_build() {
        let fixture = test_fixture();
        let calls = Rc::new(Cell::new(0));
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::EmptyOffhand,
            calls: calls.clone(),
        });
        let outcome = kernel.solve(&make_request(fixture));
        assert_eq!(calls.get(), 1);
        if let Layer1Outcome::AuthoritativeRejection { gates, .. } = &outcome {
            eprintln!("empty gates: {gates:?}");
        }
        let value = match outcome {
            Layer1Outcome::Validated(value) => value,
            Layer1Outcome::Infeasible { diagnostics, .. } => panic!("infeasible: {diagnostics:?}"),
            Layer1Outcome::Limit { diagnostics, .. } => panic!("limit: {diagnostics:?}"),
            Layer1Outcome::BackendFailure { diagnostics, .. } => panic!("backend: {diagnostics:?}"),
            Layer1Outcome::TranslationFailure { error, .. } => panic!("translation: {error:?}"),
            Layer1Outcome::AuthoritativeRejection { gates, .. } => panic!("gates: {gates:?}"),
            Layer1Outcome::InvalidRequest { error } => panic!("request: {error:?}"),
        };
        assert!(!value.build.gear.items.contains_key(&Slot::OffHand));
        assert_eq!(
            value.translation.slots[&Slot::OffHand].component,
            StateDisposition::ClearedFree
        );
    }

    #[test]
    fn highs_service_accepts_two_hand_with_no_offhand_candidates() {
        let fixture = test_fixture_with_two_hand(true);
        let mut request = make_request(fixture);
        request
            .candidates
            .insert(Slot::OffHand, Layer1Candidates(Vec::new()));
        let policy = CompiledBuildPolicy::default();
        request.policy = Some(&policy);
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.solve(&request);
        let Layer1Outcome::Validated(value) = outcome else {
            panic!("two-handed build with no offhand candidates should solve")
        };
        assert!(!value.build.gear.items.contains_key(&Slot::OffHand));
    }

    #[test]
    fn absent_offhand_addon_pin_is_rejected_before_backend() {
        let fixture = test_fixture_with_two_hand(true);
        let mut request = make_request(fixture);
        request
            .candidates
            .insert(Slot::OffHand, Layer1Candidates(Vec::new()));
        let mut policy = CompiledBuildPolicy::default();
        policy.components.frozen.insert(Slot::OffHand, None);
        request.policy = Some(&policy);
        let calls = Rc::new(Cell::new(0));
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::Solved,
            calls: calls.clone(),
        });
        let Layer1Outcome::InvalidRequest { error } = kernel.solve(&request) else {
            panic!("absent offhand addon pin must fail before backend")
        };
        assert!(matches!(
            error,
            Layer1Error::UnsupportedPolicy {
                code: "EMPTY_OFFHAND_ADDON_PIN",
                ..
            }
        ));
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn highs_service_honors_frozen_absent_offhand() {
        let fixture = test_fixture();
        let mut policy = CompiledBuildPolicy::default();
        policy
            .gear
            .base
            .insert(Slot::OffHand, CompiledSlotBase::Frozen(None));
        let mut request = make_request(fixture);
        request.policy = Some(&policy);
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.solve(&request);
        let Layer1Outcome::Validated(value) = outcome else {
            panic!("frozen absent offhand should pass authoritative gates")
        };
        assert!(!value.build.gear.items.contains_key(&Slot::OffHand));
    }

    #[test]
    fn backend_statuses_are_typed_and_never_fallback() {
        let fixture = test_fixture();
        for mode in [
            BackendMode::Infeasible,
            BackendMode::Limit,
            BackendMode::Failure,
            BackendMode::Malformed,
        ] {
            let calls = Rc::new(Cell::new(0));
            let mut kernel = ConstraintKernel::new(FakeBackend {
                mode,
                calls: calls.clone(),
            });
            let outcome = kernel.solve(&make_request(fixture));
            assert_eq!(calls.get(), 1, "backend mode {mode:?}");
            match (mode, outcome) {
                (BackendMode::Infeasible, Layer1Outcome::Infeasible { .. })
                | (BackendMode::Limit, Layer1Outcome::Limit { .. })
                | (BackendMode::Failure, Layer1Outcome::BackendFailure { .. })
                | (BackendMode::Malformed, Layer1Outcome::BackendFailure { .. }) => {}
                _ => panic!("unexpected backend outcome"),
            }
        }
    }

    #[test]
    fn work_meter_reconciles_kernel_statuses_and_authoritative_gates() {
        let fixture = test_fixture();
        fixture.evaluator.cache.enable_work_meter();
        fixture.evaluator.cache.reset_work_meter().unwrap();
        let calls = Rc::new(Cell::new(0));
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::Solved,
            calls,
        });
        assert!(matches!(
            kernel.solve(&make_request(fixture)),
            Layer1Outcome::Validated(_)
        ));
        let solved = fixture.evaluator.cache.work_snapshot();
        assert_eq!(solved.kernel_model_builds, 1);
        assert_eq!(solved.kernel_solve_requests, 1);
        assert_eq!(solved.kernel_translations, 1);
        assert_eq!(solved.kernel_completeness_gates, 1);
        assert_eq!(solved.kernel_validator_gates, 1);
        assert_eq!(solved.kernel_policy_gates, 1);
        assert_eq!(solved.kernel_requirement_gates, 1);
        assert_eq!(solved.kernel_constraint_report_gates, 1);
        assert_eq!(solved.kernel_set_parity_checks, 1);
        assert_eq!(solved.kernel_infeasible, 0);
        assert_eq!(solved.kernel_limits, 0);
        assert_eq!(solved.kernel_backend_failures, 0);
        assert_eq!(solved.kernel_repair_requests, 0);

        for (mode, field) in [
            (BackendMode::Infeasible, "infeasible"),
            (BackendMode::Limit, "limit"),
            (BackendMode::Failure, "backend failure"),
        ] {
            fixture.evaluator.cache.reset_work_meter().unwrap();
            let mut kernel = ConstraintKernel::new(FakeBackend {
                mode,
                calls: Rc::new(Cell::new(0)),
            });
            let outcome = kernel.solve(&make_request(fixture));
            assert!(
                matches!(
                    (&mode, &outcome),
                    (BackendMode::Infeasible, Layer1Outcome::Infeasible { .. })
                        | (BackendMode::Limit, Layer1Outcome::Limit { .. })
                        | (BackendMode::Failure, Layer1Outcome::BackendFailure { .. })
                ),
                "unexpected {field} outcome: {outcome:?}"
            );
            let snapshot = fixture.evaluator.cache.work_snapshot();
            assert_eq!(snapshot.kernel_model_builds, 1, "{field}");
            assert_eq!(snapshot.kernel_solve_requests, 1, "{field}");
            assert_eq!(snapshot.kernel_translations, 0, "{field}");
            assert_eq!(snapshot.kernel_completeness_gates, 0, "{field}");
            assert_eq!(snapshot.kernel_validator_gates, 0, "{field}");
            assert_eq!(snapshot.kernel_policy_gates, 0, "{field}");
            assert_eq!(snapshot.kernel_requirement_gates, 0, "{field}");
            assert_eq!(snapshot.kernel_constraint_report_gates, 0, "{field}");
            assert_eq!(snapshot.kernel_set_parity_checks, 0, "{field}");
            assert_eq!(
                snapshot.kernel_infeasible,
                u64::from(matches!(mode, BackendMode::Infeasible)),
                "{field}"
            );
            assert_eq!(
                snapshot.kernel_limits,
                u64::from(matches!(mode, BackendMode::Limit)),
                "{field}"
            );
            assert_eq!(
                snapshot.kernel_backend_failures,
                u64::from(matches!(mode, BackendMode::Failure)),
                "{field}"
            );
        }

        // A backend can return a structurally incompatible assignment. The
        // service must expose the authoritative rejection and still account
        // for translation and each gate it attempted.
        let rejection_fixture = test_fixture_with_two_hand(true);
        rejection_fixture.evaluator.cache.enable_work_meter();
        rejection_fixture
            .evaluator
            .cache
            .reset_work_meter()
            .unwrap();
        let mut kernel = ConstraintKernel::new(FakeBackend {
            mode: BackendMode::Solved,
            calls: Rc::new(Cell::new(0)),
        });
        let outcome = kernel.solve(&make_request(rejection_fixture));
        assert!(matches!(
            outcome,
            Layer1Outcome::AuthoritativeRejection { .. }
        ));
        let rejection = rejection_fixture.evaluator.cache.work_snapshot();
        assert_eq!(rejection.kernel_model_builds, 1);
        assert_eq!(rejection.kernel_solve_requests, 1);
        assert_eq!(rejection.kernel_translations, 1);
        assert_eq!(rejection.kernel_completeness_gates, 1);
        assert_eq!(rejection.kernel_validator_gates, 1);
        assert_eq!(rejection.kernel_backend_failures, 0);
    }

    #[test]
    fn highs_service_smoke_preserves_complete_build_boundary() {
        let fixture = test_fixture();
        let mut kernel = ConstraintKernel::new(gd_constraints::HighsBackend::new());
        let outcome = kernel.solve(&make_request(fixture));
        assert!(matches!(outcome, Layer1Outcome::Validated(_)));
    }

    #[test]
    fn multi_set_memberships_are_authoritative_not_stale_item_set() {
        let fixture = test_fixture();
        let item_path = fixture.template.gear.items[&Slot::Chest].clone();
        let candidate = authoritative_candidate(
            fixture.evaluator,
            fixture.evaluator.vocab,
            Slot::Chest,
            &item_path,
        )
        .unwrap();
        let memberships: BTreeSet<_> = candidate.set_memberships.into_iter().collect();
        assert_eq!(
            memberships,
            ["set/one".to_string(), "set/two".to_string()]
                .into_iter()
                .collect()
        );
        assert_eq!(candidate.set, None);
    }

    #[test]
    fn set_grants_require_item_set_parity() {
        let fixture = test_fixture();
        let item_path = fixture.template.gear.items[&Slot::Chest].clone();
        let candidate = authoritative_candidate(
            fixture.evaluator,
            fixture.evaluator.vocab,
            Slot::Chest,
            &item_path,
        )
        .unwrap();
        let domains = BTreeMap::from([(Slot::Chest, vec![candidate])]);
        let stale = extract_set_tiers(
            fixture.evaluator.sets,
            fixture.evaluator.items,
            fixture.evaluator.vocab,
            &domains,
        )
        .unwrap();
        assert!(!stale["set/one"][0].dual_wield_melee);

        let mut matching_items = ItemDb::default();
        let mut matching_item = fixture
            .evaluator
            .items
            .items
            .iter()
            .find(|item| item.path == item_path)
            .unwrap()
            .clone();
        matching_item.set = Some("set/one".into());
        matching_items.items.push(matching_item);
        let mut matching_sets = fixture.evaluator.sets.clone();
        matching_sets.get_mut("set/one").unwrap().dual_wield_melee = vec![true];
        let matching = extract_set_tiers(
            &matching_sets,
            &matching_items,
            fixture.evaluator.vocab,
            &domains,
        )
        .unwrap();
        assert!(matching["set/one"][0].dual_wield_melee);
    }

    #[test]
    fn set_grant_matches_authoritative_loadout_and_divergence_fails_closed() {
        let mut main = test_item("main", Slot::MainHand);
        main.type_name = "WeaponMelee_Sword".into();
        main.set = Some("set".into());
        let mut off = test_item("off", Slot::OffHand);
        off.type_name = "WeaponMelee_Sword".into();
        off.set = Some("set".into());
        let mut db = ItemDb::default();
        db.items = vec![main.clone(), off.clone()];
        db.by_path.insert("main".into(), 0);
        db.by_path.insert("off".into(), 1);
        db.sets.insert(
            "set".into(),
            SetRecord {
                path: "set".into(),
                name: "set".into(),
                members: vec!["main".into(), "off".into()],
                stats: vec![Vec::new(), Vec::new()],
                conversions: Vec::new(),
                skill_bonuses: vec![Vec::new(), Vec::new()],
                mastery_bonuses: vec![Vec::new(), Vec::new()],
                skill_modifiers: vec![Vec::new(), Vec::new()],
                granted_skills: vec![Vec::new(), Vec::new()],
                dual_wield_melee: vec![false, true],
                dual_wield_ranged: vec![false, false],
            },
        );
        let gear = HashMap::from([
            (Slot::MainHand, "main".into()),
            (Slot::OffHand, "off".into()),
        ]);
        assert!(items::loadout_legal(&db, &gear));

        let candidate = GearCandidate {
            id: "main".into(),
            slot: Slot::MainHand,
            resistances: [0; 9],
            set_memberships: vec!["set".into()],
            set: None,
            weapon_kind: Some(WeaponKind::Melee),
            two_handed: false,
            dual_wield_melee: false,
            dual_wield_ranged: false,
        };
        let off_candidate = GearCandidate {
            id: "off".into(),
            slot: Slot::OffHand,
            resistances: [0; 9],
            set_memberships: vec!["set".into()],
            set: None,
            weapon_kind: Some(WeaponKind::Melee),
            two_handed: false,
            dual_wield_melee: false,
            dual_wield_ranged: false,
        };
        let domains = BTreeMap::from([
            (Slot::MainHand, vec![candidate]),
            (Slot::OffHand, vec![off_candidate]),
        ]);
        let tiers = extract_set_tiers(&db.sets, &db, &StatVocab::new(), &domains).unwrap();
        assert!(tiers["set"][1].dual_wield_melee);

        db.items[0].set = None;
        let stale = extract_set_tiers(&db.sets, &db, &StatVocab::new(), &domains).unwrap();
        assert!(!stale["set"][1].dual_wield_melee);
        assert!(!items::loadout_legal(&db, &gear));
    }
}
