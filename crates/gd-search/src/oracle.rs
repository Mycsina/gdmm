//! M14: the joint attributes+gear repair oracle.
//!
//! The M13 failure measurement (see the failure table in the M14 report)
//! shows exactly one demonstrated bottleneck: the `requirements` repair
//! class on the `restricted-r8-requirements` instance, whose 0.69% gap
//! persists in ALNS mode (12/12 seeds). The failure mechanism (M13's R8
//! analysis, confirmed by direct probe): the attributes are DPS-tied on the
//! current gear — all six budget-2 distributions score identically, so the
//! exact attribute allocator deterministically returns the tie's first
//! distribution; the gear beam cannot equip the strength-required amulet at
//! those attributes; and no destroy+repair combination produces the
//! required intermediate state (attributes switched, gear not yet refit).
//! Closing R8 needs a joint attrs+gear move.
//!
//! **Tool decision**: the brief's CP-SAT (ref [5]) is deliberately NOT
//! used. The brief itself notes that integer constraints cannot represent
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
//! The oracle implements the review's "multi-slot joint gear repair"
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

use std::time::Instant;

use crate::allocator::{EvalScratch, gear_requirements_met, rank_candidate};
use crate::search::{Baseline, Objective, Pools, RankKey};
use gd_evaluator::build::{Build, Evaluator};
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet;
use gd_model::damage::TargetProfile;
use gd_model::items::{SLOTS, Slot, slot_index};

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

/// The M14 repair oracle: the joint attrs+gear exact enumeration. Standalone
/// (mirrors `AttributeAllocator`'s inputs), so the harness can drive it
/// directly.
pub struct JointAttrGearOracle<'a> {
    pub ev: &'a Evaluator<'a>,
    pub constraints: &'a BuildConstraints,
    pub objective: Objective,
    pub baseline: Baseline,
    pub target: TargetProfile,
    pub level: u32,
    /// Point budget override (M9 benchmark instances); `None` keeps the
    /// level-derived budget (109 at level 100).
    pub attribute_budget: Option<u32>,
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
        let mut scratch = EvalScratch::new(self.ev.vocab.len());
        let mut changed = false;
        for _round in 0..ORACLE_ROUNDS {
            if Instant::now() >= deadline {
                break;
            }
            let interesting =
                requirement_trap_items(self.ev, self.level, self.budget(), build, pools);
            if interesting.is_empty() {
                break;
            }
            let mut slots: Vec<Slot> = interesting.iter().map(|(s, _)| *s).collect();
            slots.sort_by_key(|s| slot_index(*s));
            slots.dedup();
            let dists = self.distributions(&interesting);
            if dists.is_empty() {
                break;
            }
            let mut used = 0u64;
            let cur_rank = self.rank_candidate(build, &mut scratch, &mut used, evals);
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
                        if used >= ORACLE_EVAL_CAP {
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
                        let r = self.rank_candidate(&cand, &mut scratch, &mut used, evals);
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
        }
        changed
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
    ) -> RankKey {
        let cfg =
            charsheet::CharConfig::from_allocations(self.level, cand.attributes, cand.mastery);
        scratch.work.fill(0.0);
        charsheet::fold_character(&mut scratch.work, self.ev.vocab, &cfg);
        self.ev.fold_gear(&mut scratch.work, cand);
        self.ev.fold_sets(&mut scratch.work, cand);
        let fold = self.ev.fold_skills_scoped(&mut scratch.work, cand);
        self.ev.fold_devotions(&mut scratch.work, cand);
        if !gear_requirements_met(self.ev, cand, &scratch.work, self.level) {
            return (0, 0.0, 0.0, 0.0);
        }
        *used += 1;
        *evals += 1;
        rank_candidate(
            &self.objective,
            self.constraints,
            &self.baseline,
            &self.target,
            cand,
            &fold,
            scratch,
            self.ev,
        )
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
    ev.fold_gear(&mut base, build);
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
    build.gear.augment.remove(&slot);
    build.gear.component.remove(&slot);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::bench;
    use crate::search::{Objective, SearchEngine};

    /// The beam-stuck incumbent of the M13 R8 analysis: attributes [0,0,2]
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
        engine.ev.fold_gear(&mut base, &build);
        engine.ev.fold_sets(&mut base, &build);
        engine.ev.fold_skills_scoped(&mut base, &build);
        engine.ev.fold_devotions(&mut base, &build);
        assert!(
            gear_requirements_met(&engine.ev, &build, &base, r8.level),
            "the frontier repair must end gear-legal"
        );
    }
}
