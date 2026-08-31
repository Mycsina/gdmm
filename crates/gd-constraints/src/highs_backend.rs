//! HiGHS implementation of the solver-independent feasibility backend.
//!
//! The HiGHS objects are deliberately created and consumed inside `solve`.
//! The maintained `highs` wrapper exposes a model whose native handle is not
//! `Send`/`Sync`; keeping no model state in [`HighsBackend`] also makes the
//! backend safe to use as a stateless service from a worker thread.

use crate::{
    BackendDiagnostics, BackendOutcome, BackendTelemetry, BinaryLinearModel, EventSink,
    FeasibilityBackend, ObjectiveSense, Relation, SolveLimits,
};
use highs::{ColProblem, HighsModelStatus, HighsSolutionStatus, Integrality, Model};
use std::convert::TryFrom;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

/// The first production feasibility backend.
///
/// It intentionally holds no native model.  A fresh model is built and
/// solved in the calling worker thread for every request.
#[derive(Debug, Default, Clone, Copy)]
pub struct HighsBackend;

impl HighsBackend {
    pub const fn new() -> Self {
        Self
    }

    /// Version identity is kept in telemetry and evidence so a future backend
    /// replacement can be compared without ambiguity.
    pub const VERSION: &'static str = "highs-2.4.0/highs-sys-1.15.0/HiGHS-1.15.0";
}

impl FeasibilityBackend for HighsBackend {
    fn name(&self) -> &'static str {
        Self::VERSION
    }

    fn solve(
        &mut self,
        model: &BinaryLinearModel,
        limits: SolveLimits,
        _sink: &mut dyn EventSink,
    ) -> BackendOutcome {
        let started = Instant::now();
        let telemetry = |backend_telemetry: BackendTelemetry| backend_telemetry;

        if let Some(diagnostics) = validate_native_dimensions(model) {
            return BackendOutcome::BackendFailure {
                diagnostics,
                telemetry: telemetry(elapsed_telemetry(started)),
            };
        }

        let mut native = match Model::try_new(ColProblem::new()) {
            Ok(model) => model,
            Err(status) => {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("model.create", "MODEL_CREATE", format!("{status:?}")),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        };

        // Setting these through `try_set_option` is important: an unsupported
        // or malformed option is a typed backend failure, never a panic.
        for (name, value) in [
            ("output_flag", OptionValue::Bool(false)),
            ("log_to_console", OptionValue::Bool(false)),
            ("parallel", OptionValue::Text("off")),
            ("random_seed", OptionValue::Int(0)),
            ("threads", OptionValue::Int(1)),
        ] {
            if let Err(error) = set_option(&mut native, name, value) {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("model.option", "OPTION_ERROR", error),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        }
        if let Some(nodes) = limits.max_nodes {
            let Ok(nodes) = i32::try_from(nodes) else {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic(
                        "model.option",
                        "INVALID_NODE_LIMIT",
                        format!("max_nodes {nodes} exceeds HiGHS option range"),
                    ),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            };
            if let Err(error) = native.try_set_option("mip_max_nodes", nodes) {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("model.option", "OPTION_ERROR", error.to_string()),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        }
        if let Some(iterations) = limits.max_iterations {
            let Ok(iterations) = i32::try_from(iterations) else {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic(
                        "model.option",
                        "INVALID_ITERATION_LIMIT",
                        format!("max_iterations {iterations} exceeds HiGHS option range"),
                    ),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            };
            if let Err(error) = native.try_set_option("simplex_iteration_limit", iterations) {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("model.option", "OPTION_ERROR", error.to_string()),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        }
        if let Some(duration) = limits.max_wall_time {
            let seconds = duration.as_secs_f64();
            if let Err(error) = native.try_set_option("time_limit", seconds) {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("model.option", "OPTION_ERROR", error.to_string()),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        }

        // Add columns first so all subsequent row terms can use the native
        // column handles. Bounds make every variable an explicit binary.
        let mut columns = Vec::with_capacity(model.variables.len());
        for (index, variable) in model.variables.iter().enumerate() {
            let objective = model
                .objective
                .terms
                .iter()
                .filter(|term| term.variable == index)
                .map(|term| term.coefficient as f64)
                .sum::<f64>();
            // HiGHS models are minimization models by default. Negating the
            // coefficients preserves a future maximize request without
            // calling the wrapper's assert-based `set_sense` convenience API.
            let objective = match model.objective.sense {
                ObjectiveSense::Minimize => objective,
                ObjectiveSense::Maximize => -objective,
            };
            let Ok(column) = native.try_add_column_with_integrality_kind(
                objective,
                0.0..=1.0,
                std::iter::empty::<(highs::Row, f64)>(),
                Integrality::Integer,
            ) else {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic(
                        "model.column",
                        "COLUMN_ERROR",
                        format!("failed to add variable {}", variable.name),
                    ),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            };
            columns.push(column);
        }

        // Add rows after columns. This lets us use only the fallible Model
        // APIs and avoids constructing private native handles ourselves.
        for row in &model.rows {
            let mut factors = Vec::with_capacity(row.terms.len());
            for term in &row.terms {
                let Some(&column) = columns.get(term.variable) else {
                    return BackendOutcome::BackendFailure {
                        diagnostics: diagnostic(
                            "model.row",
                            "INVALID_VARIABLE_INDEX",
                            format!("row {} references variable {}", row.name, term.variable),
                        ),
                        telemetry: telemetry(elapsed_telemetry(started)),
                    };
                };
                factors.push((column, term.coefficient as f64));
            }
            let result = match row.relation {
                Relation::LessEqual => native.try_add_row(..=row.rhs as f64, factors),
                Relation::Equal => native.try_add_row(row.rhs as f64..=row.rhs as f64, factors),
                Relation::GreaterEqual => native.try_add_row(row.rhs as f64.., factors),
            };
            if let Err(error) = result {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic(
                        "model.row",
                        "ROW_ERROR",
                        format!("{}: {error:?}", row.name),
                    ),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        }

        let solved = match native.try_solve() {
            Ok(solved) => solved,
            Err(status) => {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("solve", "SOLVE_ERROR", format!("{status:?}")),
                    telemetry: telemetry(elapsed_telemetry(started)),
                };
            }
        };
        let mut solver_telemetry = elapsed_telemetry(started);
        // `mip_node_count` and `mip_total_lp_iterations` require HiGHS'
        // int64 info API, which highs 2.4.0 does not expose safely.  Keep
        // nodes explicitly unavailable instead of silently reporting zero.
        solver_telemetry.iterations = info_u64(&solved, c"simplex_iteration_count");

        let status = match catch_unwind(AssertUnwindSafe(|| solved.status())) {
            Ok(status) => status,
            Err(_) => {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic(
                        "solve.status",
                        "STATUS_BINDING_ERROR",
                        "HiGHS returned an unrecognized model status".into(),
                    ),
                    telemetry: solver_telemetry,
                };
            }
        };
        match classify_status(status, None) {
            SolveClass::Infeasible => {
                return BackendOutcome::Infeasible {
                    diagnostics: diagnostic("solve", "INFEASIBLE", format!("{status:?}")),
                    telemetry: solver_telemetry,
                };
            }
            SolveClass::Limit => {
                return BackendOutcome::Limit {
                    diagnostics: diagnostic("solve", "LIMIT", format!("{status:?}")),
                    telemetry: solver_telemetry,
                };
            }
            SolveClass::BackendFailure if status != HighsModelStatus::Optimal => {
                return BackendOutcome::BackendFailure {
                    diagnostics: diagnostic("solve", "MODEL_STATUS_ERROR", format!("{status:?}")),
                    telemetry: solver_telemetry,
                };
            }
            SolveClass::Solved | SolveClass::BackendFailure => {}
        }

        let solution_status =
            match catch_unwind(AssertUnwindSafe(|| solved.primal_solution_status())) {
                Ok(status) => status,
                Err(_) => {
                    return BackendOutcome::BackendFailure {
                        diagnostics: diagnostic(
                            "solve.solution_status",
                            "STATUS_BINDING_ERROR",
                            "HiGHS returned an unrecognized solution status".into(),
                        ),
                        telemetry: solver_telemetry,
                    };
                }
            };
        match classify_status(status, Some(solution_status)) {
            SolveClass::Solved => {
                let assignment = solved.get_solution().columns().to_vec();
                if assignment.len() != model.variables.len()
                    || assignment.iter().any(|value| !value.is_finite())
                {
                    BackendOutcome::BackendFailure {
                        diagnostics: diagnostic(
                            "solve.solution",
                            "MALFORMED_SOLUTION",
                            format!("expected {} finite values", model.variables.len()),
                        ),
                        telemetry: solver_telemetry,
                    }
                } else {
                    BackendOutcome::Solved {
                        assignment: crate::BinaryAssignment {
                            selected: assignment,
                        },
                        telemetry: solver_telemetry,
                    }
                }
            }
            SolveClass::Infeasible => BackendOutcome::Infeasible {
                diagnostics: diagnostic(
                    "solve.solution_status",
                    "INFEASIBLE",
                    format!("model {status:?}, solution {solution_status:?}"),
                ),
                telemetry: solver_telemetry,
            },
            SolveClass::Limit | SolveClass::BackendFailure => BackendOutcome::BackendFailure {
                diagnostics: diagnostic(
                    "solve.solution_status",
                    "NO_SOLUTION",
                    format!("model {status:?}, solution {solution_status:?}"),
                ),
                telemetry: solver_telemetry,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolveClass {
    Solved,
    Infeasible,
    Limit,
    BackendFailure,
}

/// Pure status mapping keeps the closed failure policy testable even when a
/// particular native HiGHS build cannot deterministically force every limit.
fn classify_status(model: HighsModelStatus, solution: Option<HighsSolutionStatus>) -> SolveClass {
    match model {
        HighsModelStatus::Infeasible => SolveClass::Infeasible,
        HighsModelStatus::ReachedTimeLimit
        | HighsModelStatus::ReachedIterationLimit
        | HighsModelStatus::ReachedSolutionLimit
        | HighsModelStatus::ReachedInterrupt
        | HighsModelStatus::ReachedMemoryLimit
        | HighsModelStatus::ObjectiveBound
        | HighsModelStatus::ObjectiveTarget => SolveClass::Limit,
        HighsModelStatus::Optimal => match solution {
            Some(HighsSolutionStatus::Feasible) => SolveClass::Solved,
            Some(HighsSolutionStatus::Infeasible) => SolveClass::Infeasible,
            Some(HighsSolutionStatus::None) | None => SolveClass::BackendFailure,
        },
        _ => SolveClass::BackendFailure,
    }
}

enum OptionValue<'a> {
    Bool(bool),
    Int(i32),
    Text(&'a str),
}

fn set_option(model: &mut Model, name: &str, value: OptionValue<'_>) -> Result<(), String> {
    match value {
        OptionValue::Bool(value) => model
            .try_set_option(name, value)
            .map_err(|error| error.to_string()),
        OptionValue::Int(value) => model
            .try_set_option(name, value)
            .map_err(|error| error.to_string()),
        OptionValue::Text(value) => model
            .try_set_option(name, value)
            .map_err(|error| error.to_string()),
    }
}

fn info_u64(model: &highs::SolvedModel, name: &std::ffi::CStr) -> Option<u64> {
    model
        .int_info_value(name)
        .ok()
        .and_then(|value| u64::try_from(value).ok())
}

/// HiGHS' C API accepts signed 32-bit dimensions and indices on the current
/// supported target.  Reject oversized models before creating a native model;
/// this keeps conversion failures typed and prevents wrapper panics from
/// leaking through the backend boundary.
fn validate_native_dimensions(model: &BinaryLinearModel) -> Option<BackendDiagnostics> {
    const MAX: usize = i32::MAX as usize;
    if model.variables.len() > MAX {
        return Some(diagnostic(
            "model.validate",
            "VARIABLE_COUNT_OVERFLOW",
            format!(
                "{} variables exceed native i32 range",
                model.variables.len()
            ),
        ));
    }
    if model.rows.len() > MAX {
        return Some(diagnostic(
            "model.validate",
            "ROW_COUNT_OVERFLOW",
            format!("{} rows exceed native i32 range", model.rows.len()),
        ));
    }
    if model.objective.terms.len() > MAX {
        return Some(diagnostic(
            "model.validate",
            "OBJECTIVE_TERM_COUNT_OVERFLOW",
            format!(
                "{} objective terms exceed native i32 range",
                model.objective.terms.len()
            ),
        ));
    }
    let mut nonzeros = 0usize;
    for row in &model.rows {
        if row.terms.len() > MAX {
            return Some(diagnostic(
                "model.validate",
                "ROW_NONZERO_COUNT_OVERFLOW",
                format!("row {} exceeds native i32 nonzero range", row.name),
            ));
        }
        let Some(next_nonzeros) = nonzeros.checked_add(row.terms.len()) else {
            return Some(diagnostic(
                "model.validate",
                "NONZERO_COUNT_OVERFLOW",
                "nonzero count overflows host usize".into(),
            ));
        };
        nonzeros = next_nonzeros;
        for term in &row.terms {
            if term.variable > MAX {
                return Some(diagnostic(
                    "model.validate",
                    "VARIABLE_INDEX_OVERFLOW",
                    format!("variable index {} exceeds native i32 range", term.variable),
                ));
            }
            if term.variable >= model.variables.len() {
                return Some(diagnostic(
                    "model.validate",
                    "INVALID_VARIABLE_INDEX",
                    format!("model references variable {}", term.variable),
                ));
            }
        }
    }
    for term in &model.objective.terms {
        if term.variable > MAX {
            return Some(diagnostic(
                "model.validate",
                "VARIABLE_INDEX_OVERFLOW",
                format!("variable index {} exceeds native i32 range", term.variable),
            ));
        }
        if term.variable >= model.variables.len() {
            return Some(diagnostic(
                "model.validate",
                "INVALID_VARIABLE_INDEX",
                format!("model references variable {}", term.variable),
            ));
        }
    }
    if nonzeros > MAX {
        return Some(diagnostic(
            "model.validate",
            "NONZERO_COUNT_OVERFLOW",
            format!("{nonzeros} nonzeros exceed native i32 range"),
        ));
    }
    None
}

fn elapsed_telemetry(started: Instant) -> BackendTelemetry {
    BackendTelemetry {
        wall_time_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
        ..BackendTelemetry::default()
    }
}

fn diagnostic(operation: &str, code: &str, message: String) -> BackendDiagnostics {
    BackendDiagnostics {
        operation: operation.into(),
        code: code.into(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BinaryVariable, CANONICAL_SLOTS, GearCandidate, GearChoice, KernelOutcome, Layer1Request,
        LinearRow, LinearTerm, ModelFingerprint, Objective, RESISTANCES, Resistance, SetTier,
        VecEventSink, WeaponKind, solve_layer1,
    };
    use gd_model::items::Slot;
    use std::collections::BTreeMap;

    fn tiny_model(floor: i64) -> BinaryLinearModel {
        BinaryLinearModel {
            variables: vec![
                BinaryVariable { name: "x/0".into() },
                BinaryVariable { name: "x/1".into() },
            ],
            rows: vec![
                LinearRow {
                    name: "exactly_one".into(),
                    terms: vec![
                        LinearTerm {
                            variable: 0,
                            coefficient: 1,
                        },
                        LinearTerm {
                            variable: 1,
                            coefficient: 1,
                        },
                    ],
                    relation: Relation::Equal,
                    rhs: 1,
                },
                LinearRow {
                    name: "resistance".into(),
                    terms: vec![LinearTerm {
                        variable: 1,
                        coefficient: 100,
                    }],
                    relation: Relation::GreaterEqual,
                    rhs: floor,
                },
            ],
            objective: Objective {
                sense: ObjectiveSense::Minimize,
                terms: vec![LinearTerm {
                    variable: 1,
                    coefficient: 1,
                }],
            },
            fingerprint: ModelFingerprint([0; 32]),
        }
    }

    fn solve_direct(model: &BinaryLinearModel) -> BackendOutcome {
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        backend.solve(model, SolveLimits::default(), &mut sink)
    }

    fn solve_with_limits(model: &BinaryLinearModel, limits: SolveLimits) -> BackendOutcome {
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        backend.solve(model, limits, &mut sink)
    }

    #[test]
    fn tiny_feasible_mip_extracts_binary_assignment() {
        let BackendOutcome::Solved {
            assignment,
            telemetry,
        } = solve_direct(&tiny_model(50))
        else {
            panic!("tiny model must solve")
        };
        assert_eq!(assignment.selected, vec![0.0, 1.0]);
        // The wrapper exposes simplex iteration count, while MIP node count
        // requires an unavailable int64 accessor.  Both states are explicit.
        assert!(telemetry.nodes.is_none());
        assert!(telemetry.iterations.is_some());
    }

    #[test]
    fn tiny_infeasible_mip_is_typed() {
        let outcome = solve_direct(&tiny_model(101));
        assert!(matches!(outcome, BackendOutcome::Infeasible { .. }));
    }

    #[test]
    fn invalid_model_returns_backend_failure_without_panic() {
        let mut model = tiny_model(0);
        model.rows[0].terms[0].variable = 99;
        let outcome = solve_direct(&model);
        let BackendOutcome::BackendFailure { diagnostics, .. } = outcome else {
            panic!("invalid model must fail closed")
        };
        assert_eq!(diagnostics.code, "INVALID_VARIABLE_INDEX");
    }

    #[test]
    fn invalid_option_range_returns_backend_failure_without_panic() {
        let outcome = solve_with_limits(
            &tiny_model(0),
            SolveLimits {
                max_nodes: Some(u64::MAX),
                ..Default::default()
            },
        );
        let BackendOutcome::BackendFailure { diagnostics, .. } = outcome else {
            panic!("invalid option range must fail closed")
        };
        assert_eq!(diagnostics.code, "INVALID_NODE_LIMIT");
    }

    #[test]
    fn repeated_solves_are_deterministic() {
        let model = tiny_model(50);
        assert_eq!(model.fingerprint, tiny_model(50).fingerprint);
        let first = solve_direct(&model);
        let second = solve_direct(&model);
        let (
            BackendOutcome::Solved { assignment: a, .. },
            BackendOutcome::Solved { assignment: b, .. },
        ) = (first, second)
        else {
            panic!("repeated tiny models must solve")
        };
        assert_eq!(a, b);
    }

    #[test]
    fn exact_set_tier_relaxes_dual_wield_pair() {
        let mut domains = BTreeMap::new();
        for &slot in CANONICAL_SLOTS {
            let candidate = if slot == Slot::MainHand {
                GearCandidate {
                    id: "main".into(),
                    slot,
                    resistances: [0; 9],
                    set_memberships: Vec::new(),
                    set: None,
                    weapon_kind: Some(WeaponKind::Melee),
                    two_handed: false,
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                }
            } else if slot == Slot::OffHand {
                GearCandidate {
                    id: "off".into(),
                    slot,
                    resistances: [0; 9],
                    set_memberships: Vec::new(),
                    set: None,
                    weapon_kind: Some(WeaponKind::Melee),
                    two_handed: false,
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                }
            } else {
                GearCandidate {
                    id: format!("set-{}", slot.name()),
                    slot,
                    resistances: [0; 9],
                    set_memberships: vec!["set".into()],
                    set: Some("set".into()),
                    weapon_kind: None,
                    two_handed: false,
                    dual_wield_melee: false,
                    dual_wield_ranged: false,
                }
            };
            domains.insert(slot, vec![candidate]);
        }
        let mut tiers = Vec::new();
        for pieces in 1..=12 {
            tiers.push(SetTier {
                pieces,
                resistances: [0; 9],
                dual_wield_melee: pieces >= 2,
                dual_wield_ranged: false,
            });
        }
        let request = Layer1Request {
            domains,
            fixed: BTreeMap::from([(Slot::OffHand, String::from("off"))]),
            resistance_floors: [0; 9],
            set_tiers: BTreeMap::from([(String::from("set"), tiers)]),
            ..Default::default()
        };
        let mut backend = HighsBackend::new();
        let mut sink = VecEventSink::default();
        let outcome = solve_layer1(&request, &mut backend, SolveLimits::default(), &mut sink)
            .expect("fixture request is valid");
        let KernelOutcome::Solved { assignment, .. } = outcome else {
            panic!("set tier should make dual wield fixture feasible")
        };
        assert_eq!(
            assignment.choices[&Slot::MainHand],
            GearChoice::Item("main".into())
        );
        assert_eq!(
            assignment.choices[&Slot::OffHand],
            GearChoice::Item("off".into())
        );
    }

    #[test]
    fn backend_option_errors_are_typed() {
        let mut model = Model::try_new(ColProblem::new()).expect("native model creation");
        let error = model.try_set_option("gdmm_invalid_option", true);
        assert!(error.is_err());
    }

    #[test]
    fn all_resistance_dimensions_remain_explicit() {
        assert_eq!(RESISTANCES.len(), 9);
        assert_eq!(Resistance::Vitality as usize, 7);
    }

    #[test]
    fn status_mapping_is_closed_and_typed() {
        assert_eq!(
            classify_status(
                HighsModelStatus::Optimal,
                Some(HighsSolutionStatus::Feasible)
            ),
            SolveClass::Solved
        );
        assert_eq!(
            classify_status(HighsModelStatus::Optimal, Some(HighsSolutionStatus::None)),
            SolveClass::BackendFailure
        );
        assert_eq!(
            classify_status(HighsModelStatus::Infeasible, None),
            SolveClass::Infeasible
        );
        for status in [
            HighsModelStatus::ReachedTimeLimit,
            HighsModelStatus::ReachedIterationLimit,
            HighsModelStatus::ReachedSolutionLimit,
            HighsModelStatus::ReachedInterrupt,
            HighsModelStatus::ReachedMemoryLimit,
        ] {
            assert_eq!(classify_status(status, None), SolveClass::Limit);
        }
        assert_eq!(
            classify_status(HighsModelStatus::ModelError, None),
            SolveClass::BackendFailure
        );
    }
}
