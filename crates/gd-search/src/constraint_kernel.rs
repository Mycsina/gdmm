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
    KernelOutcome, KernelTelemetry, Layer1Request, RESISTANCES, Resistance, ResourceVector,
    SetTier, SolveLimits, WeaponKind,
};
use gd_evaluator::build::{Evaluator, fold_build_base};
use gd_evaluator::quality::{BuildConstraints, ConstraintReport};
use gd_model::build_policy::{CompiledBuildPolicy, CompiledSlotBase};
use gd_model::build_spec::Build;
use gd_model::charsheet::{self, CharConfig};
use gd_model::damage;
use gd_model::items::{self, Item, ItemDb, SetRecord, Slot};
use gd_model::validation::{BuildValidator, BuildViolation};

/// Candidate input for one canonical slot.  `Paths` is the normal production
/// form. `Owned` exists for callers which already built an authoritative
/// projection (for example a deterministic fixture); it still carries the
/// canonical item identity and is not interpreted as a quality score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layer1Candidates {
    Paths(Vec<String>),
    Owned(Vec<GearCandidate>),
}

/// All context needed to solve and validate one Layer-1 request.
pub struct Layer1ServiceRequest<'a> {
    pub template: Build,
    pub candidates: BTreeMap<Slot, Layer1Candidates>,
    /// Base decisions fixed by the caller (for repair, usually the slots not
    /// selected for destruction). Policy pins are merged with these and a
    /// conflicting pin is rejected before solver work begins.
    pub fixed: BTreeMap<Slot, String>,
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
pub enum AddonDisposition {
    PreservedFrozen,
    ClearedFree,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranslationDisposition {
    pub slots: BTreeMap<Slot, AddonDisposition>,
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
        message: String,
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
        message: String,
        telemetry: KernelTelemetry,
    },
    AuthoritativeRejection {
        gates: AuthoritativeGates,
        build: Build,
        translation: TranslationDisposition,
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
            Err(error) => return Layer1Outcome::InvalidRequest { message: error },
        };
        let mut sink = gd_constraints::VecEventSink::default();
        let solved = match gd_constraints::solve_layer1(
            &model_request,
            &mut self.backend,
            request.limits,
            &mut sink,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return Layer1Outcome::InvalidRequest {
                    message: error.to_string(),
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
                let (build, disposition) = match translate_build(request, &assignment) {
                    Ok(value) => value,
                    Err(message) => {
                        return Layer1Outcome::TranslationFailure { message, telemetry };
                    }
                };
                let (gates, report) = authoritative_gates(request, &model_request, &build);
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

fn extract_request(request: &Layer1ServiceRequest<'_>) -> Result<Layer1Request, String> {
    let mut domains = BTreeMap::new();
    for &slot in CANONICAL_SLOTS {
        let Some(input) = request.candidates.get(&slot) else {
            return Err(format!("missing candidate domain for {}", slot.name()));
        };
        let candidates = match input {
            Layer1Candidates::Paths(paths) => paths
                .iter()
                .map(|path| {
                    authoritative_candidate(
                        request.evaluator.items,
                        request.evaluator.vocab,
                        slot,
                        path,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
            Layer1Candidates::Owned(candidates) => candidates
                .iter()
                .map(|candidate| {
                    if candidate.slot != slot {
                        Err(format!(
                            "candidate {} is not in {}",
                            candidate.id,
                            slot.name()
                        ))
                    } else {
                        Ok(candidate.clone())
                    }
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        if candidates.is_empty() {
            return Err(format!("empty candidate domain for {}", slot.name()));
        }
        domains.insert(slot, candidates);
    }

    let mut fixed = BTreeMap::new();
    let mut forbidden = BTreeSet::new();
    if let Some(policy) = request.policy {
        for (&slot, state) in &policy.gear.base {
            match state {
                CompiledSlotBase::Free => {}
                CompiledSlotBase::Frozen(path) => {
                    let Some(path) = path else {
                        return Err(format!("policy requires an item in {}", slot.name()));
                    };
                    fixed.insert(slot, path.clone());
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
            return Err(format!(
                "fixed decision for {} conflicts with compiled policy",
                slot.name()
            ));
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
    let mut resistance_floors = [0_i64; 9];
    let adjustment = request.constraints.difficulty.resistance_adjustment();
    for (index, &resistance) in RESISTANCES.iter().enumerate() {
        let damage_type = resistance_damage_type(resistance);
        let floor = request.constraints.min_resists[damage_type as usize];
        resistance_floors[index] =
            ((floor - adjustment[damage_type as usize]) * 1000.0).round() as i64;
    }
    let set_tiers = extract_set_tiers(request.evaluator.sets, request.evaluator.vocab, &domains);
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
        forbidden,
        baseline,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    )
}

fn model_request_for(
    domains: BTreeMap<Slot, Vec<GearCandidate>>,
    fixed: BTreeMap<Slot, String>,
    forbidden: BTreeSet<String>,
    baseline: BTreeMap<Slot, String>,
    max_base_changes: Option<u32>,
    base_resistances: ResourceVector,
    resistance_floors: ResourceVector,
    set_tiers: BTreeMap<String, Vec<SetTier>>,
) -> Result<Layer1Request, String> {
    Ok(Layer1Request {
        domains,
        fixed,
        forbidden,
        baseline,
        max_base_changes,
        base_resistances,
        resistance_floors,
        set_tiers,
    })
}

fn authoritative_candidate(
    items: &ItemDb,
    vocab: &gd_model::vocab::StatVocab,
    slot: Slot,
    path: &str,
) -> Result<GearCandidate, String> {
    let item = find_item(items, path).ok_or_else(|| format!("unknown item path {path}"))?;
    if !items::item_fills_slot(item, slot) {
        return Err(format!("item {path} cannot fill {}", slot.name()));
    }
    if !items.is_player_usable(&item.path) {
        return Err(format!("item {path} is not player-usable"));
    }
    let mut resistances = [0_i64; 9];
    add_item_resistances(&mut resistances, &item.stats, vocab);
    let weapon_kind = items::one_hand_weapon_kind(item).map(|kind| match kind {
        items::OneHandWeaponKind::Melee => WeaponKind::Melee,
        items::OneHandWeaponKind::Ranged => WeaponKind::Ranged,
    });
    Ok(GearCandidate {
        id: item.path.clone(),
        slot,
        resistances,
        set: item.set.clone(),
        weapon_kind,
        two_handed: item.two_hand,
        dual_wield_melee: item.dual_wield_melee,
        dual_wield_ranged: item.dual_wield_ranged,
    })
}

fn extract_set_tiers(
    sets: &std::collections::HashMap<String, SetRecord>,
    vocab: &gd_model::vocab::StatVocab,
    domains: &BTreeMap<Slot, Vec<GearCandidate>>,
) -> BTreeMap<String, Vec<SetTier>> {
    let used: BTreeSet<String> = domains
        .values()
        .flat_map(|domain| domain.iter().filter_map(|candidate| candidate.set.clone()))
        .collect();
    used.into_iter()
        .filter_map(|path| {
            let record = sets.get(&path)?;
            let tiers = record
                .stats
                .iter()
                .enumerate()
                .map(|(index, stats)| {
                    let mut resistances = [0_i64; 9];
                    add_raw_resistances(&mut resistances, stats, vocab);
                    SetTier {
                        pieces: (index + 1) as u16,
                        resistances,
                        dual_wield_melee: record
                            .dual_wield_melee
                            .get(index)
                            .copied()
                            .unwrap_or(false),
                        dual_wield_ranged: record
                            .dual_wield_ranged
                            .get(index)
                            .copied()
                            .unwrap_or(false),
                    }
                })
                .collect::<Vec<_>>();
            Some((path, tiers))
        })
        .collect()
}

fn add_item_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) {
    add_raw_resistances(output, stats, vocab);
}

fn add_raw_resistances(
    output: &mut ResourceVector,
    stats: &[(u16, f32)],
    vocab: &gd_model::vocab::StatVocab,
) {
    for &(index, value) in stats {
        add_resistance_stat(output, vocab.name(index), value);
    }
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
) -> Result<(Build, TranslationDisposition), String> {
    let mut build = request.template.clone();
    let mut disposition = TranslationDisposition::default();
    for &slot in CANONICAL_SLOTS {
        let Some(path) = assignment.choices.get(&slot) else {
            return Err(format!("assignment omitted {}", slot.name()));
        };
        let frozen = request
            .policy
            .and_then(|policy| policy.gear.base.get(&slot))
            .is_some_and(|state| matches!(state, CompiledSlotBase::Frozen(_)));
        build.gear.items.insert(slot, path.clone());
        if frozen {
            disposition
                .slots
                .insert(slot, AddonDisposition::PreservedFrozen);
        } else {
            build.gear.prefix.remove(&slot);
            build.gear.suffix.remove(&slot);
            build.gear.augment.remove(&slot);
            build.gear.component.remove(&slot);
            disposition
                .slots
                .insert(slot, AddonDisposition::ClearedFree);
        }
    }
    Ok((build, disposition))
}

fn authoritative_gates(
    request: &Layer1ServiceRequest<'_>,
    model_request: &Layer1Request,
    build: &Build,
) -> (AuthoritativeGates, Option<ConstraintReport>) {
    let mut gates = AuthoritativeGates {
        complete: CANONICAL_SLOTS
            .iter()
            .all(|slot| build.gear.items.contains_key(slot)),
        ..AuthoritativeGates::default()
    };
    if !gates.complete {
        gates.violations.push("missing required gear slot".into());
        return (gates, None);
    }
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
    if !gates.policy {
        gates
            .violations
            .push("compiled build policy rejected build".into());
    }

    let mut base = vec![0.0; request.evaluator.vocab.len()];
    charsheet::fold_character(&mut base, request.evaluator.vocab, request.character);
    request.evaluator.fold_skills(&mut base, &mut [], build);
    request.evaluator.fold_devotions(&mut base, &mut [], build);
    gates.requirements = build.gear.items.iter().all(|(_, path)| {
        find_item(request.evaluator.items, path).is_some_and(|item| {
            crate::search::item_requirements_met(
                item,
                &base,
                request.evaluator.vocab,
                request.character.level,
            )
        })
    });
    if !gates.requirements {
        gates
            .violations
            .push("authoritative item requirements rejected build".into());
    }

    let result = request.evaluator.evaluate_target(
        build,
        build.main_skill.as_deref(),
        &gd_model::damage::TargetProfile::default(),
        request.character,
    );
    let report = request.constraints.evaluate(&result);
    gates.constraint_report = report.feasible;
    if !gates.constraint_report {
        gates
            .violations
            .push("authoritative constraint report rejected build".into());
    }
    gates.set_parity = set_parity(request, model_request, build);
    if !gates.set_parity {
        gates
            .violations
            .push("set-tier projection differs from evaluator fold".into());
    }
    (gates, Some(report))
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
        if let Some(item) = find_item(request.evaluator.items, path)
            && let Some(set) = &item.set
        {
            *counts.entry(set.clone()).or_default() += 1;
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
