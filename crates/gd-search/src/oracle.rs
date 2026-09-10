//! The joint attributes+gear repair oracle.
//!
//! The failure measurement (see the failure table in the report)
//! shows exactly one demonstrated bottleneck: the `requirements` repair
//! class on the `restricted-r8-requirements` instance, whose 0.69% gap
//! persists in ALNS mode (12/12 seeds). The failure mechanism ( R8
//! analysis, confirmed by direct probe): the attributes are DPS-tied on the
//! current gear — all six budget-2 distributions score identically, so the
//! exact attribute allocator deterministically returns the tie's first
//! distribution; the gear beam cannot equip the strength-required amulet at
//! those attributes; and no destroy+repair combination produces the
//! required intermediate state (attributes switched, gear not yet refit).
//! Closing R8 needs a joint attrs+gear move.
//!
//! **Tool decision**: the documented CP-SAT (ref [5]) is deliberately NOT
//! used. the documented contract itself notes that integer constraints cannot represent
//! the exact nonlinear DPS model, and its integration rule makes the oracle
//! result a candidate that the exact evaluator re-scores — so a linear
//! surrogate would add approximation with zero fidelity. The demonstrated
//! joint space is tiny (R8: 6 distributions x 20 candidates = 120 exact
//! evaluations), so the smallest exact solver that closes the gap is a
//! hand-rolled enumeration over the joint attrs x slot space: exact (the
//! candidate's own fully folded base and the evaluator's exact rank decide,
//! identically to the exhaustive solver), zero new dependencies, and
//! cheaper than any solver setup.
//!
//! The oracle implements the documented "multi-slot joint gear repair"
//! (SYSTEM.md §7): for every slot whose candidate pool holds an item whose
//! requirements the incumbent cannot meet, enumerate attribute
//! distributions x that slot's candidates jointly, check each candidate's
//! gear requirements against its own folded base (the exhaustive solver's
//! legality rule), and keep the exact-rank winner. On small budgets the
//! distribution set is the full enumeration (exact); on the level-100
//! budget (109 points -> 6105 distributions) it is restricted to the
//! minimal distributions that satisfy each interesting item's requirements
//! (the frontier — a documented bound, since the full 6105 x pool product
//! is not an inner-loop cost). The exact attribute allocator then refines
//! the distribution on the new gear, so the joint move is exact at the
//! point of coupling: the oracle breaks the deadlock, `attributes_exact`
//! fine-tunes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::allocator::{EvalScratch, gear_requirements_met, rank_candidate};
use crate::search::{Baseline, Objective, Pools, RankKey};
use gd_evaluator::build::{Build, Evaluator};
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet;
use gd_model::damage::TargetProfile;
use gd_model::items::{SLOTS, Slot, slot_index};

/// The production result of one oracle invocation. This is deliberately
/// separate from measurement: constructing it does not add evaluator
/// work, so callers that do not request telemetry keep the pre- search
/// cost and trajectory.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OracleProposalResult {
    /// The cheap detector found at least one requirements-trap item.
    pub triggered: bool,
    /// The oracle installed a strictly better proposal into its candidate.
    pub proposed: bool,
    /// The exact rank before the first joint scan, when triggered.
    pub rank_before: Option<RankKey>,
    /// The exact rank of the last installed joint proposal.
    pub rank_after: Option<RankKey>,
    /// The level-100 bounded frontier, rather than the full attribute
    /// simplex, supplied the proposal's attribute distribution.
    pub used_leftover_sample: bool,
    /// Whether the bounded joint scan completed or stopped at its opt-in
    /// shared work budget.  A limit is a typed outcome, not an empty
    /// proposal, so the controller can distinguish exhaustion from a scan
    /// that simply found no improving candidate.
    pub status: OracleProposalStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OracleProposalStatus {
    #[default]
    Completed,
    Limit,
}

impl OracleProposalResult {
    pub(crate) fn not_triggered() -> Self {
        Self::default()
    }

    /// Whether the oracle's own exact lexicographic rank improved. The ALNS
    /// loop separately decides whether to accept the proposal.
    pub fn rank_improved(self) -> bool {
        self.rank_before
            .zip(self.rank_after)
            .is_some_and(|(before, after)| after > before)
    }
}

/// one oracle invocation's measured facts, fed to
/// [`OracleTelemetry::record`] by the ALNS loop (telemetry only; the search
/// never consults them).
#[derive(Debug, Clone, Copy)]
pub(crate) struct OracleObservation {
    pub triggered: bool,
    /// The exact classification of the trigger: whether any trap item
    /// remains after folding sets, skills, and devotions.
    pub true_trap: bool,
    /// The oracle's proposal left no cheap requirements trap on the build.
    pub trap_closed: bool,
    /// The ALNS loop accepted the iteration's candidate.
    pub accepted: bool,
    /// The candidate's objective delta vs the incumbent (accepted or not).
    pub gain: f32,
    pub runtime: Duration,
    pub used_leftover_sample: bool,
    /// The frontier mode's agreement measurement: whether the exact
    /// attribute allocator's refinement on the oracle's own state picks the
    /// same distribution as the 3-variant leftover sample.
    pub leftover_agreed: Option<bool>,
}

/// the oracle-usefulness measurement block (documented scope item 1),
/// aggregated per instance by `AlnsStats::merge` across chains and seeds.
/// The agreed-rate fields measure how often the frontier's 3-variant
/// leftover placement matches the exact attribute allocator's refinement
/// (scope item 4); the measurement's own evaluations are tallied in
/// `measurement_runtime`, never in the search's `evals` counter.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OracleTelemetry {
    /// Oracle invocations (the `attrs_gear_joint` repair operator's uses).
    pub invocations: u64,
    /// Invocations where the cheap detector found a requirements trap.
    pub triggers: u64,
    /// Triggers whose trap survives the exact check (sets/skills/devotions
    /// folded).
    pub true_traps: u64,
    /// Triggers caused only by skill-/devotion-granted attributes.
    pub false_positive_traps: u64,
    /// Triggers whose invocation left the build trap-free.
    pub closed_traps: u64,
    /// Invocations whose candidate the ALNS loop accepted.
    pub accepted_proposals: u64,
    /// Sum of the objective deltas of the accepted proposals.
    pub objective_gain: f64,
    /// Wall time inside the oracle's joint scans.
    pub oracle_runtime: Duration,
    /// Total wall time of the search the block was collected over (the
    /// denominator of the runtime share).
    pub total_runtime: Duration,
    /// Installed proposals that used the frontier's 3-variant leftover
    /// placement.
    pub leftover_samples: u64,
    /// Of `leftover_samples`, how often the exact allocator's refinement
    /// picked the same distribution.
    pub leftover_agreements: u64,
    /// Wall time of the agree-rate measurement's exact-allocator runs.
    pub measurement_runtime: Duration,
}

impl OracleTelemetry {
    /// Fold one invocation's facts into the block (the ALNS loop's
    /// telemetry hook).
    pub(crate) fn record(&mut self, o: OracleObservation) {
        self.invocations += 1;
        if o.triggered {
            self.triggers += 1;
            if o.true_trap {
                self.true_traps += 1;
            } else {
                self.false_positive_traps += 1;
            }
        }
        if o.trap_closed {
            self.closed_traps += 1;
        }
        if o.accepted {
            self.accepted_proposals += 1;
            self.objective_gain += f64::from(o.gain);
        }
        self.oracle_runtime += o.runtime;
        if o.used_leftover_sample {
            self.leftover_samples += 1;
            if o.leftover_agreed == Some(true) {
                self.leftover_agreements += 1;
            }
        }
    }

    /// Sum another block's counters into this one (the cross-seed/cross-chain
    /// aggregation of the measurement run).
    pub fn merge(&mut self, other: &OracleTelemetry) {
        self.invocations += other.invocations;
        self.triggers += other.triggers;
        self.true_traps += other.true_traps;
        self.false_positive_traps += other.false_positive_traps;
        self.closed_traps += other.closed_traps;
        self.accepted_proposals += other.accepted_proposals;
        self.objective_gain += other.objective_gain;
        self.oracle_runtime += other.oracle_runtime;
        self.total_runtime += other.total_runtime;
        self.leftover_samples += other.leftover_samples;
        self.leftover_agreements += other.leftover_agreements;
        self.measurement_runtime += other.measurement_runtime;
    }

    /// The oracle's share of the search's wall time.
    pub fn runtime_share(&self) -> f64 {
        if self.total_runtime.is_zero() {
            return 0.0;
        }
        (self.oracle_runtime.as_secs_f64() / self.total_runtime.as_secs_f64()).min(1.0)
    }

    /// The rendered counter table plus the decision-table recommendation.
    pub fn render(&self) -> String {
        let share = self.runtime_share() * 100.0;
        let mut out = String::new();
        out.push_str(&format!(
            "oracle: {} invocations, {} triggers, {} true traps, {} false-positive traps, {} closed traps\n",
            self.invocations, self.triggers, self.true_traps, self.false_positive_traps, self.closed_traps
        ));
        out.push_str(&format!(
            "  accepted proposals: {} (objective gain {:.2}), oracle time {:.2}s / {:.2}s ({share:.1}%)\n",
            self.accepted_proposals,
            self.objective_gain,
            self.oracle_runtime.as_secs_f64(),
            self.total_runtime.as_secs_f64(),
        ));
        out.push_str(&format!(
            "  leftover placement: {}/{} agree with the exact allocator (measurement {:.2}s)\n",
            self.leftover_agreements,
            self.leftover_samples,
            self.measurement_runtime.as_secs_f64()
        ));
        out.push_str(&format!("  recommendation: {}\n", recommend(self).label()));
        out
    }
}

/// The go/no-go recommendation for widening the oracle (documented scope
/// item 2). A REPORT, never auto-tuning: the search behavior is unchanged
/// by any recommendation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OracleRecommendation {
    /// Many false triggers at little time cost: leave the oracle alone.
    LeaveAlone,
    /// Many false triggers at meaningful time cost: include skill/devotion
    /// attributes in trap detection.
    IncludeSkillDevotionAttributes,
    /// Rare useful closures: reduce invocation frequency.
    ReduceInvocation,
    /// Frequent high-value closures: widen the attribute frontier.
    WidenFrontier,
    /// No real-data closures across long runs: keep for correctness
    /// fixtures, heavily down-weight in production.
    DownWeight,
}

impl OracleRecommendation {
    pub fn label(self) -> &'static str {
        match self {
            OracleRecommendation::LeaveAlone => "leave the oracle alone",
            OracleRecommendation::IncludeSkillDevotionAttributes => {
                "include skill/devotion attributes in trap detection"
            }
            OracleRecommendation::ReduceInvocation => "reduce oracle invocation frequency",
            OracleRecommendation::WidenFrontier => "widen the attribute frontier",
            OracleRecommendation::DownWeight => {
                "keep for correctness fixtures, down-weight in production"
            }
        }
    }
}

/// A trigger count at or above which the false-positive rows of the
/// decision table apply ("many false triggers" needs evidence).
const RECOMMEND_MIN_TRIGGERS: u64 = 5;
/// The false-positive share at which triggers are classified as
/// over-reporting.
const RECOMMEND_FALSE_POSITIVE_RATE: f64 = 0.5;
/// The oracle's share of total wall time below which its cost is "little
/// time".
const RECOMMEND_LOW_TIME_SHARE: f64 = 0.05;
/// Invocations at or above which a closure-free record is a "long run with
/// no real-data closures".
const RECOMMEND_LONG_RUN_INVOCATIONS: u64 = 20;
/// The closure rate below which closures are "rare".
const RECOMMEND_RARE_CLOSURE_RATE: f64 = 0.2;
/// The closure rate at or above which closures are "frequent".
const RECOMMEND_FREQUENT_CLOSURE_RATE: f64 = 0.5;

/// The decision table (documented scope item 2), applied to the aggregated
/// counters. Row order: no evidence; false-trigger dominated (by time
/// share); closure-free long runs; rare closures; frequent high-value
/// closures; everything else is left alone.
pub fn recommend(t: &OracleTelemetry) -> OracleRecommendation {
    if t.triggers == 0 {
        return OracleRecommendation::LeaveAlone;
    }
    let fp_rate = t.false_positive_traps as f64 / t.triggers as f64;
    let closure_rate = t.closed_traps as f64 / t.triggers as f64;
    if t.triggers >= RECOMMEND_MIN_TRIGGERS && fp_rate >= RECOMMEND_FALSE_POSITIVE_RATE {
        return if t.runtime_share() < RECOMMEND_LOW_TIME_SHARE {
            OracleRecommendation::LeaveAlone
        } else {
            OracleRecommendation::IncludeSkillDevotionAttributes
        };
    }
    if t.triggers >= RECOMMEND_MIN_TRIGGERS
        && t.closed_traps == 0
        && t.invocations >= RECOMMEND_LONG_RUN_INVOCATIONS
    {
        return OracleRecommendation::DownWeight;
    }
    if t.closed_traps > 0 && closure_rate < RECOMMEND_RARE_CLOSURE_RATE {
        return OracleRecommendation::ReduceInvocation;
    }
    if closure_rate >= RECOMMEND_FREQUENT_CLOSURE_RATE
        && t.triggers >= RECOMMEND_MIN_TRIGGERS
        && t.accepted_proposals > 0
        && t.objective_gain / t.accepted_proposals as f64 > 0.0
    {
        return OracleRecommendation::WidenFrontier;
    }
    OracleRecommendation::LeaveAlone
}

/// Total evaluations one `repair` call may consume (a safety net; the
/// demonstrated R8 call costs 120).
const ORACLE_EVAL_CAP: u64 = 50_000;
/// Rounds of the joint ascent (each round scans every affected slot once
/// with the current build, so a multi-slot trap closes one slot per round).
const ORACLE_ROUNDS: usize = 4;
/// Attribute budgets at or below this level enumerate the FULL distribution
/// set (budget 20 -> 231 distributions; R8's budget of 2 -> 6). Larger
/// budgets use the requirements frontier (see the module docs).
const FULL_DIST_MAX_BUDGET: u32 = 20;
/// Character base attribute value before any points are spent (level 100).
const BASE_ATTRIBUTE: f32 = 50.0;
/// Stat gained per allocated attribute point.
const ATTRIBUTE_STAT_PER_POINT: f32 = 8.0;

/// The repair oracle: the joint attrs+gear exact enumeration. Standalone
/// (mirrors `AttributeAllocator`'s inputs), so the harness can drive it
/// directly.
pub struct JointAttrGearOracle<'a> {
    pub ev: &'a Evaluator<'a>,
    pub constraints: &'a BuildConstraints,
    pub objective: Objective,
    pub baseline: Baseline,
    pub target: TargetProfile,
    pub level: u32,
    /// Point budget override ( benchmark instances); `None` keeps the
    /// level-derived budget (109 at level 100).
    pub attribute_budget: Option<u32>,
    /// Optional cumulative evaluation cap supplied by the opt-in search
    /// controller. `None` preserves the standalone oracle budget.
    pub eval_limit: Option<u64>,
    /// Shared atomic work reservations used only by the opt-in composed
    /// search path. `None` preserves standalone oracle behavior.
    pub(crate) work_budget: Option<Arc<crate::search::JointWorkBudget>>,
}

impl<'a> JointAttrGearOracle<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ev: &'a Evaluator<'a>,
        constraints: &'a BuildConstraints,
        objective: Objective,
        baseline: Baseline,
        target: TargetProfile,
        level: u32,
        attribute_budget: Option<u32>,
    ) -> Self {
        Self {
            ev,
            constraints,
            objective,
            baseline,
            target,
            level,
            attribute_budget,
            eval_limit: None,
            work_budget: None,
        }
    }

    fn budget(&self) -> u32 {
        self.attribute_budget
            .unwrap_or_else(|| charsheet::attribute_points_total(self.level))
    }

    /// The joint attrs+gear repair: scans every slot whose pool holds an
    /// item the build cannot equip at its current attributes, jointly
    /// enumerating attribute distributions x candidate items (the gear
    /// beam's prefiltered candidates plus every requirement-bearing item the
    /// prefilter might have dropped), and applies the exact-rank winner
    /// whenever it strictly improves the build. Returns whether the build
    /// changed.
    pub fn repair(
        &self,
        build: &mut Build,
        pools: &Pools,
        prefiltered: &[Vec<u32>],
        evals: &mut u64,
        deadline: Instant,
    ) -> bool {
        self.propose(build, pools, prefiltered, evals, deadline)
            .proposed
    }

    /// Produce one structured oracle proposal. The search loop uses the
    /// rank and trigger fields for telemetry; the proposal installed in
    /// `build` is exactly the same one as [`Self::repair`] installs.
    pub fn propose(
        &self,
        build: &mut Build,
        pools: &Pools,
        prefiltered: &[Vec<u32>],
        evals: &mut u64,
        deadline: Instant,
    ) -> OracleProposalResult {
        let mut scratch = EvalScratch::new(self.ev.vocab.len());
        let mut changed = false;
        let mut result = OracleProposalResult::not_triggered();
        for _round in 0..ORACLE_ROUNDS {
            if Instant::now() >= deadline {
                break;
            }
            if self.eval_limit.is_some_and(|limit| *evals >= limit) {
                result.status = OracleProposalStatus::Limit;
                break;
            }
            let interesting =
                requirement_trap_items(self.ev, self.level, self.budget(), build, pools);
            if interesting.is_empty() {
                break;
            }
            result.triggered = true;
            let mut slots: Vec<Slot> = interesting.iter().map(|(s, _)| *s).collect();
            slots.sort_by_key(|s| slot_index(*s));
            slots.dedup();
            let dists = self.distributions(&interesting);
            if dists.is_empty() {
                break;
            }
            let mut used = 0u64;
            let cur_rank = match self.rank_candidate(build, &mut scratch, &mut used, evals) {
                Ok(rank) => rank,
                Err(status) => {
                    result.status = status;
                    break;
                }
            };
            if result.rank_before.is_none() {
                result.rank_before = Some(cur_rank);
            }
            let mut best: Option<(RankKey, [u16; 3], Slot, u32)> = None;
            'outer: for d in &dists {
                for slot in &slots {
                    let slot_idx = slot_index(*slot);
                    let mut seen: Vec<u32> = prefiltered[slot_idx].clone();
                    for &(s, id) in &interesting {
                        if s == *slot && !seen.contains(&id) {
                            seen.push(id);
                        }
                    }
                    for &item_id in &seen {
                        if used >= ORACLE_EVAL_CAP
                            || self.eval_limit.is_some_and(|limit| *evals >= limit)
                        {
                            result.status = OracleProposalStatus::Limit;
                            break 'outer;
                        }
                        if Instant::now() >= deadline {
                            break 'outer;
                        }
                        let item = &self.ev.items.items[item_id as usize];
                        // The current state cannot strictly beat itself.
                        if *d == build.attributes
                            && build.gear.items.get(slot).is_some_and(|p| p == &item.path)
                        {
                            continue;
                        }
                        let mut cand = build.clone();
                        cand.attributes = *d;
                        clear_slot(&mut cand, *slot);
                        cand.gear.items.insert(*slot, item.path.clone());
                        if !crate::search::loadout_legal(self.ev.items, &cand.gear.items) {
                            continue;
                        }
                        let r = match self.rank_candidate(&cand, &mut scratch, &mut used, evals) {
                            Ok(rank) => rank,
                            Err(status) => {
                                result.status = status;
                                break 'outer;
                            }
                        };
                        if best.as_ref().is_none_or(|(br, _, _, _)| r > *br) {
                            best = Some((r, *d, *slot, item_id));
                        }
                    }
                }
            }
            let Some((r, d, slot, item_id)) = best else {
                break;
            };
            if r <= cur_rank {
                break;
            }
            clear_slot(build, slot);
            build
                .gear
                .items
                .insert(slot, self.ev.items.items[item_id as usize].path.clone());
            build.attributes = d;
            changed = true;
            result.rank_after = Some(r);
        }
        result.proposed = changed;
        result.used_leftover_sample = changed && self.budget() > FULL_DIST_MAX_BUDGET;
        result
    }

    /// The attribute distributions the joint scan enumerates: the full set
    /// on small budgets, the requirements frontier otherwise.
    fn distributions(&self, interesting: &[(Slot, u32)]) -> Vec<[u16; 3]> {
        let budget = self.budget();
        if budget <= FULL_DIST_MAX_BUDGET {
            let mut out = Vec::with_capacity(16);
            for p in 0..=budget {
                for c in 0..=(budget - p) {
                    out.push([p as u16, c as u16, (budget - p - c) as u16]);
                }
            }
            return out;
        }
        let mut out: Vec<[u16; 3]> = Vec::new();
        for &(_, item_id) in interesting {
            let item = &self.ev.items.items[item_id as usize];
            let [_, str_req, dex_req, int_req] = item.reqs;
            let p = points_needed(str_req);
            let c = points_needed(dex_req);
            let s = points_needed(int_req);
            if u32::from(p) + u32::from(c) + u32::from(s) > budget {
                continue;
            }
            let leftover = budget - u32::from(p) - u32::from(c) - u32::from(s);
            for i in 0..3usize {
                let mut d = [p, c, s];
                d[i] += leftover as u16;
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
        out
    }

    /// Fold the candidate fully and rank it exactly; candidates whose own
    /// gear requirements fail against the folded base are skipped (the same
    /// legality the exhaustive solver applies).
    fn rank_candidate(
        &self,
        cand: &Build,
        scratch: &mut EvalScratch,
        used: &mut u64,
        evals: &mut u64,
    ) -> Result<RankKey, OracleProposalStatus> {
        if self.eval_limit.is_some_and(|limit| *evals >= limit) {
            return Err(OracleProposalStatus::Limit);
        }
        if let Some(budget) = &self.work_budget
            && !budget.reserve()
        {
            return Err(OracleProposalStatus::Limit);
        }
        // This path owns its scratch fold and score instead of going through
        // the evaluator cache's normal wrappers, so account for each stage
        // explicitly. The reservation above occurs before any work starts.
        self.ev.cache.record_allocator_probe();
        let cfg =
            charsheet::CharConfig::from_allocations(self.level, cand.attributes, cand.mastery);
        scratch.work.fill(0.0);
        self.ev.cache.record_fold_request();
        charsheet::fold_character(&mut scratch.work, self.ev.vocab, &cfg);
        self.ev.fold_gear(&mut scratch.work, &mut [], cand);
        self.ev.fold_sets(&mut scratch.work, &mut [], cand);
        let fold = self.ev.fold_skills_scoped(&mut scratch.work, &mut [], cand);
        self.ev.fold_devotions(&mut scratch.work, &mut [], cand);
        if !gear_requirements_met(self.ev, cand, &scratch.work, self.level) {
            return Ok((0, 0.0, 0.0, 0.0));
        }
        *used += 1;
        *evals += 1;
        Ok(rank_candidate(
            &self.objective,
            self.constraints,
            &self.baseline,
            &self.target,
            cand,
            &fold,
            scratch,
            self.ev,
        ))
    }
}

/// The requirements trap: the (slot, item) pairs of the candidate pools the
/// build cannot equip at its current attributes, where some attribute
/// distribution could equip them. The base is the character+gear fold
/// (skills/devotions can also grant attributes on real data, so the trap
/// can over-report there; the oracle's per-candidate checks are exact, so
/// an over-report only costs a wasted scan).
pub(crate) fn requirement_trap_items(
    ev: &Evaluator,
    level: u32,
    budget: u32,
    build: &Build,
    pools: &Pools,
) -> Vec<(Slot, u32)> {
    let mut base = vec![0.0; ev.vocab.len()];
    let cfg = charsheet::CharConfig::from_allocations(level, build.attributes, build.mastery);
    charsheet::fold_character(&mut base, ev.vocab, &cfg);
    ev.fold_gear(&mut base, &mut [], build);
    let mut out: Vec<(Slot, u32)> = Vec::new();
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        for &item_id in &pools.items[slot_idx] {
            let item = &ev.items.items[item_id as usize];
            if crate::search::item_requirements_met(item, &base, ev.vocab, level) {
                continue;
            }
            let [_, str_req, dex_req, int_req] = item.reqs;
            let attainable = str_req as f32
                <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32
                && dex_req as f32 <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32
                && int_req as f32 <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32;
            if attainable {
                out.push((*slot, item_id));
            }
        }
    }
    out
}

/// Exact trap check. Unlike [`requirement_trap_items`], this folds
/// sets, skills, and devotions before testing the current state, so a cheap
/// trigger caused only by skill-/devotion-granted attributes is classified
/// as a false positive. The attainable-item bound intentionally remains the
/// detector's bound; telemetry changes its classification, never which
/// production candidates the oracle considers.
pub(crate) fn exact_requirement_trap_items(
    ev: &Evaluator,
    level: u32,
    budget: u32,
    build: &Build,
    pools: &Pools,
) -> Vec<(Slot, u32)> {
    let mut base = vec![0.0; ev.vocab.len()];
    let cfg = charsheet::CharConfig::from_allocations(level, build.attributes, build.mastery);
    charsheet::fold_character(&mut base, ev.vocab, &cfg);
    ev.fold_gear(&mut base, &mut [], build);
    ev.fold_sets(&mut base, &mut [], build);
    ev.fold_skills_scoped(&mut base, &mut [], build);
    ev.fold_devotions(&mut base, &mut [], build);
    trap_items_from_base(ev, level, budget, pools, &base)
}

fn trap_items_from_base(
    ev: &Evaluator,
    level: u32,
    budget: u32,
    pools: &Pools,
    base: &[f32],
) -> Vec<(Slot, u32)> {
    let mut out: Vec<(Slot, u32)> = Vec::new();
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        for &item_id in &pools.items[slot_idx] {
            let item = &ev.items.items[item_id as usize];
            if crate::search::item_requirements_met(item, base, ev.vocab, level) {
                continue;
            }
            let [_, str_req, dex_req, int_req] = item.reqs;
            let attainable = str_req as f32
                <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32
                && dex_req as f32 <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32
                && int_req as f32 <= BASE_ATTRIBUTE + ATTRIBUTE_STAT_PER_POINT * budget as f32;
            if attainable {
                out.push((*slot, item_id));
            }
        }
    }
    out
}

/// Minimal attribute points needed to reach a requirement from the base 50.
fn points_needed(req: u32) -> u16 {
    if req <= BASE_ATTRIBUTE as u32 {
        return 0;
    }
    ((req as f32 - BASE_ATTRIBUTE) / ATTRIBUTE_STAT_PER_POINT).ceil() as u16
}

/// Remove one equipped slot's item, affixes, and addons (the swapped-in
/// item must not inherit the previous base's rolls).
fn clear_slot(build: &mut Build, slot: Slot) {
    build.gear.items.remove(&slot);
    build.gear.prefix.remove(&slot);
    build.gear.suffix.remove(&slot);
    build.gear.ascended.remove(&slot);
    build.gear.augment.remove(&slot);
    build.gear.component.remove(&slot);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::bench;
    use crate::search::{Objective, SearchEngine};

    /// The beam-stuck incumbent of the R8 analysis: attributes [0,0,2]
    /// (strength 50) and the no-requirement amulet, so the joint optimum
    /// (strength attributes + the req-64 amulet) is unreachable by any
    /// beam-only destroy+repair combination.
    fn stuck_r8_incumbent(r8: &bench::Instance) -> Build {
        let opt = bench::solve_exhaustive(r8, 8);
        let mut build = opt.build.clone();
        build.attributes = [0, 0, 2];
        build.gear.items.insert(Slot::Amulet, "req_7_2".to_string());
        build
    }

    fn oracle_on<'a>(
        ev: &'a Evaluator,
        inst: &'a bench::Instance,
        attribute_budget: u32,
    ) -> JointAttrGearOracle<'a> {
        JointAttrGearOracle::new(
            ev,
            &inst.constraints,
            Objective::Dps,
            crate::search::Baseline::default(),
            inst.target,
            inst.level,
            Some(attribute_budget),
        )
    }

    #[test]
    fn oracle_repairs_the_r8_incumbent_to_the_exhaustive_optimum() {
        let lib = bench::library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let items = &r8.synthetic.as_ref().expect("synthetic").items;
        let engine = SearchEngine::new(
            r8.evaluator(),
            r8.search_config(Duration::from_secs(10), 42, false),
        );
        let oracle = oracle_on(&engine.ev, r8, 2);
        let pools = engine.build_pools(items);
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|p| crate::search::slot_candidates(&engine, items, p))
            .collect();
        let mut build = stuck_r8_incumbent(r8);
        let mut evals = 0u64;
        let changed = oracle.repair(
            &mut build,
            &pools,
            &prefiltered,
            &mut evals,
            Instant::now() + Duration::from_secs(60),
        );
        assert!(changed, "the joint repair must move the stuck incumbent");
        assert_eq!(build.attributes, [2, 0, 0], "strength must be invested");
        assert_eq!(
            build.gear.items.get(&Slot::Amulet).map(String::as_str),
            Some("req_7_7"),
            "the strength-required amulet must be equipped"
        );
        // R8's joint space is 6 distributions x 20 candidates = 120 pairs;
        // the oracle evaluates the 69 legal ones (50 pairs fail the
        // candidate's own gear requirements at strength < 64, and the
        // current state itself is skipped).
        assert_eq!(evals, 69, "only legal joint candidates are evaluated");
        // The oracle result is a candidate, never a verdict: re-score it
        // through the exact evaluator and compare with the exhaustive
        // optimum.
        let opt = bench::solve_exhaustive(r8, 8);
        let cfg =
            charsheet::CharConfig::from_allocations(r8.level, build.attributes, build.mastery);
        let result = engine
            .ev
            .evaluate_target(&build, Some(&r8.main_skill), &r8.target, &cfg);
        assert!(
            (result.dps_total() - opt.score).abs() < 1e-3,
            "oracle candidate scores {:.4}, exhaustive optimum {:.4}",
            result.dps_total(),
            opt.score
        );
    }

    #[test]
    fn opt_in_oracle_work_is_categorized_and_atomic_cap_is_exact() {
        let lib = bench::library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let items = &r8.synthetic.as_ref().expect("synthetic").items;
        let engine = SearchEngine::new(
            r8.evaluator(),
            r8.search_config(Duration::from_secs(10), 42, false),
        );
        let mut oracle = oracle_on(&engine.ev, r8, 2);
        oracle.work_budget = Some(Arc::new(crate::search::JointWorkBudget::new(2, 2)));
        let pools = engine.build_pools(items);
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|p| crate::search::slot_candidates(&engine, items, p))
            .collect();
        engine.ev.cache.enable_work_meter();
        engine
            .ev
            .cache
            .reset_work_meter()
            .expect("reset work meter");
        let mut build = stuck_r8_incumbent(r8);
        let mut evals = 0u64;
        let result = oracle.propose(
            &mut build,
            &pools,
            &prefiltered,
            &mut evals,
            Instant::now() + Duration::from_secs(60),
        );
        assert_eq!(result.status, OracleProposalStatus::Limit);
        assert!(result.triggered);
        let work = engine.ev.cache.work_snapshot();
        assert!(work.allocator_probes > 0);
        assert_eq!(work.allocator_probes, work.fold_requests);
        assert!(work.fast_evaluator_requests > 0);
        assert!(work.fast_evaluator_requests <= work.allocator_probes);
        assert!(work.score_requests > 0);
        assert_eq!(work.score_requests, work.fast_evaluator_requests);
        assert!(work.allocator_probes <= 2);
        assert!(work.fast_evaluator_requests <= 2);
        assert!(work.fold_requests <= 2);
        assert!(work.score_requests <= 2);
        assert!(evals <= 2);
    }

    #[test]
    fn oracle_candidates_pass_the_validator() {
        let lib = bench::library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let items = &r8.synthetic.as_ref().expect("synthetic").items;
        let engine = SearchEngine::new(
            r8.evaluator(),
            r8.search_config(Duration::from_secs(10), 42, false),
        );
        let oracle = oracle_on(&engine.ev, r8, 2);
        let pools = engine.build_pools(items);
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|p| crate::search::slot_candidates(&engine, items, p))
            .collect();
        let mut build = stuck_r8_incumbent(r8);
        let mut evals = 0u64;
        oracle.repair(
            &mut build,
            &pools,
            &prefiltered,
            &mut evals,
            Instant::now() + Duration::from_secs(60),
        );
        let rules = gd_model::devotions::DevotionRules::new(
            engine.ev.constellations,
            engine.ev.affinity,
            engine.ev.devotion_names,
        );
        let validator =
            gd_model::validation::BuildValidator::new(engine.ev.trees, engine.ev.items, rules);
        let violations: Vec<String> = validator
            .validate(&build)
            .iter()
            .map(|v| format!("{:?}", v.code))
            .collect();
        assert!(
            violations.is_empty(),
            "oracle candidate failed the validator: {violations:?}"
        );
    }

    #[test]
    fn oracle_is_a_noop_without_a_trap() {
        let lib = bench::library();
        let r1 = lib
            .iter()
            .find(|i| i.name == "restricted-r1-skills")
            .expect("r1 instance");
        let items = &r1.synthetic.as_ref().expect("synthetic").items;
        let engine = SearchEngine::new(
            r1.evaluator(),
            r1.search_config(Duration::from_secs(10), 42, false),
        );
        let oracle = oracle_on(&engine.ev, r1, r1.attribute_budget);
        let pools = engine.build_pools(items);
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|p| crate::search::slot_candidates(&engine, items, p))
            .collect();
        let mut build = bench::solve_exhaustive(r1, 8).build;
        let mut evals = 0u64;
        let changed = oracle.repair(
            &mut build,
            &pools,
            &prefiltered,
            &mut evals,
            Instant::now() + Duration::from_secs(60),
        );
        assert!(!changed, "no requirements trap, no joint repair");
        assert_eq!(evals, 0, "a trap-free instance costs zero evaluations");
    }

    /// The frontier mode (budgets > FULL_DIST_MAX_BUDGET) must still equip
    /// the requirement item at a distribution that meets its requirements.
    #[test]
    fn oracle_frontier_mode_equips_requirement_items_legally() {
        let lib = bench::library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let items = &r8.synthetic.as_ref().expect("synthetic").items;
        let engine = SearchEngine::new(
            r8.evaluator(),
            r8.search_config(Duration::from_secs(10), 42, false),
        );
        let oracle = oracle_on(&engine.ev, r8, 25);
        let pools = engine.build_pools(items);
        let prefiltered: Vec<Vec<u32>> = pools
            .items
            .iter()
            .map(|p| crate::search::slot_candidates(&engine, items, p))
            .collect();
        let mut build = stuck_r8_incumbent(r8);
        let mut evals = 0u64;
        let changed = oracle.repair(
            &mut build,
            &pools,
            &prefiltered,
            &mut evals,
            Instant::now() + Duration::from_secs(60),
        );
        assert!(changed, "the frontier repair must move the stuck incumbent");
        let amulet = engine
            .ev
            .items
            .by_path
            .get(&build.gear.items[&Slot::Amulet])
            .and_then(|&id| engine.ev.items.items.get(id as usize))
            .expect("amulet item");
        assert!(
            amulet.reqs[1] > 0,
            "a strength-required amulet must be equipped: {:?}",
            amulet.path
        );
        let cfg =
            charsheet::CharConfig::from_allocations(r8.level, build.attributes, build.mastery);
        let mut base = vec![0.0; engine.ev.vocab.len()];
        charsheet::fold_character(&mut base, engine.ev.vocab, &cfg);
        engine.ev.fold_gear(&mut base, &mut [], &build);
        engine.ev.fold_sets(&mut base, &mut [], &build);
        engine.ev.fold_skills_scoped(&mut base, &mut [], &build);
        engine.ev.fold_devotions(&mut base, &mut [], &build);
        assert!(
            gear_requirements_met(&engine.ev, &build, &base, r8.level),
            "the frontier repair must end gear-legal"
        );
    }

    /// `rank_improved` implies a proposal was installed, and a
    /// violated (regressed) rank pair never reads as improved.
    #[test]
    fn oracle_result_rank_improved_implies_proposed() {
        assert!(!OracleProposalResult::default().rank_improved());
        let triggered_only = OracleProposalResult {
            triggered: true,
            rank_before: Some((0, 0.0, 0.0, 0.0)),
            ..Default::default()
        };
        assert!(!triggered_only.rank_improved());
        let improved = OracleProposalResult {
            triggered: true,
            proposed: true,
            rank_before: Some((0, 0.0, 0.0, 0.0)),
            rank_after: Some((1, 1.0, 1.0, 1.0)),
            ..Default::default()
        };
        assert!(improved.rank_improved());
        let violated = OracleProposalResult {
            triggered: true,
            proposed: true,
            rank_before: Some((2, 2.0, 2.0, 2.0)),
            rank_after: Some((1, 1.0, 1.0, 1.0)),
            ..Default::default()
        };
        assert!(
            !violated.rank_improved(),
            "a rank regression must not read as improved"
        );
    }

    /// the telemetry fold keeps the counters consistent — every
    /// trigger is classified exactly once as true or false positive, and the
    /// sub-counts never exceed their parents.
    #[test]
    fn telemetry_counters_are_consistent() {
        let mut t = OracleTelemetry::default();
        let record = |t: &mut OracleTelemetry,
                      triggered: bool,
                      true_trap: bool,
                      closed: bool,
                      accepted: bool,
                      gain: f32,
                      leftover: bool,
                      agreed: Option<bool>| {
            t.record(OracleObservation {
                triggered,
                true_trap,
                trap_closed: closed,
                accepted,
                gain,
                runtime: Duration::from_millis(10),
                used_leftover_sample: leftover,
                leftover_agreed: agreed,
            });
        };
        record(&mut t, true, true, true, true, 120.0, true, Some(true));
        record(&mut t, true, false, false, false, -30.0, false, None);
        record(&mut t, true, true, false, true, 5.0, true, Some(false));
        record(&mut t, false, false, false, false, 0.0, false, None);
        record(&mut t, true, false, true, true, 40.0, false, None);
        record(&mut t, true, true, false, false, -10.0, true, Some(true));
        assert_eq!(t.invocations, 6);
        assert_eq!(t.triggers, 5);
        assert_eq!(t.true_traps, 3);
        assert_eq!(t.false_positive_traps, 2);
        assert_eq!(
            t.true_traps + t.false_positive_traps,
            t.triggers,
            "every trigger is classified exactly once"
        );
        assert_eq!(t.closed_traps, 2);
        assert_eq!(t.accepted_proposals, 3);
        assert!(
            (t.objective_gain - 165.0).abs() < 1e-6,
            "gains accumulate over accepted proposals only"
        );
        assert_eq!(t.leftover_samples, 3);
        assert_eq!(t.leftover_agreements, 2);
        assert!(t.leftover_agreements <= t.leftover_samples);
        assert!(t.accepted_proposals <= t.invocations);
        assert!(t.closed_traps <= t.triggers);
        assert_eq!(t.oracle_runtime, Duration::from_millis(60));
    }

    /// a merged block is the sum of its parts (the cross-seed
    /// aggregation the bench harness performs).
    #[test]
    fn telemetry_merge_sums_counters() {
        let mut a = OracleTelemetry::default();
        let mut b = OracleTelemetry::default();
        a.record(OracleObservation {
            triggered: true,
            true_trap: true,
            trap_closed: true,
            accepted: true,
            gain: 10.0,
            runtime: Duration::from_secs(1),
            used_leftover_sample: true,
            leftover_agreed: Some(true),
        });
        b.record(OracleObservation {
            triggered: true,
            true_trap: false,
            trap_closed: false,
            accepted: false,
            gain: 0.0,
            runtime: Duration::from_secs(2),
            used_leftover_sample: false,
            leftover_agreed: None,
        });
        a.total_runtime = Duration::from_secs(30);
        b.total_runtime = Duration::from_secs(30);
        let mut expected = OracleTelemetry::default();
        expected.record(OracleObservation {
            triggered: true,
            true_trap: true,
            trap_closed: true,
            accepted: true,
            gain: 10.0,
            runtime: Duration::from_secs(1),
            used_leftover_sample: true,
            leftover_agreed: Some(true),
        });
        expected.record(OracleObservation {
            triggered: true,
            true_trap: false,
            trap_closed: false,
            accepted: false,
            gain: 0.0,
            runtime: Duration::from_secs(2),
            used_leftover_sample: false,
            leftover_agreed: None,
        });
        expected.total_runtime = Duration::from_secs(60);
        a.merge(&b);
        assert_eq!(a, expected, "the merge equals the sum of the parts");
        assert_eq!(a.invocations, 2);
        assert_eq!(a.triggers, 2);
        assert_eq!(a.true_traps + a.false_positive_traps, a.triggers);
        assert_eq!(a.objective_gain, 10.0);
        assert_eq!(a.oracle_runtime, Duration::from_secs(3));
        assert_eq!(a.total_runtime, Duration::from_secs(60));
    }

    /// The decision table covers every defined row (scope item
    /// 2), as a report with the numbers behind it.
    #[test]
    fn decision_table_covers_the_brief_rows() {
        let block = |invocations,
                     triggers,
                     true_traps,
                     closed,
                     accepted,
                     gain: f64,
                     oracle_secs: f64,
                     total_secs: f64| OracleTelemetry {
            invocations,
            triggers,
            true_traps,
            false_positive_traps: triggers - true_traps,
            closed_traps: closed,
            accepted_proposals: accepted,
            objective_gain: gain,
            oracle_runtime: Duration::from_secs_f64(oracle_secs),
            total_runtime: Duration::from_secs_f64(total_secs),
            ..Default::default()
        };
        assert_eq!(
            recommend(&block(10, 0, 0, 0, 0, 0.0, 1.0, 60.0)),
            OracleRecommendation::LeaveAlone,
            "no triggers: no evidence"
        );
        assert_eq!(
            recommend(&block(30, 20, 5, 2, 1, 10.0, 1.0, 60.0)),
            OracleRecommendation::LeaveAlone,
            "many false triggers, little time"
        );
        assert_eq!(
            recommend(&block(30, 20, 10, 2, 1, 10.0, 10.0, 60.0)),
            OracleRecommendation::IncludeSkillDevotionAttributes,
            "many false triggers (rate 0.5), meaningful time"
        );
        assert_eq!(
            recommend(&block(50, 10, 8, 0, 0, 0.0, 2.0, 60.0)),
            OracleRecommendation::DownWeight,
            "no real-data closures across a long run"
        );
        assert_eq!(
            recommend(&block(10, 8, 6, 0, 0, 0.0, 1.0, 60.0)),
            OracleRecommendation::LeaveAlone,
            "no closures but too short a run to conclude"
        );
        assert_eq!(
            recommend(&block(40, 20, 15, 2, 1, 15.0, 2.0, 60.0)),
            OracleRecommendation::ReduceInvocation,
            "rare useful closures"
        );
        assert_eq!(
            recommend(&block(40, 20, 18, 12, 8, 400.0, 3.0, 60.0)),
            OracleRecommendation::WidenFrontier,
            "frequent high-value closures"
        );
        assert_eq!(
            recommend(&block(40, 20, 18, 6, 4, 80.0, 3.0, 60.0)),
            OracleRecommendation::LeaveAlone,
            "mid-range closure rate: leave alone"
        );
        assert_eq!(
            recommend(&block(30, 20, 20, 12, 8, 400.0, 1.0, 60.0)),
            OracleRecommendation::WidenFrontier,
            "accurate and high-value closures win over the time share"
        );
    }

    /// the ALNS loop's telemetry is consistent end-to-end on the R8
    /// synthetic instance — every oracle invocation is recorded, every
    /// trigger classified exactly once, and the block cross-checks the
    /// operator table.
    #[test]
    fn m21d_alns_loop_telemetry_is_consistent() {
        let lib = bench::library();
        let r8 = lib
            .iter()
            .find(|i| i.name == "restricted-r8-requirements")
            .expect("r8 instance");
        let items = &r8.synthetic.as_ref().expect("synthetic").items;
        let mut cfg = r8.search_config(Duration::from_secs(8), 42, false);
        cfg.search_mode = crate::alns::SearchMode::Alns;
        let mut engine = SearchEngine::new(r8.evaluator(), cfg);
        engine.oracle_telemetry = true;
        let outcome = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("search pool")
            .install(|| engine.run(items));
        let stats = outcome.alns_stats.expect("alns runs carry stats");
        let t = stats.oracle.expect("telemetry requested, block present");
        let oracle_op = stats.operator("attrs_gear_joint").expect("oracle operator");
        assert!(
            t.invocations >= 1,
            "the oracle must be invoked during the R8 chain"
        );
        assert!(t.triggers >= 1, "the R8 requirements trap must be observed");
        assert_eq!(
            t.invocations, oracle_op.uses,
            "the block counts exactly the operator's invocations"
        );
        assert_eq!(
            t.true_traps + t.false_positive_traps,
            t.triggers,
            "every trigger is classified exactly once"
        );
        assert!(t.closed_traps <= t.triggers);
        assert!(t.accepted_proposals <= t.invocations);
        assert_eq!(t.leftover_samples, 0, "budget 2 uses the full enumeration");
        assert!(t.runtime_share() <= 1.0);
        let rendered = stats.render();
        assert!(
            rendered.contains("recommendation:"),
            "the ALNS report must carry the recommendation"
        );
    }
}
