//! M13: Adaptive Large Neighborhood Search (ALNS) — the whole-build search
//! controller. The operators themselves (six destroys, nine repairs) live on
//! `SearchEngine` in `search.rs`; this module owns the adaptive machinery:
//! weighted roulette operator selection, segment-based rank-driven weight
//! updates, SA-style temperature acceptance, and the per-operator
//! measurement the harness reports (success rates, evals, runtimes).

use std::time::Duration;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// The top-level search architecture. `Coordinate` is the pre-M13 phase
/// pipeline (restarts of skills -> devotions -> attributes -> gear -> set
/// repair -> affixes -> spend); `Alns` is the M13 destroy/repair loop with
/// adaptive operator selection. `Coordinate` stays the default so existing
/// runs and the M9 benchmark contract are unchanged unless the mode flag is
/// passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Coordinate,
    Alns,
}

impl SearchMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "coordinate" => Some(Self::Coordinate),
            "alns" => Some(Self::Alns),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Coordinate => "coordinate",
            Self::Alns => "alns",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorKind {
    Destroy,
    Repair,
}

impl OperatorKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Destroy => "destroy",
            Self::Repair => "repair",
        }
    }
}

/// Per-operator measurement: how often a destroy+repair pair containing this
/// operator improved the incumbent / set a new chain best / was accepted,
/// plus the evaluations and wall time the operator consumed. The success
/// rates are `improved / uses`, `new_best / uses`, `accepted / uses`.
///
/// M14: `trap_uses` / `trap_closes` count the pairs that ran while a
/// requirements trap held on the incumbent (some candidate-pool item's
/// requirements unmet at the incumbent's attributes) and the pairs that
/// moved the incumbent out of the trap. The trap is the joint attrs+gear
/// deadlock the M14 oracle repairs (see `crate::oracle`).
#[derive(Debug, Clone, Copy)]
pub struct OperatorStat {
    pub name: &'static str,
    pub kind: OperatorKind,
    pub uses: u64,
    pub improved: u64,
    pub new_best: u64,
    pub accepted: u64,
    pub evals: u64,
    pub runtime: Duration,
    pub trap_uses: u64,
    pub trap_closes: u64,
}

impl OperatorStat {
    fn new(name: &'static str, kind: OperatorKind) -> Self {
        Self {
            name,
            kind,
            uses: 0,
            improved: 0,
            new_best: 0,
            accepted: 0,
            evals: 0,
            runtime: Duration::ZERO,
            trap_uses: 0,
            trap_closes: 0,
        }
    }
}

/// One segment-end weight snapshot (the acceptance criterion requires the
/// evolution to be observable).
#[derive(Debug, Clone)]
pub struct WeightSample {
    pub iteration: u64,
    pub destroy: Vec<(&'static str, f32)>,
    pub repair: Vec<(&'static str, f32)>,
}

/// The M13 measurement block, returned in `SearchOutcome.alns_stats` and
/// aggregated by the benchmark harness across seeds/restarts. The M14 trap
/// counters (see `OperatorStat`) feed the per-repair-class failure table.
#[derive(Debug, Clone)]
pub struct AlnsStats {
    pub iterations: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub restarts: u32,
    pub operators: Vec<OperatorStat>,
    pub weight_samples: Vec<WeightSample>,
    /// Final destroy weights (the roulette shares at the last segment).
    pub final_destroy_weights: Vec<(&'static str, f32)>,
    /// Final repair weights.
    pub final_repair_weights: Vec<(&'static str, f32)>,
    /// M14: iterations whose incumbent held a requirements trap.
    pub trap_iterations: u64,
    /// M14: trap iterations whose pair moved the incumbent out of the trap.
    pub trap_closures: u64,
}

impl AlnsStats {
    pub fn new(destroy_names: &[&'static str], repair_names: &[&'static str]) -> Self {
        let mut operators = Vec::with_capacity(destroy_names.len() + repair_names.len());
        operators.extend(
            destroy_names
                .iter()
                .map(|n| OperatorStat::new(n, OperatorKind::Destroy)),
        );
        operators.extend(
            repair_names
                .iter()
                .map(|n| OperatorStat::new(n, OperatorKind::Repair)),
        );
        Self {
            iterations: 0,
            accepted: 0,
            rejected: 0,
            restarts: 0,
            operators,
            weight_samples: Vec::new(),
            final_destroy_weights: Vec::new(),
            final_repair_weights: Vec::new(),
            trap_iterations: 0,
            trap_closures: 0,
        }
    }

    pub fn operator(&self, name: &str) -> Option<&OperatorStat> {
        self.operators.iter().find(|o| o.name == name)
    }

    /// Sum another chain's counters into this one (operator rows align by
    /// index; the two chains must use the same operator lists).
    pub fn merge(&mut self, other: &AlnsStats) {
        self.iterations += other.iterations;
        self.accepted += other.accepted;
        self.rejected += other.rejected;
        self.restarts += other.restarts;
        self.trap_iterations += other.trap_iterations;
        self.trap_closures += other.trap_closures;
        for (a, b) in self.operators.iter_mut().zip(other.operators.iter()) {
            debug_assert_eq!(a.name, b.name);
            a.uses += b.uses;
            a.improved += b.improved;
            a.new_best += b.new_best;
            a.accepted += b.accepted;
            a.evals += b.evals;
            a.runtime += b.runtime;
            a.trap_uses += b.trap_uses;
            a.trap_closes += b.trap_closes;
        }
        // Keep the sampled evolution bounded: prefer later samples (the
        // evolution "settles" toward the final weights).
        if other.weight_samples.len() > self.weight_samples.len() {
            self.weight_samples = other.weight_samples.clone();
        }
        self.final_destroy_weights = other.final_destroy_weights.clone();
        self.final_repair_weights = other.final_repair_weights.clone();
    }

    /// The rendered per-operator + weight table (used by `gdmm search` and
    /// the benchmark report).
    pub fn render(&self) -> String {
        let mut out = String::new();
        let accepted_rate = if self.iterations > 0 {
            self.accepted as f64 / self.iterations as f64 * 100.0
        } else {
            0.0
        };
        out.push_str(&format!(
            "ALNS: {} iterations, {} accepted ({:.1}%), {} rejected, {} restarts\n",
            self.iterations, self.accepted, accepted_rate, self.rejected, self.restarts
        ));
        out.push_str(&format!(
            "  {:<20} {:<8} {:>7} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}\n",
            "operator",
            "kind",
            "uses",
            "improved",
            "new-best",
            "accepted",
            "evals",
            "avg-ms",
            "trap-use",
            "trap-close"
        ));
        for op in &self.operators {
            let avg_ms = if op.uses > 0 {
                op.runtime.as_millis() as f64 / op.uses as f64
            } else {
                0.0
            };
            out.push_str(&format!(
                "  {:<20} {:<8} {:>7} {:>9} {:>9} {:>9} {:>9} {:>9.2} {:>9} {:>9}\n",
                op.name,
                op.kind.name(),
                op.uses,
                op.improved,
                op.new_best,
                op.accepted,
                op.evals,
                avg_ms,
                op.trap_uses,
                op.trap_closes
            ));
        }
        let fmt_weights = |w: &[(&'static str, f32)]| {
            w.iter()
                .map(|(n, v)| format!("{n}={v:.3}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        out.push_str(&format!(
            "  final destroy weights: {}\n",
            fmt_weights(&self.final_destroy_weights)
        ));
        out.push_str(&format!(
            "  final repair weights: {}\n",
            fmt_weights(&self.final_repair_weights)
        ));
        if !self.weight_samples.is_empty() {
            out.push_str("  weight evolution (iteration | destroy | repair):\n");
            for s in &self.weight_samples {
                out.push_str(&format!(
                    "    {:<8} {:<50} {}\n",
                    s.iteration,
                    fmt_weights(&s.destroy),
                    fmt_weights(&s.repair)
                ));
            }
        }
        out
    }

    /// M14: the failure table per repair class (the brief's measurement
    /// deliverable). Each class aggregates its serving operators' counters;
    /// `failure-rate` is the pair-level failure share (`1 - improved/uses`)
    /// and the trap columns count the joint attrs+gear deadlock
    /// (`trap-uses` = pairs that ran while a requirements trap held,
    /// `trap-closes` = pairs that moved the incumbent out of the trap).
    pub fn render_failures(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "repair-class failures: {} trapped iterations, {} trap closures, {} operators\n",
            self.trap_iterations,
            self.trap_closures,
            self.operators.len()
        ));
        out.push_str(&format!(
            "  {:<24} {:<52} {:>7} {:>9} {:>10} {:>9} {:>9}\n",
            "class", "operators", "uses", "improved", "failure%", "trap-use", "trap-close"
        ));
        for (class, ops) in REPAIR_CLASSES {
            let mut uses = 0u64;
            let mut improved = 0u64;
            let mut trap_uses = 0u64;
            let mut trap_closes = 0u64;
            for op in &self.operators {
                if ops.contains(&op.name) {
                    uses += op.uses;
                    improved += op.improved;
                    trap_uses += op.trap_uses;
                    trap_closes += op.trap_closes;
                }
            }
            let failure = if uses > 0 {
                (uses - improved) as f64 / uses as f64 * 100.0
            } else {
                0.0
            };
            out.push_str(&format!(
                "  {:<24} {:<52} {:>7} {:>9} {:>9.2}% {:>9} {:>9}\n",
                class,
                ops.join(", "),
                uses,
                improved,
                failure,
                trap_uses,
                trap_closes
            ));
        }
        out
    }
}

/// M14: the brief's candidate repair classes mapped to their serving ALNS
/// repair operators (a class may be served by several operators; the
/// `requirements` class is the one the M14 oracle joins).
pub const REPAIR_CLASSES: [(&str, &[&str]); 9] = [
    ("resistance_completion", &["constraint_first"]),
    ("slot_compatibility", &["gear_beam"]),
    ("set_counts", &["set_completion"]),
    (
        "requirements",
        &["attrs_gear_joint", "attributes", "gear_beam"],
    ),
    ("skill_budgets", &["skills_exact", "skills_greedy"]),
    ("addon_legality", &["constraint_first"]),
    ("energy", &["energy"]),
    ("button_burden", &["button_burden"]),
    ("devotion_layout", &["devotions"]),
];

/// Per-outcome segment score: a pair that sets a new chain best scores
/// highest, an incumbent improvement less, a mere acceptance least, and a
/// rejection nothing. The weight update normalizes these so the roulette
/// shares track observed performance (rank-driven in the sense of ref [6]:
/// the operator with the best score-per-use gets the full increment).
const SCORE_NEW_BEST: f32 = 3.0;
const SCORE_IMPROVED: f32 = 1.5;
const SCORE_ACCEPTED: f32 = 0.5;
const SCORE_NONE: f32 = 0.0;

/// Weight floor: every operator keeps a nonzero roulette share, so a
/// currently-unproductive operator is never starved out permanently (weights
/// can recover when the search state changes).
const MIN_WEIGHT: f32 = 0.05;
/// Segment length (iterations between weight updates).
const SEGMENT_LEN: u64 = 100;
/// Uses an operator needs before its cumulative efficiency is trusted at
/// full strength (below this the efficiency is confidence-scaled, so a
/// one-use one-new-best operator cannot dominate the roulette on noise).
const CONFIDENCE_USES: u64 = 30;
/// SA cooling per iteration (geometric).
const COOLING: f32 = 0.9995;
/// Initial temperature as a fraction of the warm-up incumbent's fitness
/// magnitude. Hot enough at the start to accept a joint-restructure
/// intermediate (e.g. R8's "attributes switched, gear not yet refit"
/// state, which sits ~15% below the incumbent), cooling geometrically
/// toward greedy acceptance.
const T0_FRACTION: f32 = 0.10;
/// Floor of the fitness magnitude used for the temperature (an infeasible
/// warm-up scores ~-1..-5, so a tiny absolute floor would freeze the chain).
const T0_FLOOR: f32 = 5.0;

/// The outcome of one destroy+repair pair, attributed to both operators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// The pair produced no accepted candidate (rejected or unchanged).
    Rejected,
    /// Accepted without improving the incumbent.
    Accepted,
    /// Accepted and improved the incumbent (not a new chain best).
    Improved,
    /// Set a new best for the chain.
    NewBest,
}

/// The ALNS controller: operator selection, acceptance, and adaptation.
/// Owns its own deterministic RNG (seeded per restart) so the operator
/// stream is reproducible per seed without disturbing the phase RNGs.
pub struct AlnsController {
    rng: StdRng,
    destroy_weights: Vec<f32>,
    repair_weights: Vec<f32>,
    /// Segment-local score accumulator per operator (destroy then repair).
    segment_scores: Vec<f32>,
    /// Segment-local use counter per operator.
    segment_uses: Vec<u64>,
    /// Cumulative score per operator since the chain started (feeds the
    /// efficiency-based weight update; a segment with no scoring cannot
    /// decay a successful operator's weight).
    total_scores: Vec<f32>,
    /// Cumulative use counter per operator.
    total_uses: Vec<u64>,
    temperature: f32,
    debug: bool,
    stats: AlnsStats,
}

impl AlnsController {
    pub fn new(
        seed: u64,
        initial_fitness: f32,
        destroy_names: &[&'static str],
        repair_names: &[&'static str],
        debug: bool,
    ) -> Self {
        let n = destroy_names.len() + repair_names.len();
        let temperature = T0_FRACTION * initial_fitness.abs().max(T0_FLOOR);
        Self {
            rng: StdRng::seed_from_u64(seed),
            destroy_weights: vec![1.0; destroy_names.len()],
            repair_weights: vec![1.0; repair_names.len()],
            segment_scores: vec![0.0; n],
            segment_uses: vec![0; n],
            total_scores: vec![0.0; n],
            total_uses: vec![0; n],
            temperature,
            debug,
            stats: AlnsStats::new(destroy_names, repair_names),
        }
    }

    pub fn stats(&self) -> &AlnsStats {
        &self.stats
    }

    pub fn destroy_weights(&self) -> &[f32] {
        &self.destroy_weights
    }

    pub fn repair_weights(&self) -> &[f32] {
        &self.repair_weights
    }

    pub fn choose_destroy(&mut self) -> usize {
        let weights = &self.destroy_weights;
        let total: f32 = weights.iter().sum();
        let mut r = self.rng.gen_range(0.0..total);
        for (i, w) in weights.iter().enumerate() {
            r -= w;
            if r <= 0.0 {
                return i;
            }
        }
        weights.len() - 1
    }

    pub fn choose_repair(&mut self) -> usize {
        let weights = &self.repair_weights;
        let total: f32 = weights.iter().sum();
        let mut r = self.rng.gen_range(0.0..total);
        for (i, w) in weights.iter().enumerate() {
            r -= w;
            if r <= 0.0 {
                return i;
            }
        }
        weights.len() - 1
    }

    /// SA acceptance on the fitness delta of the candidate vs the incumbent.
    /// Improving moves are always accepted; regressions follow the standard
    /// Boltzmann criterion at the current temperature.
    pub fn accept(&mut self, delta: f32) -> bool {
        if delta >= 0.0 {
            return true;
        }
        if self.temperature <= 1e-9 {
            return false;
        }
        let p = (delta / self.temperature).exp();
        p > self.rng.gen_range(0.0..1.0)
    }

    pub fn cool(&mut self) {
        self.temperature *= COOLING;
    }

    /// Record one iteration for the destroy/repair pair: segment scores,
    /// per-operator counters, and the chain-wide counters. `trapped` is
    /// whether a requirements trap held on the incumbent when the pair
    /// started; `still` whether it held on the pair's candidate (M14).
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        destroy_idx: usize,
        repair_idx: usize,
        outcome: Outcome,
        destroy_evals: u64,
        repair_evals: u64,
        destroy_runtime: Duration,
        repair_runtime: Duration,
        trapped: bool,
        still: bool,
    ) {
        self.stats.iterations += 1;
        match outcome {
            Outcome::Rejected => self.stats.rejected += 1,
            _ => self.stats.accepted += 1,
        }
        let closed = trapped && outcome != Outcome::Rejected && !still;
        if trapped {
            self.stats.trap_iterations += 1;
            if closed {
                self.stats.trap_closures += 1;
            }
        }
        let score = match outcome {
            Outcome::NewBest => SCORE_NEW_BEST,
            Outcome::Improved => SCORE_IMPROVED,
            Outcome::Accepted => SCORE_ACCEPTED,
            Outcome::Rejected => SCORE_NONE,
        };
        let n_destroy = self.destroy_weights.len();
        let mut pair = |idx: usize, kind_off: usize| {
            self.segment_scores[kind_off + idx] += score;
            self.segment_uses[kind_off + idx] += 1;
            let op = &mut self.stats.operators[kind_off + idx];
            op.uses += 1;
            op.runtime += if kind_off == 0 {
                destroy_runtime
            } else {
                repair_runtime
            };
            if trapped {
                op.trap_uses += 1;
                if closed {
                    op.trap_closes += 1;
                }
            }
            match outcome {
                Outcome::Rejected => {}
                Outcome::Accepted => op.accepted += 1,
                Outcome::Improved => {
                    op.accepted += 1;
                    op.improved += 1;
                }
                Outcome::NewBest => {
                    op.accepted += 1;
                    op.improved += 1;
                    op.new_best += 1;
                }
            }
            if kind_off == 0 {
                op.evals += destroy_evals;
            } else {
                op.evals += repair_evals;
            }
        };
        pair(destroy_idx, 0);
        pair(repair_idx, n_destroy);
    }

    /// The per-operator counters after `iteration` iterations: called at
    /// segment ends (and once at the end of a chain) to adapt the weights
    /// from the segment's observed scores and record the evolution sample.
    pub fn update_weights(&mut self, iteration: u64) {
        let n_destroy = self.destroy_weights.len();
        let n = self.segment_scores.len();
        for i in 0..n {
            if self.segment_uses[i] > 0 {
                self.total_scores[i] += self.segment_scores[i];
                self.total_uses[i] += self.segment_uses[i];
            }
        }
        // Rank-based update: the weights are proportional to each operator's
        // cumulative efficiency (score per use since the chain started),
        // confidence-scaled until an operator has enough uses to be trusted,
        // and floored so no operator starves. Monotone in cumulative
        // performance: a segment where nobody scores cannot decay the
        // successful operators, so the roulette shares visibly shift toward
        // the operators that actually improve the incumbent.
        let mut best_eff = 1e-9f32;
        let mut eff: Vec<f32> = Vec::with_capacity(n);
        for i in 0..n {
            if self.total_uses[i] == 0 {
                eff.push(0.0);
                continue;
            }
            let raw = self.total_scores[i] / self.total_uses[i] as f32;
            let conf = (self.total_uses[i] as f32 / CONFIDENCE_USES as f32).min(1.0);
            let e = raw * conf;
            eff.push(e);
            best_eff = best_eff.max(e);
        }
        let span = 1.0 - n as f32 * MIN_WEIGHT;
        for (i, e) in eff.iter().enumerate() {
            let w = MIN_WEIGHT + span * (e / best_eff);
            if i < n_destroy {
                self.destroy_weights[i] = w;
            } else {
                self.repair_weights[i - n_destroy] = w;
            }
        }
        let sample = WeightSample {
            iteration,
            destroy: self
                .destroy_weights
                .iter()
                .enumerate()
                .map(|(i, w)| (self.stats.operators[i].name, *w))
                .collect(),
            repair: self
                .repair_weights
                .iter()
                .enumerate()
                .map(|(i, w)| (self.stats.operators[n_destroy + i].name, *w))
                .collect(),
        };
        if self.debug {
            eprintln!(
                "[alns] weights @ iter {iteration}: destroy {:?} repair {:?}",
                sample
                    .destroy
                    .iter()
                    .map(|(n, w)| format!("{n}={w:.2}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                sample
                    .repair
                    .iter()
                    .map(|(n, w)| format!("{n}={w:.2}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        // Keep the evolution bounded: retain the first, the last, and every
        // other sample once the list exceeds the cap.
        self.stats.weight_samples.push(sample);
        const SAMPLE_CAP: usize = 48;
        if self.stats.weight_samples.len() > SAMPLE_CAP {
            let mut kept = Vec::with_capacity(SAMPLE_CAP);
            kept.push(self.stats.weight_samples[0].clone());
            for i in (1..self.stats.weight_samples.len() - 1).step_by(2) {
                kept.push(self.stats.weight_samples[i].clone());
            }
            kept.push(self.stats.weight_samples.last().unwrap().clone());
            self.stats.weight_samples = kept;
        }
        self.segment_scores.iter_mut().for_each(|s| *s = 0.0);
        self.segment_uses.iter_mut().for_each(|u| *u = 0);
    }

    /// Called every iteration: cool the temperature and run the segment-end
    /// weight update when the segment length is reached.
    pub fn iteration(&mut self) {
        self.cool();
        if self.stats.iterations.is_multiple_of(SEGMENT_LEN) {
            self.update_weights(self.stats.iterations);
        }
    }

    /// Finalize a chain: flush the partial segment's weights into the stats
    /// and record the final weight vectors.
    pub fn finish_chain(&mut self) {
        self.update_weights(self.stats.iterations);
        self.stats.restarts += 1;
        self.stats.final_destroy_weights = self
            .destroy_weights
            .iter()
            .enumerate()
            .map(|(i, w)| (self.stats.operators[i].name, *w))
            .collect();
        self.stats.final_repair_weights = self
            .repair_weights
            .iter()
            .enumerate()
            .map(|(i, w)| {
                (
                    self.stats.operators[self.destroy_weights.len() + i].name,
                    *w,
                )
            })
            .collect();
    }
}
