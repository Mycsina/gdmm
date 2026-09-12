//! Exact mastery/skill/attribute allocator.
//!
//! Replaces the skill simulated annealer and the attribute annealer with
//! deterministic allocation whose every move is decided by the evaluator's
//! exact rank (no surrogate marginal model):
//!
//! - **Skills + mastery**: a seeded beam of allocations, each refined by
//!   greedy local search. Every candidate move is evaluated exactly by the
//!   evaluator and the applied move is the single best rank improvement.
//!   Move types:
//!   - single-skill moves: +1, to breakpoint (levels where the per-level
//!     stat delta changes shape), to max level, to zero;
//!   - sibling shifts on the main line (move one point between the main
//!     skill and one of its modifiers in one move);
//!   - exclusive swaps (zero the invested exclusive and plant the other);
//!   - mastery unlocks (raise the bar to the next unlock level and plant a
//!     newly unlocked skill in the same move).
//!
//!   Legality: point budget, per-skill hard caps (`max_level`; gear pushes
//!   the effective level toward `ultimate`), mastery prerequisites, the
//!   one-exclusive rule, the active-skill range, and gear requirements
//!   (checked against the candidate's own folded base).
//!
//! - **Attributes**: exhaustive enumeration of every legal distribution of
//!   the attribute budget (109 points over physique/cunning/spirit = 6105
//!   distributions at level 100), each evaluated exactly, with gear
//!   requirements checked per distribution. A global optimum by
//!   construction — it dominates the old 800-step attribute annealer.
//!
//! Both allocators are deterministic given a seed (the only randomness is
//! the seeded initial states) and are standalone components: harness
//! benchmarks them against exhaustive enumeration on small instances.

use std::collections::HashMap;
use std::time::Instant;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::search::{Baseline, Objective, RankKey};
use gd_evaluator::build::{Build, BuildResult, Evaluator, SkillFold};
use gd_evaluator::quality::BuildConstraints;
use gd_model::charsheet;
use gd_model::damage::TargetProfile;
use gd_model::skills::{ButtonClass, button_class};

/// A skill or mastery bar of the allocator's per-class tables.
struct AllocSkill {
    path: String,
    /// Index into `Build::classes` (0 or 1).
    tree: usize,
    mastery_req: u8,
    max_level: u8,
    exclusive: bool,
    /// Button-burden class; `active`'s successor.
    button: ButtonClass,
    /// Whether the skill is aimed at the ground (placement cost).
    ground_targeted: bool,
    is_mastery: bool,
    /// Levels (1-based) where the per-level stat delta changes shape: a new
    /// stat index appears or disappears in the delta vector. Level 1 is
    /// always a breakpoint (the first point). Empty for mastery bars (their
    /// breakpoints are the unlock levels).
    breakpoints: Vec<u8>,
}

/// One allocation: mastery bars + points per table skill.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AllocState {
    mastery: [u16; 2],
    points: Vec<u16>,
}

/// A candidate move: one or more (skill index, target level) changes applied
/// atomically (sibling shifts, exclusive swaps, and mastery unlocks change
/// several entries at once).
type Move = Vec<(usize, u16)>;

/// Scratch buffers reused across evaluations (the per-eval base buffer is a
/// ~60KB dense vec; the gear beam established that allocating it per call is
/// a macOS libmalloc serialization hotspot). Shared with the oracle,
/// whose per-candidate evaluations reuse the same buffers.
pub(crate) struct EvalScratch {
    pub(crate) work: Vec<f32>,
    pub(crate) dps_scratch: Vec<f32>,
    pub(crate) fold: SkillFold,
}

impl EvalScratch {
    pub(crate) fn new(len: usize) -> Self {
        Self {
            work: vec![0.0; len],
            dps_scratch: Vec::new(),
            fold: SkillFold::default(),
        }
    }
}

/// Exact skill/mastery allocator. Standalone and seeded; harness can
/// drive it directly.
pub struct SkillAllocator<'a> {
    pub ev: &'a Evaluator<'a>,
    pub constraints: &'a BuildConstraints,
    pub objective: Objective,
    pub baseline: Baseline,
    pub target: TargetProfile,
    pub main_skill: Option<&'a str>,
    pub level: u32,
    pub budget: u32,
    pub seed: u64,
    /// The two selected classes, in `Build::classes` order.
    pub classes: [u8; 2],
    /// Beam width: how many distinct allocations are refined in parallel.
    pub beam_width: usize,
    /// Rounds of (local improvement + beam trim).
    pub max_rounds: usize,
    /// Maximum improving moves applied per state per round.
    pub improvements_per_round: usize,
    /// Refinement mode: restrict candidate scans to the main line, invested
    /// skills, exclusives, and toggles (used for the later coordinate passes
    /// when the allocation from the first pass is already close).
    pub refine: bool,
    /// Optional hard cap used by deterministic gear-repair callers.
    pub eval_limit: Option<u64>,
    pub telemetry: Option<std::sync::Arc<std::sync::Mutex<crate::search::SearchTelemetry>>>,
}

impl<'a> SkillAllocator<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ev: &'a Evaluator<'a>,
        constraints: &'a BuildConstraints,
        objective: Objective,
        baseline: Baseline,
        target: TargetProfile,
        main_skill: Option<&'a str>,
        level: u32,
        budget: u32,
        seed: u64,
        classes: [u8; 2],
    ) -> Self {
        Self {
            ev,
            constraints,
            objective,
            baseline,
            target,
            main_skill,
            level,
            budget,
            seed,
            classes,
            beam_width: 6,
            max_rounds: 8,
            improvements_per_round: 3,
            refine: false,
            eval_limit: None,
            telemetry: None,
        }
    }

    pub fn with_telemetry(
        mut self,
        telemetry: std::sync::Arc<std::sync::Mutex<crate::search::SearchTelemetry>>,
    ) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    fn record_rejection(&self, reason: &'static str) {
        if let Some(telemetry) = &self.telemetry {
            crate::search::record_shared_pre_evaluation_rejection(telemetry, reason);
        }
    }

    /// Allocate `budget` points over the two mastery bars and their skills,
    /// starting from `start`'s current allocation (mastery + skills).
    /// Deterministic given `self.seed`; the beam stops at the deadline with
    /// the best allocation found so far.
    pub fn allocate(&self, start: &Build, evals: &mut u64, deadline: Instant) -> Build {
        self.allocate_inner(start, evals, Some(deadline))
    }

    /// Allocate without a wall-clock cutoff. The finite beam and fixed move
    /// sets make this path deterministic for repeated inputs.
    pub fn allocate_unbounded(&self, start: &Build, evals: &mut u64) -> Build {
        self.allocate_inner(start, evals, None)
    }

    fn allocate_inner(&self, start: &Build, evals: &mut u64, deadline: Option<Instant>) -> Build {
        let alloc_start = Instant::now();
        let table = self.table();
        if let Some(telemetry) = &self.telemetry {
            crate::search::record_shared_initializer_pool(telemetry, "skills.raw", table.len());
        }
        let base_const = self.base_const(start);
        let mut scratch = EvalScratch::new(self.ev.vocab.len());
        let mut beam = self.initial_states(start, &table);
        if let Some(telemetry) = &self.telemetry {
            crate::search::record_shared_initializer_pool(
                telemetry,
                "skills.initial_states",
                beam.len(),
            );
        }
        let mut round = 0;
        while round < self.max_rounds {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let mut next: Vec<AllocState> = Vec::with_capacity(beam.len());
            for st in &beam {
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    break;
                }
                let mut s = st.clone();
                self.improve(
                    &table,
                    &base_const,
                    &mut s,
                    start,
                    &mut scratch,
                    evals,
                    deadline,
                );
                next.push(s);
            }
            if let Some(telemetry) = &self.telemetry {
                crate::search::record_shared_initializer_pool(
                    telemetry,
                    "skills.candidates",
                    next.len(),
                );
            }
            self.sort_and_trim(&table, &base_const, &mut next, start, &mut scratch, evals);
            if let Some(telemetry) = &self.telemetry {
                crate::search::record_shared_initializer_pool(
                    telemetry,
                    "skills.retained",
                    next.len(),
                );
            }
            let unchanged = next.len() == beam.len()
                && next.iter().zip(beam.iter()).all(|(a, b)| a == b)
                && next.iter().all(|s| self.spent(s) >= self.budget);
            beam = next;
            round += 1;
            if unchanged {
                break;
            }
        }
        let best = beam
            .into_iter()
            .next()
            .unwrap_or_else(|| state_of(start, &table));
        let mut build = self.state_build(start, &best, &table);
        self.polish(
            &table,
            &base_const,
            &mut build,
            start,
            &mut scratch,
            evals,
            deadline,
        );
        self.fill_to_budget(&mut build, evals, deadline);
        if gd_evaluator::build::dbg_enabled() {
            eprintln!(
                "[allocator] skills took {:.2}s, {} evals, beam {}",
                alloc_start.elapsed().as_secs_f64(),
                *evals,
                self.beam_width
            );
        }
        build
    }

    /// Final redistribution polish on the best state: when the budget is
    /// full and no single-skill move improves the rank (the classic
    /// full-budget local-optimum stall), evaluate zero-and-shift moves
    /// (empty one invested skill and pour the freed points into another) and
    /// apply the best improving one, then re-run the improvement loop.
    /// Bounded stall count; the beam's per-round scans stay cheap.
    #[allow(clippy::too_many_arguments)]
    fn polish(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        build: &mut Build,
        start: &Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
        deadline: Option<Instant>,
    ) {
        for _ in 0..4 {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let mut state = state_of(build, table);
            let improved = self.improve(
                table, base_const, &mut state, start, scratch, evals, deadline,
            );
            *build = self.state_build(start, &state, table);
            if !improved && self.spent(&state) >= self.budget {
                let cur = self.rank_state(table, base_const, &state, build, scratch, evals);
                let mv = self.scan_redistribute(
                    table, base_const, &state, cur, build, scratch, evals, deadline,
                );
                let Some(mv) = mv else {
                    break;
                };
                apply_move(&mut state, table, &mv);
                apply_move_to_build(build, table, &mv);
            } else if !improved {
                break;
            }
        }
    }

    /// Zero-and-shift moves: empty an invested skill (at least two points)
    /// and pour up to that many points into another skill at a candidate
    /// level. Only meaningful at the full-budget stall, so this scan is
    /// deliberately separate from the per-round candidate scan.
    #[allow(clippy::too_many_arguments)]
    fn scan_redistribute(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        state: &AllocState,
        cur_rank: RankKey,
        cand: &mut Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
        deadline: Option<Instant>,
    ) -> Option<Move> {
        let mut moves: Vec<Move> = Vec::new();
        let (active_count, rotation_count, ground_count, _) = button_counts(table, state);
        let max_active = self.constraints.actives_range.map(|(_, m)| m);
        let max_rotation = self.constraints.max_rotation_buttons;
        let max_ground = self.constraints.max_ground_targeted;
        let exclusives: Vec<usize> = table
            .iter()
            .enumerate()
            .filter(|(i, t)| t.exclusive && state.points[*i] > 0)
            .map(|(i, _)| i)
            .collect();
        for (si, st) in table.iter().enumerate() {
            let src_pts = if st.is_mastery {
                state.mastery[st.tree]
            } else {
                state.points[si]
            };
            if src_pts == 0 {
                continue;
            }
            for (ti, tt) in table.iter().enumerate() {
                if ti == si {
                    continue;
                }
                let t_pts = if tt.is_mastery {
                    state.mastery[tt.tree]
                } else {
                    state.points[ti]
                };
                let t_cap = u16::from(tt.max_level);
                if t_pts >= t_cap {
                    continue;
                }
                if !tt.is_mastery {
                    if state.mastery[tt.tree] < u16::from(tt.mastery_req) {
                        continue;
                    }
                    // Zeroing a mastery bar that gates the target skill would
                    // leave the target's prerequisite unmet.
                    if st.is_mastery && st.tree == tt.tree && tt.mastery_req > 0 {
                        continue;
                    }
                    if tt.exclusive && !exclusives.is_empty() && !exclusives.contains(&ti) {
                        continue;
                    }
                    if tt.button.is_legacy_active()
                        && t_pts == 0
                        && max_active.is_some_and(|max| active_count >= max)
                    {
                        continue;
                    }
                    if tt.button == ButtonClass::Rotation
                        && t_pts == 0
                        && max_rotation.is_some_and(|max| rotation_count >= max)
                    {
                        continue;
                    }
                    if tt.ground_targeted
                        && t_pts == 0
                        && max_ground.is_some_and(|max| ground_count >= max)
                    {
                        continue;
                    }
                }
                let mut levels = vec![t_pts + 1, t_cap];
                // The target may rise by at most the number of freed points;
                // the exact-shift level (t_pts + freed) pours everything into
                // one target and is what lets a full-budget state restructure
                // in a single move.
                if t_pts + src_pts <= t_cap {
                    levels.push(t_pts + src_pts);
                }
                levels.retain(|&l| l > t_pts && l <= t_cap && l - t_pts <= src_pts);
                levels.sort_unstable();
                levels.dedup();
                for l in &levels {
                    moves.push(vec![(si, 0), (ti, *l)]);
                }
                // Active sources keep their button: shift all but one point
                // so the actives floor is not dropped by the source's zero.
                // A required movement skill is kept the same way.
                if !st.is_mastery
                    && (st.button.is_legacy_active()
                        || (self.constraints.require_movement_skill
                            && st.button == ButtonClass::Movement))
                    && src_pts >= 2
                {
                    for l in levels.iter().copied().filter(|&l| l - t_pts < src_pts) {
                        moves.push(vec![(si, 1), (ti, l)]);
                    }
                }
            }
        }
        let mut best: Option<Move> = None;
        let mut best_rank = cur_rank;
        for mv in moves {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let r = self.eval_move(table, base_const, state, &mv, cand, scratch, evals);
            if r > best_rank {
                best_rank = r;
                best = Some(mv);
            }
        }
        best
    }

    /// Rank every state, sort by rank desc (tie-break: spent desc, state
    /// key), deduplicate, and trim to the beam width.
    fn sort_and_trim(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        states: &mut Vec<AllocState>,
        start: &Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
    ) {
        let mut scored: Vec<(AllocState, RankKey)> = states
            .drain(..)
            .map(|st| {
                let cand = self.state_build(start, &st, table);
                let r = self.rank_state(table, base_const, &st, &cand, scratch, evals);
                (st, r)
            })
            .collect();
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| self.spent(&b.0).cmp(&self.spent(&a.0)))
                .then_with(|| state_key(&a.0).cmp(&state_key(&b.0)))
        });
        scored.dedup_by(|a, b| a.0 == b.0);
        states.extend(scored.into_iter().take(self.beam_width).map(|(st, _)| st));
    }

    /// Per-class skill/mastery tables for the selected classes, in a
    /// deterministic (tree, path) order.
    fn table(&self) -> Vec<AllocSkill> {
        let mut out = Vec::new();
        for (ci, &class) in self.classes.iter().enumerate() {
            let tree = self.ev.tree(class);
            out.push(AllocSkill {
                path: tree.mastery.path.clone(),
                tree: ci,
                mastery_req: 0,
                max_level: tree.mastery.max_level.min(50),
                exclusive: false,
                button: ButtonClass::NotButton,
                ground_targeted: false,
                is_mastery: true,
                breakpoints: Vec::new(),
            });
            let mut skills: Vec<&gd_model::skills::Skill> = tree.skills.iter().collect();
            skills.sort_by(|a, b| a.path.cmp(&b.path));
            for skill in skills {
                if skill.max_level == 0 || skill.mastery_req > 50 {
                    continue;
                }
                out.push(AllocSkill {
                    path: skill.path.clone(),
                    tree: ci,
                    mastery_req: skill.mastery_req,
                    max_level: skill.max_level,
                    exclusive: skill.exclusive,
                    button: button_class(skill),
                    ground_targeted: skill.clear_meta.ground_targeted || skill.targeting_mode_point,
                    is_mastery: false,
                    breakpoints: self.breakpoints(skill),
                });
            }
        }
        out
    }

    /// Levels where the per-level stat delta changes shape: the nonzero
    /// stat-index set of delta(L) differs from delta(L-1). Level 1 is always
    /// included (the first point). Levels beyond the last stat array are
    /// never breakpoints (the stats are constant there).
    fn breakpoints(&self, skill: &gd_model::skills::Skill) -> Vec<u8> {
        let stats = &skill.level_stats;
        let n = stats.len().min(skill.max_level as usize);
        let mut out = vec![1u8];
        let mut prev: Vec<u16> = Vec::new();
        for l in 1..n {
            let mut delta: Vec<u16> = Vec::new();
            let cur = &stats[l];
            let mut prev_map: HashMap<u16, f32> = HashMap::new();
            for &(i, v) in &stats[l - 1] {
                if v.abs() > 1e-6 {
                    prev_map.insert(i, v);
                }
            }
            for &(i, v) in cur {
                if (v - prev_map.get(&i).copied().unwrap_or(0.0)).abs() > 1e-6 {
                    delta.push(i);
                }
            }
            for (&i, &v) in &prev_map {
                if !cur.iter().any(|&(ci, _)| ci == i) && v.abs() > 1e-6 {
                    delta.push(i);
                }
            }
            delta.sort_unstable();
            if delta != prev {
                out.push((l + 1) as u8);
                prev = delta;
            }
        }
        out
    }

    /// The character/gear/set/devotion part of the evaluation base, which is
    /// constant across skill allocations of the same build.
    fn base_const(&self, start: &Build) -> Vec<f32> {
        let mut base = vec![0.0; self.ev.vocab.len()];
        let cfg =
            charsheet::CharConfig::from_allocations(self.level, start.attributes, start.mastery);
        charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
        self.ev.fold_gear(&mut base, &mut [], start);
        self.ev.fold_sets(&mut base, &mut [], start);
        self.ev.fold_devotions(&mut base, &mut [], start);
        base
    }

    fn spent(&self, s: &AllocState) -> u32 {
        u32::from(s.mastery[0])
            + u32::from(s.mastery[1])
            + s.points.iter().map(|&p| u32::from(p)).sum::<u32>()
    }

    /// Initial beam states: the input allocation, the main-line skeleton,
    /// the empty allocation, and seeded random variants. Deterministic given
    /// `self.seed`; `start` differs per search restart (random_init).
    fn initial_states(&self, start: &Build, table: &[AllocSkill]) -> Vec<AllocState> {
        let mut out: Vec<AllocState> = Vec::new();
        let mut push = |s: AllocState| {
            if !out.contains(&s) {
                out.push(s);
            }
        };
        // A: the current allocation, clamped to legality and the budget.
        let mut a = state_of(start, table);
        let mut over = self.spent(&a).saturating_sub(self.budget);
        for i in (0..table.len()).rev() {
            if over == 0 {
                break;
            }
            let take = a.points[i].min(over as u16);
            a.points[i] -= take;
            over -= u32::from(take);
        }
        for m in [1usize, 0] {
            if over == 0 {
                break;
            }
            let take = a.mastery[m].min(over as u16);
            a.mastery[m] -= take;
            over -= u32::from(take);
        }
        push(a);

        // B: the main-line skeleton: mastery at each tree's top unlock
        // level, main skill + modifiers at max level, no other skills.
        let mut b = AllocState {
            mastery: [0, 0],
            points: vec![0; table.len()],
        };
        for (ci, &class) in self.classes.iter().enumerate() {
            let tree = self.ev.tree(class);
            let unlock = tree
                .skills
                .iter()
                .map(|s| s.mastery_req)
                .max()
                .unwrap_or(0)
                .min(50);
            b.mastery[ci] = u16::from(unlock);
        }
        if let Some(ms) = self.main_skill
            && let Some(sk) = self.ev.find_skill(ms)
        {
            let mut targets = vec![ms.to_string()];
            targets.extend(sk.modifiers.iter().cloned());
            for t in targets {
                if let Some(i) = table.iter().position(|e| e.path == t) {
                    b.points[i] = u16::from(table[i].max_level);
                }
            }
        }
        if self.spent(&b) <= self.budget {
            push(b);
        }

        // C: the empty allocation (lets the beam discover builds the
        // skeleton cannot reach).
        push(AllocState {
            mastery: [0, 0],
            points: vec![0; table.len()],
        });

        // D..: seeded random variants: main line at max, random mastery,
        // seeded sprinkles.
        let mut rng = StdRng::seed_from_u64(self.seed);
        for _ in 0..4 {
            let mut s = AllocState {
                mastery: [rng.gen_range(35..=50), rng.gen_range(35..=50)],
                points: vec![0; table.len()],
            };
            if let Some(ms) = self.main_skill
                && let Some(sk) = self.ev.find_skill(ms)
            {
                let mut targets = vec![ms.to_string()];
                targets.extend(sk.modifiers.iter().cloned());
                for t in targets {
                    if let Some(i) = table.iter().position(|e| e.path == t) {
                        s.points[i] = u16::from(table[i].max_level);
                    }
                }
            }
            for _ in 0..24 {
                if self.spent(&s) >= self.budget {
                    break;
                }
                let i = rng.gen_range(0..table.len());
                let t = &table[i];
                if t.is_mastery {
                    if s.mastery[t.tree] < u16::from(t.max_level) && s.mastery[t.tree] < 50 {
                        s.mastery[t.tree] += 1;
                    }
                } else if s.points[i] < u16::from(t.max_level)
                    && s.mastery[t.tree] >= u16::from(t.mastery_req)
                {
                    s.points[i] += 1;
                }
            }
            if self.spent(&s) <= self.budget {
                push(s);
            }
        }
        out
    }

    /// Next mastery level that unlocks a skill of the given class (classes
    /// index 0 or 1), above `m`.
    fn next_unlock_level(&self, ci: usize, m: u8) -> Option<u8> {
        let tree = self.ev.tree(self.classes[ci]);
        tree.skills
            .iter()
            .map(|s| s.mastery_req)
            .filter(|&r| r > m && r <= 50)
            .min()
    }

    /// Candidate moves for one state, in a deterministic order. Every move
    /// is budget-checked. Levels are 1-based for skills (0 = zero-out); for
    /// mastery bars the level is the target bar height.
    fn candidate_moves(&self, table: &[AllocSkill], s: &AllocState) -> Vec<Move> {
        // Refinement mode restricts the scan to the skills that matter for a
        // mature allocation: the main line, exclusives, toggles, and every
        // currently invested skill (plus the mastery bars, which gate
        // unlocks). Off-the-main-line skills with zero points are only
        // revisited by a full pass.
        let main_line: Vec<usize> = if self.refine {
            let mut line: Vec<usize> = Vec::new();
            if let Some(ms) = self.main_skill
                && let Some(sk) = self.ev.find_skill(ms)
            {
                let mut targets = vec![ms.to_string()];
                targets.extend(sk.modifiers.iter().cloned());
                line.extend(
                    targets
                        .iter()
                        .filter_map(|p| table.iter().position(|e| e.path == *p)),
                );
            }
            line.extend(
                table
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| t.exclusive || t.button.is_button() || s.points[*i] > 0)
                    .map(|(i, _)| i),
            );
            line
        } else {
            Vec::new()
        };
        let mut moves: Vec<Move> = Vec::new();
        let (active_count, rotation_count, ground_count, _) = button_counts(table, s);
        let max_active = self.constraints.actives_range.map(|(_, m)| m);
        let max_rotation = self.constraints.max_rotation_buttons;
        let max_ground = self.constraints.max_ground_targeted;
        let exclusives: Vec<usize> = table
            .iter()
            .enumerate()
            .filter(|(i, t)| t.exclusive && s.points[*i] > 0)
            .map(|(i, _)| i)
            .collect();
        let spent = self.spent(s);
        let remaining = self.budget.saturating_sub(spent) as u16;
        for (i, t) in table.iter().enumerate() {
            if self.refine && !t.is_mastery && !main_line.contains(&i) {
                self.record_rejection("skill_refine_scope");
                continue;
            }
            if t.is_mastery {
                let m = s.mastery[t.tree];
                if m >= u16::from(t.max_level) {
                    self.record_rejection("skill_mastery_cap");
                    continue;
                }
                if remaining >= 1 {
                    moves.push(vec![(i, m + 1)]);
                }
                if let Some(u) = self.next_unlock_level(t.tree, m as u8)
                    && u16::from(u) > m
                    && u16::from(u) <= u16::from(t.max_level)
                    && u16::from(u) - m <= remaining
                {
                    moves.push(vec![(i, u16::from(u))]);
                }
                if u16::from(t.max_level) - m <= remaining {
                    moves.push(vec![(i, u16::from(t.max_level))]);
                }
                continue;
            }
            let p = s.points[i];
            if p == 0 && s.mastery[t.tree] < u16::from(t.mastery_req) {
                self.record_rejection("skill_mastery_requirement");
                continue;
            }
            if p >= 2
                || (p > 0
                    && (t.button.is_legacy_active()
                        || (self.constraints.require_movement_skill
                            && t.button == ButtonClass::Movement)))
            {
                moves.push(vec![(i, 0)]);
            }
            if p >= u16::from(t.max_level) || remaining == 0 {
                self.record_rejection(if remaining == 0 {
                    "skill_point_budget"
                } else {
                    "skill_rank_cap"
                });
                continue;
            }
            let mut levels: Vec<u16> = Vec::new();
            let mut push_level = |l: u16| {
                if l > p
                    && l <= u16::from(t.max_level)
                    && l - p <= remaining
                    && !levels.contains(&l)
                {
                    levels.push(l);
                }
            };
            push_level(p + 1);
            for &bp in &t.breakpoints {
                push_level(u16::from(bp));
            }
            push_level(u16::from(t.max_level));
            levels.sort_unstable();
            for l in levels {
                if t.button.is_legacy_active()
                    && p == 0
                    && max_active.is_some_and(|max| active_count >= max)
                {
                    self.record_rejection("skill_active_button_limit");
                    break;
                }
                if t.button == ButtonClass::Rotation
                    && p == 0
                    && max_rotation.is_some_and(|max| rotation_count >= max)
                {
                    self.record_rejection("skill_rotation_button_limit");
                    break;
                }
                if t.ground_targeted && p == 0 && max_ground.is_some_and(|max| ground_count >= max)
                {
                    self.record_rejection("skill_ground_button_limit");
                    break;
                }
                if t.exclusive && !exclusives.is_empty() {
                    self.record_rejection("skill_exclusive_conflict");
                    break;
                }
                moves.push(vec![(i, l)]);
            }
        }
        // Sibling shifts on the main line: move one point between the main
        // skill and one of its modifiers in a single move.
        // Exclusive swaps: zero the invested exclusive and plant the other.
        if let Some(ms) = self.main_skill
            && let Some(sk) = self.ev.find_skill(ms)
        {
            let mut line: Vec<String> = vec![ms.to_string()];
            line.extend(sk.modifiers.iter().cloned());
            let line: Vec<usize> = line
                .iter()
                .filter_map(|p| table.iter().position(|e| e.path == *p))
                .collect();
            for &a in &line {
                for &b in &line {
                    if a == b || s.points[a] == 0 || s.points[b] >= u16::from(table[b].max_level) {
                        continue;
                    }
                    if table[b].exclusive && !exclusives.is_empty() && !exclusives.contains(&b) {
                        continue;
                    }
                    if table[b].button.is_legacy_active()
                        && s.points[b] == 0
                        && max_active.is_some_and(|max| active_count >= max)
                    {
                        continue;
                    }
                    if table[b].button == ButtonClass::Rotation
                        && s.points[b] == 0
                        && max_rotation.is_some_and(|max| rotation_count >= max)
                    {
                        continue;
                    }
                    if table[b].ground_targeted
                        && s.points[b] == 0
                        && max_ground.is_some_and(|max| ground_count >= max)
                    {
                        continue;
                    }
                    moves.push(vec![(a, s.points[a] - 1), (b, s.points[b] + 1)]);
                }
            }
            if let Some(&e_cur) = exclusives.first() {
                for (i, t) in table.iter().enumerate() {
                    if t.exclusive
                        && i != e_cur
                        && s.mastery[t.tree] >= u16::from(t.mastery_req)
                        && u16::from(t.max_level) <= remaining
                    {
                        moves.push(vec![(e_cur, 0), (i, u16::from(t.max_level))]);
                    }
                }
            }
        }
        // Mastery unlock chains: raise a bar to the next unlock level and
        // plant a newly unlocked skill at its max level in one move.
        for ci in 0..2 {
            let m = s.mastery[ci];
            if m >= 50 {
                continue;
            }
            let Some(u) = self.next_unlock_level(ci, m as u8) else {
                continue;
            };
            let Some(mastery_idx) = table.iter().position(|e| e.is_mastery && e.tree == ci) else {
                continue;
            };
            for (i, t) in table.iter().enumerate() {
                if t.tree != ci || t.is_mastery || t.mastery_req as u16 != u16::from(u) {
                    continue;
                }
                if t.exclusive && !exclusives.is_empty() {
                    continue;
                }
                if t.button.is_legacy_active() && max_active.is_some_and(|max| active_count >= max)
                {
                    continue;
                }
                if t.button == ButtonClass::Rotation
                    && max_rotation.is_some_and(|max| rotation_count >= max)
                {
                    continue;
                }
                if t.ground_targeted && max_ground.is_some_and(|max| ground_count >= max) {
                    continue;
                }
                let net = (u16::from(u) - m) + u16::from(t.max_level);
                if net <= remaining {
                    moves.push(vec![
                        (mastery_idx, u16::from(u)),
                        (i, u16::from(t.max_level)),
                    ]);
                }
            }
        }
        moves
    }

    /// Greedy local improvement of one state: repeatedly evaluate every
    /// candidate move exactly and apply the best improving one, up to
    /// `improvements_per_round` moves. Returns whether anything changed.
    #[allow(clippy::too_many_arguments)]
    fn improve(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        state: &mut AllocState,
        start: &Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
        deadline: Option<Instant>,
    ) -> bool {
        let mut cand = self.state_build(start, state, table);
        let mut changed = false;
        for _ in 0..self.improvements_per_round {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let cur_rank = self.rank_state(table, base_const, state, &cand, scratch, evals);
            let Some(mv) = self.scan_best(
                table, base_const, state, cur_rank, &mut cand, scratch, evals, deadline,
            ) else {
                break;
            };
            apply_move(state, table, &mv);
            apply_move_to_build(&mut cand, table, &mv);
            changed = true;
        }
        changed
    }

    fn rank_state(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        state: &AllocState,
        cand: &Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
    ) -> RankKey {
        if self.eval_limit.is_some_and(|limit| *evals >= limit) {
            self.record_rejection("skill_eval_budget");
            return (0, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        }
        let results = self.eval_state(table, base_const, state, cand, scratch, evals);
        self.rank_results(results, &scratch.work, cand)
    }

    /// Rank an evaluated state: the ensemble rank (per-profile scores
    /// with the robustness/clear deficits folded into the constraint report)
    /// when an ensemble objective is configured, else the single-target
    /// lexicographic rank.
    fn rank_results(&self, results: Vec<BuildResult>, base: &[f32], cand: &Build) -> RankKey {
        match &self.objective {
            Objective::Ensemble(_) | Objective::Clear(_) => {
                ensemble_rank(&self.objective, self.constraints, results, &self.ev.cache)
            }
            Objective::Survival(_) => survival_rank(
                &self.objective,
                self.constraints,
                results,
                base,
                cand,
                self.ev,
            ),
            Objective::Diverse(sc) => {
                diverse_rank(sc, self.constraints, results, base, cand, self.ev)
            }
            Objective::Dps | Objective::Balanced { .. } => rank_build(
                &self.objective,
                &self.baseline,
                self.constraints,
                &results[0],
                &self.ev.cache,
            ),
        }
    }

    /// Evaluate one candidate move exactly and return its rank. Mutates
    /// `cand` to mirror the move and restores it afterwards.
    #[allow(clippy::too_many_arguments)]
    fn eval_move(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        state: &AllocState,
        mv: &Move,
        cand: &mut Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
    ) -> RankKey {
        let prev_mastery = cand.mastery;
        let mut prev_points: Vec<(usize, Option<u8>)> = Vec::new();
        for &(i, _) in mv {
            if !table[i].is_mastery {
                prev_points.push((i, cand.skills.points.get(&table[i].path).copied()));
            }
        }
        let mut cand_state = state.clone();
        apply_move(&mut cand_state, table, mv);
        apply_move_to_build(cand, table, mv);
        let r = self.rank_state(table, base_const, &cand_state, cand, scratch, evals);
        cand.mastery = prev_mastery;
        for (i, prev) in prev_points {
            match prev {
                Some(p) => {
                    cand.skills.points.insert(table[i].path.clone(), p);
                }
                None => {
                    cand.skills.points.remove(&table[i].path);
                }
            }
        }
        r
    }

    /// Scan every candidate move of `state`, evaluating each exactly; return
    /// the best move that strictly improves `cur_rank`.
    #[allow(clippy::too_many_arguments)]
    fn scan_best(
        &self,
        table: &[AllocSkill],
        base_const: &[f32],
        state: &AllocState,
        cur_rank: RankKey,
        cand: &mut Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
        deadline: Option<Instant>,
    ) -> Option<Move> {
        let mut best: Option<Move> = None;
        let mut best_rank = cur_rank;
        for mv in self.candidate_moves(table, state) {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let r = self.eval_move(table, base_const, state, &mv, cand, scratch, evals);
            if r > best_rank {
                best_rank = r;
                best = Some(mv);
            }
        }
        best
    }

    /// Full exact evaluation of a state: pre-folded base + the candidate's
    /// mastery bars and sheet skills, then the DPS pipeline per target.
    /// One result per ensemble profile when an ensemble objective is
    /// configured (the single stat fold is shared, matching the search's
    /// `evaluate_targets`), else the single configured target.
    fn eval_state(
        &self,
        _table: &[AllocSkill],
        base_const: &[f32],
        _state: &AllocState,
        cand: &Build,
        scratch: &mut EvalScratch,
        evals: &mut u64,
    ) -> Vec<BuildResult> {
        if let Some(telemetry) = &self.telemetry {
            crate::search::observe_shared_proposal_hash(telemetry, self.ev, cand);
        }
        scratch.work.copy_from_slice(base_const);
        let fold = self.ev.fold_skills_scoped(&mut scratch.work, &mut [], cand);
        scratch.fold = fold;
        *evals += 1;
        self.ev.cache.record_allocator_probe();
        match survival_targets(&self.objective) {
            Some(targets) => self.ev.score_targets_with_sets(
                &scratch.work,
                &[],
                cand,
                &targets,
                &scratch.fold.combat_stats,
                &mut scratch.dps_scratch,
            ),
            None => match ensemble_targets(&self.objective) {
                Some(targets) => self.ev.score_targets_with_sets(
                    &scratch.work,
                    &[],
                    cand,
                    &targets,
                    &scratch.fold.combat_stats,
                    &mut scratch.dps_scratch,
                ),
                None => match &self.objective {
                    // the scalarized chains evaluate the configured
                    // target plus the default ensemble profiles and (when the
                    // scalarization reads survival) the default scenario
                    // outgoing targets — the same union the whole-build eval
                    // uses, so the allocator's fast path ranks by the chain's
                    // own scalarization.
                    Objective::Diverse(sc) => {
                        let mut targets: Vec<TargetProfile> = vec![self.target];
                        if sc.uses_clear() {
                            let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
                            targets.extend(ecfg.profiles.iter().map(|p| p.target));
                        }
                        if sc.uses_survival() {
                            let scfg = sc.survival_config.clone().unwrap_or_default();
                            targets.extend(
                                scfg.scenarios
                                    .iter()
                                    .filter_map(|s| gd_survival::Scenario::preset(s.name))
                                    .map(|s| s.outgoing),
                            );
                        }
                        self.ev.score_targets_with_sets(
                            &scratch.work,
                            &[],
                            cand,
                            &targets,
                            &scratch.fold.combat_stats,
                            &mut scratch.dps_scratch,
                        )
                    }
                    _ => vec![self.ev.score_target_with_sets(
                        &scratch.work,
                        &[],
                        cand,
                        &self.target,
                        &scratch.fold.combat_stats,
                        &mut scratch.dps_scratch,
                    )],
                },
            },
        }
    }

    /// Materialize a `Build` from an allocation (gear/devotions/attributes
    /// come from `start`).
    fn state_build(&self, start: &Build, state: &AllocState, table: &[AllocSkill]) -> Build {
        let mut b = start.clone();
        b.mastery = state.mastery;
        b.skills.points.clear();
        for (i, t) in table.iter().enumerate() {
            if state.points[i] > 0 {
                b.skills
                    .points
                    .insert(t.path.clone(), state.points[i] as u8);
            }
        }
        b
    }

    /// Rank-guided fill of the remaining budget: at each step evaluate every
    /// legal point-spending move exactly and apply the one with the best
    /// rank (preferring improving moves; the budget must be spent, so a
    /// rank-neutral or rank-losing move is applied only when nothing
    /// improves — the least-harmful spend, and strictly better than the old
    /// pipeline's priority-ordered dump). At most `MAX_FILL_STEPS`
    /// evaluation rounds; the pipeline's `spend_remaining` covers the rest.
    fn fill_to_budget(&self, build: &mut Build, evals: &mut u64, deadline: Option<Instant>) {
        const MAX_FILL_STEPS: usize = 40;
        let table = self.table();
        let base_const = self.base_const(build);
        let mut scratch = EvalScratch::new(self.ev.vocab.len());
        let mut s = state_of(build, &table);
        let mut iterations = 0;
        while self.spent(&s) < self.budget && iterations < MAX_FILL_STEPS {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break;
            }
            let mut best: Option<(Move, RankKey)> = None;
            for mv in self
                .candidate_moves(&table, &s)
                .into_iter()
                .filter(|mv| move_spends_points(&table, &s, mv))
            {
                let r = self.eval_move(&table, &base_const, &s, &mv, build, &mut scratch, evals);
                if best.as_ref().is_none_or(|(_, br)| r > *br) {
                    best = Some((mv, r));
                }
            }
            let Some((mv, _)) = best else {
                break;
            };
            apply_move(&mut s, &table, &mv);
            apply_move_to_build(build, &table, &mv);
            iterations += 1;
        }
    }
}

/// Whether a move strictly increases the state's spent points (every change
/// raises its target above the current value). Fill applies only such moves,
/// so its loop terminates.
fn move_spends_points(table: &[AllocSkill], s: &AllocState, mv: &Move) -> bool {
    mv.iter().any(|&(i, lvl)| {
        if table[i].is_mastery {
            lvl > s.mastery[table[i].tree]
        } else {
            lvl > s.points[i]
        }
    })
}

fn state_key(s: &AllocState) -> Vec<u16> {
    let mut key = s.points.clone();
    key.extend_from_slice(&s.mastery);
    key
}

fn state_of(build: &Build, table: &[AllocSkill]) -> AllocState {
    AllocState {
        mastery: [build.mastery[0].min(50), build.mastery[1].min(50)],
        points: table
            .iter()
            .map(|t| {
                if t.is_mastery {
                    0
                } else {
                    build
                        .skills
                        .points
                        .get(&t.path)
                        .copied()
                        .unwrap_or(0)
                        .min(t.max_level) as u16
                }
            })
            .collect(),
    }
}

fn apply_move(state: &mut AllocState, table: &[AllocSkill], mv: &Move) {
    for &(i, lvl) in mv {
        if table[i].is_mastery {
            state.mastery[table[i].tree] = lvl;
        } else {
            state.points[i] = lvl;
        }
    }
}

fn apply_move_to_build(build: &mut Build, table: &[AllocSkill], mv: &Move) {
    for &(i, lvl) in mv {
        if table[i].is_mastery {
            build.mastery[table[i].tree] = lvl;
        } else if lvl > 0 {
            build.skills.points.insert(table[i].path.clone(), lvl as u8);
        } else {
            build.skills.points.remove(&table[i].path);
        }
    }
}

/// Exact attribute allocator: exhaustive enumeration of every legal
/// distribution of the attribute budget, each evaluated by the evaluator
/// with gear requirements checked against the candidate's folded base.
pub struct AttributeAllocator<'a> {
    pub ev: &'a Evaluator<'a>,
    pub constraints: &'a BuildConstraints,
    pub objective: Objective,
    pub baseline: Baseline,
    pub target: TargetProfile,
    pub main_skill: Option<&'a str>,
    pub level: u32,
    /// Point budget override ( benchmark instances). `None` keeps the
    /// level-derived budget (109 at level 100).
    pub budget: Option<u32>,
    /// Optional hard cap for deterministic callers with an external budget.
    pub eval_limit: Option<u64>,
    /// Optional absolute deadline for bounded composed repairs.
    pub deadline: Option<Instant>,
    pub telemetry: Option<std::sync::Arc<std::sync::Mutex<crate::search::SearchTelemetry>>>,
}

impl<'a> AttributeAllocator<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ev: &'a Evaluator<'a>,
        constraints: &'a BuildConstraints,
        objective: Objective,
        baseline: Baseline,
        target: TargetProfile,
        main_skill: Option<&'a str>,
        level: u32,
    ) -> Self {
        Self {
            ev,
            constraints,
            objective,
            baseline,
            target,
            main_skill,
            level,
            budget: None,
            eval_limit: None,
            deadline: None,
            telemetry: None,
        }
    }

    /// Enumerate every (physique, cunning, spirit) distribution that spends
    /// the full attribute budget, evaluate each exactly, and return the best
    /// one whose equipped gear requirements are met.
    pub fn allocate(&self, start: &Build, evals: &mut u64) -> Build {
        let budget = self
            .budget
            .unwrap_or_else(|| charsheet::attribute_points_total(self.level));
        if let Some(telemetry) = &self.telemetry {
            let combinations = (budget as usize + 1) * (budget as usize + 2) / 2;
            crate::search::record_shared_initializer_pool(
                telemetry,
                "attributes.raw",
                combinations,
            );
        }
        let mut base_const = vec![0.0; self.ev.vocab.len()];
        self.ev.fold_gear(&mut base_const, &mut [], start);
        self.ev.fold_sets(&mut base_const, &mut [], start);
        let fold = self.ev.fold_skills_scoped(&mut base_const, &mut [], start);
        self.ev.fold_devotions(&mut base_const, &mut [], start);
        let mut scratch = EvalScratch::new(self.ev.vocab.len());
        let mut best = start.clone();
        let mut best_rank: Option<RankKey> = None;
        let mut retained = 0usize;
        for p in 0..=budget {
            for c in 0..=(budget - p) {
                if self
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    if let Some(telemetry) = &self.telemetry {
                        crate::search::record_shared_pre_evaluation_rejection(
                            telemetry,
                            "allocator_deadline",
                        );
                    }
                    return best;
                }
                let s = budget - p - c;
                let mut cand = start.clone();
                cand.attributes = [p as u16, c as u16, s as u16];
                let cfg = charsheet::CharConfig::from_allocations(
                    self.level,
                    [p as u16, c as u16, s as u16],
                    start.mastery,
                );
                scratch.work.copy_from_slice(&base_const);
                charsheet::fold_character(&mut scratch.work, self.ev.vocab, &cfg);
                if !gear_requirements_met(self.ev, &cand, &scratch.work, self.level) {
                    if let Some(telemetry) = &self.telemetry {
                        crate::search::record_shared_pre_evaluation_rejection(
                            telemetry,
                            "allocator_gear_requirements",
                        );
                    }
                    continue;
                }
                if self.eval_limit.is_some_and(|limit| *evals >= limit) {
                    if let Some(telemetry) = &self.telemetry {
                        crate::search::record_shared_initializer_pool(
                            telemetry,
                            "attributes.retained",
                            retained,
                        );
                    }
                    if let Some(telemetry) = &self.telemetry {
                        crate::search::record_shared_pre_evaluation_rejection(
                            telemetry,
                            "allocator_eval_budget",
                        );
                    }
                    return best;
                }
                retained += 1;
                *evals += 1;
                self.ev.cache.record_allocator_probe();
                if let Some(telemetry) = &self.telemetry {
                    crate::search::observe_shared_proposal_hash(telemetry, self.ev, &cand);
                }
                let r = rank_candidate(
                    &self.objective,
                    self.constraints,
                    &self.baseline,
                    &self.target,
                    &cand,
                    &fold,
                    &mut scratch,
                    self.ev,
                );
                if best_rank.is_none_or(|br| r > br) {
                    best_rank = Some(r);
                    best = cand;
                }
            }
        }
        if let Some(telemetry) = &self.telemetry {
            crate::search::record_shared_initializer_pool(
                telemetry,
                "attributes.retained",
                retained,
            );
        }
        best
    }
}

/// Rank one fully evaluated candidate: the ensemble / survival rank
/// when those objectives are configured, else the single-target
/// lexicographic rank. The candidate's base must already be folded into
/// `scratch.work` (the `score_*_with_sets` paths read it directly). Shared
/// by the attribute allocator and the joint attrs+gear oracle, so both
/// rank identical states identically.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rank_candidate(
    objective: &Objective,
    constraints: &BuildConstraints,
    baseline: &Baseline,
    target: &TargetProfile,
    cand: &Build,
    fold: &SkillFold,
    scratch: &mut EvalScratch,
    ev: &Evaluator,
) -> RankKey {
    match survival_targets(objective) {
        Some(targets) => {
            let results = ev.score_targets_with_sets(
                &scratch.work,
                &[],
                cand,
                &targets,
                &fold.combat_stats,
                &mut scratch.dps_scratch,
            );
            survival_rank(objective, constraints, results, &scratch.work, cand, ev)
        }
        None => match ensemble_targets(objective) {
            Some(targets) => {
                let results = ev.score_targets_with_sets(
                    &scratch.work,
                    &[],
                    cand,
                    &targets,
                    &fold.combat_stats,
                    &mut scratch.dps_scratch,
                );
                ensemble_rank(objective, constraints, results, &ev.cache)
            }
            None => match objective {
                Objective::Diverse(sc) => {
                    let mut targets: Vec<TargetProfile> = vec![*target];
                    if sc.uses_clear() {
                        let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
                        targets.extend(ecfg.profiles.iter().map(|p| p.target));
                    }
                    if sc.uses_survival() {
                        let scfg = sc.survival_config.clone().unwrap_or_default();
                        targets.extend(
                            scfg.scenarios
                                .iter()
                                .filter_map(|s| gd_survival::Scenario::preset(s.name))
                                .map(|s| s.outgoing),
                        );
                    }
                    let results = ev.score_targets_with_sets(
                        &scratch.work,
                        &[],
                        cand,
                        &targets,
                        &fold.combat_stats,
                        &mut scratch.dps_scratch,
                    );
                    diverse_rank(sc, constraints, results, &scratch.work, cand, ev)
                }
                _ => {
                    let result = ev.score_target_with_sets(
                        &scratch.work,
                        &[],
                        cand,
                        target,
                        &fold.combat_stats,
                        &mut scratch.dps_scratch,
                    );
                    rank_build(objective, baseline, constraints, &result, &ev.cache)
                }
            },
        },
    }
}

/// Per-state button-burden counts for the move-generation ceilings:
/// (legacy active, rotation, ground-targeted, movement).
fn button_counts(table: &[AllocSkill], state: &AllocState) -> (u16, u16, u16, u16) {
    let mut legacy = 0u16;
    let mut rotation = 0u16;
    let mut ground = 0u16;
    let mut movement = 0u16;
    for (t, p) in table.iter().zip(state.points.iter()) {
        if t.is_mastery || *p == 0 {
            continue;
        }
        if t.button.is_legacy_active() {
            legacy += 1;
        }
        if t.button == ButtonClass::Rotation {
            rotation += 1;
        }
        if t.ground_targeted {
            ground += 1;
        }
        if t.button == ButtonClass::Movement {
            movement += 1;
        }
    }
    (legacy, rotation, ground, movement)
}

/// Gear item requirements (level + strength/dexterity/intelligence) checked
/// against a fully folded candidate base.
pub(crate) fn gear_requirements_met(
    ev: &Evaluator,
    build: &Build,
    base: &[f32],
    level: u32,
) -> bool {
    if build.gear.items.is_empty() {
        return true;
    }
    build.gear.items.values().all(|path| {
        ev.items
            .by_path
            .get(path)
            .and_then(|&id| ev.items.items.get(id as usize))
            .is_some_and(|item| crate::search::item_requirements_met(item, base, ev.vocab, level))
    })
}

/// Lexicographic rank used by every search/allocator decision: feasible
/// builds dominate infeasible ones; infeasible builds close constraint
/// deficits before any DPS is considered. Shared with `SearchEngine::rank`
/// so the allocator and the search score candidates identically. The DPS
/// terms include the pet-scaling pets' DPS ( model), so an allocation
/// that plants the summon ranks by its pet damage.
pub(crate) fn rank_build(
    objective: &Objective,
    baseline: &Baseline,
    constraints: &BuildConstraints,
    result: &BuildResult,
    meter: &gd_evaluator::cache::EvalCache,
) -> RankKey {
    meter.record_constraint_check();
    let report = constraints.evaluate(result);
    if report.feasible {
        let raw = match objective {
            Objective::Dps => result.dps_total(),
            Objective::Balanced {
                dps_weight,
                survival_weight,
            } => {
                let surv = survival_ratio(baseline, result);
                let dps_ratio = result.dps_total() / baseline.dps;
                dps_ratio.powf(*dps_weight) * surv.powf(*survival_weight)
            }
            Objective::Ensemble(_) | Objective::Clear(_) => {
                unreachable!("ensemble objectives route through ensemble_rank")
            }
            Objective::Survival(_) => {
                unreachable!("survival objectives route through survival_rank")
            }
            Objective::Diverse(_) => {
                unreachable!("diverse objectives route through diverse_rank")
            }
        };
        let objective =
            raw * (1.0 - 0.5 * (report.overcap_waste + report.complexity_waste)).max(0.05);
        (1, objective, report.minimum_normalized_margin, 0.0)
    } else {
        (
            0,
            -(report.violation_count as f32),
            -report.total_normalized_deficit,
            result.dps_total(),
        )
    }
}

fn survival_ratio(baseline: &Baseline, result: &BuildResult) -> f32 {
    let armor_eff = result.sheet.armor * (result.sheet.absorption / 100.0);
    let base_armor_eff = baseline.armor * (baseline.absorption / 100.0);
    let life_r = result.sheet.life / baseline.life;
    let da_r = result.sheet.da / baseline.da;
    let armor_r = armor_eff / base_armor_eff;
    (life_r * da_r * armor_r).powf(1.0 / 3.0)
}

/// The ensemble profiles' targets when the objective carries an
/// `EnsembleConfig` (both `Objective::Ensemble` and `Objective::Clear`).
pub(crate) fn ensemble_targets(objective: &Objective) -> Option<Vec<TargetProfile>> {
    match objective {
        Objective::Ensemble(cfg) | Objective::Clear(cfg) => {
            Some(cfg.profiles.iter().map(|p| p.target).collect())
        }
        Objective::Dps | Objective::Balanced { .. } | Objective::Survival(_) => None,
        Objective::Diverse(_) => None,
    }
}

/// The scenario outgoing targets when the objective is survival (the leech
/// source profiles of the scenarios).
pub(crate) fn survival_targets(objective: &Objective) -> Option<Vec<TargetProfile>> {
    match objective {
        Objective::Survival(cfg) => Some(
            cfg.scenarios
                .iter()
                .filter_map(|s| gd_survival::Scenario::preset(s.name))
                .map(|s| s.outgoing)
                .collect(),
        ),
        _ => None,
    }
}

/// ensemble rank used by the allocator passes: the per-profile results
/// are bundled exactly like `SearchEngine` bundles them (the primary
/// profile's result backs the constraint report, the robustness floor and
/// per-profile minimums and the clear floor fold in as hard violations),
/// and the aggregated score is the objective. The allocator and the search
/// therefore rank identical states identically under an ensemble objective.
fn ensemble_rank(
    objective: &Objective,
    constraints: &BuildConstraints,
    results: Vec<BuildResult>,
    meter: &gd_evaluator::cache::EvalCache,
) -> RankKey {
    let (primary, scores) = bundle_ensemble_results(objective, results);
    meter.record_constraint_check();
    let mut report = constraints.evaluate(&primary);
    let mut deficits: Vec<(f32, &str)> = Vec::new();
    if scores.floor_deficit > 0.0 {
        deficits.push((scores.floor_deficit, "floor"));
    }
    if scores.min_dps_deficit > 0.0 {
        deficits.push((scores.min_dps_deficit, "profile-min"));
    }
    if scores.clear_deficit > 0.0 {
        deficits.push((scores.clear_deficit, "clear"));
    }
    if !deficits.is_empty() {
        let target = report.total_normalized_deficit.max(1.0);
        for (deficit, _) in &deficits {
            report.violation_count += 1;
            report.total_normalized_deficit += deficit / target;
            report.minimum_normalized_margin =
                report.minimum_normalized_margin.min(-deficit / target);
        }
        report.ensemble_floor_deficit = scores.floor_deficit;
        report.ensemble_min_dps_deficit = scores.min_dps_deficit;
        report.clear_deficit = scores.clear_deficit;
        report.feasible = report.violation_count == 0;
    }
    let raw = match objective {
        Objective::Ensemble(_) => scores.aggregate,
        Objective::Clear(_) => scores.clear_aggregate,
        Objective::Dps | Objective::Balanced { .. } | Objective::Survival(_) => unreachable!(),
        Objective::Diverse(_) => unreachable!("diverse objectives route through diverse_rank"),
    };
    if report.feasible {
        (
            1,
            raw * (1.0 - 0.5 * report.overcap_waste).max(0.05),
            report.minimum_normalized_margin,
            0.0,
        )
    } else {
        (
            0,
            -(report.violation_count as f32),
            -report.total_normalized_deficit,
            raw,
        )
    }
}

/// The primary result and the computed ensemble scores of a per-profile
/// bundle (the same assembly `SearchEngine::bundle_results` performs).
fn bundle_ensemble_results(
    objective: &Objective,
    results: Vec<BuildResult>,
) -> (BuildResult, gd_evaluator::ensemble::EnsembleScores) {
    let ecfg = match objective {
        Objective::Ensemble(cfg) | Objective::Clear(cfg) => cfg,
        Objective::Dps | Objective::Balanced { .. } | Objective::Survival(_) => unreachable!(),
        Objective::Diverse(_) => unreachable!("diverse objectives route through diverse_rank"),
    };
    let primary = ecfg
        .primary_index()
        .and_then(|i| results.get(i))
        .unwrap_or(&results[0]);
    let profile_dps: Vec<f32> = results.iter().map(|r| r.dps_total()).collect();
    let profile_clear: Vec<f32> = results.iter().map(|r| r.clear.score).collect();
    let scores =
        gd_evaluator::ensemble::EnsembleScores::compute(ecfg, &profile_dps, &profile_clear);
    (primary.clone(), scores)
}

/// survival rank used by the allocator passes: the per-scenario results
/// (outgoing-target DPS, the leech source), the folded defense, and the
/// candidate's circuit breakers produce the per-scenario outcomes exactly as
/// `Evaluator::evaluate_survival` does in the whole-build path; the floor
/// deficits fold into the constraint report as hard violations and the
/// aggregated scenario score is the objective.
///
/// The allocator's fast path is static (rotation mode is a whole-build
/// concern — the scheduler runs on the final builds), so the active-buff
/// breaker windows use the static cadence here; the whole-build path uses
/// the action stream.
#[allow(clippy::too_many_arguments)]
fn survival_rank(
    objective: &Objective,
    constraints: &BuildConstraints,
    results: Vec<BuildResult>,
    base: &[f32],
    cand: &Build,
    ev: &Evaluator,
) -> RankKey {
    let cfg = match objective {
        Objective::Survival(cfg) => cfg,
        _ => unreachable!(),
    };
    let primary = results.first().expect("survival results").clone();
    let scores = survival_scores_from_results(cfg, results, base, cand, ev);
    ev.cache.record_constraint_check();
    let mut report = constraints.evaluate(&primary);
    report = apply_survival_floor_deficit(report, scores.floor_deficit);
    if report.feasible {
        (
            1,
            scores.aggregate * (1.0 - 0.5 * report.overcap_waste).max(0.05),
            report.minimum_normalized_margin,
            0.0,
        )
    } else {
        (
            0,
            -(report.violation_count as f32),
            -report.total_normalized_deficit,
            scores.aggregate,
        )
    }
}

/// The scenario scores of a state from its per-scenario outgoing-target
/// results (the survival rank's shared body; the diverse rank uses the
/// same machinery over the default scenario ensemble).
pub(crate) fn survival_scores_from_results(
    cfg: &gd_survival::SurvivalConfig,
    results: Vec<BuildResult>,
    base: &[f32],
    cand: &Build,
    ev: &Evaluator,
) -> gd_survival::SurvivalScores {
    use gd_survival::{
        PlayerDefense, Scenario, ScenarioOutcome, SustainInput, subtract_active_buff_leaks,
    };
    let sheet = gd_model::charsheet::compute_sheet_refs(base, &ev.sheet_refs);
    let mut defense = PlayerDefense::from_sheet(&sheet);
    let adjustment = cfg.difficulty.resistance_adjustment();
    for (resist, adj) in defense.resists.iter_mut().zip(adjustment) {
        *resist += adj;
    }
    let breakers = gd_survival::circuit_breakers(ev, cand, base, &sheet, None);
    subtract_active_buff_leaks(&breakers, &mut defense);

    let mut outcomes: Vec<ScenarioOutcome> = Vec::with_capacity(cfg.scenarios.len());
    for (i, spec) in cfg.scenarios.iter().enumerate() {
        let Some(scenario) = Scenario::preset(spec.name) else {
            continue;
        };
        let leech_per_sec = results
            .get(i)
            .map(|r| r.leech.health_per_second)
            .unwrap_or(0.0);
        let sustain = SustainInput {
            life_regen: defense.life_regen,
            leech_per_sec,
        };
        outcomes.push(gd_survival::evaluate_scenario(
            &scenario,
            &defense,
            sustain,
            breakers.clone(),
        ));
    }
    gd_survival::SurvivalScores::compute(cfg, outcomes)
}

/// the scalarized rank of the allocator's fast path. The results are
/// the union list `eval_state` produced (the configured target, then the
/// default ensemble's profiles, then the default scenarios' outgoing
/// targets); the scalarized score is the chain's fixed transform over the
/// eight archive dimensions, and the chain's hard floors fold into the
/// constraint report exactly like the ensemble floors. The fast path ranks
/// the same states the whole-build evaluation does under a Diverse
/// objective (the identical split, the identical floors).
#[allow(clippy::too_many_arguments)]
fn diverse_rank(
    sc: &crate::search::DiverseScalar,
    constraints: &BuildConstraints,
    results: Vec<BuildResult>,
    base: &[f32],
    cand: &Build,
    ev: &Evaluator,
) -> RankKey {
    let mut it = results.into_iter();
    let primary = it
        .next()
        .expect("diverse results carry the configured target");
    let mut values = [0.0f32; 8];
    let mut survival_floor_deficit = 0.0f32;
    values[crate::archive::Dimension::Dps as usize] = primary.dps_total();
    if sc.uses_clear() {
        let rest: Vec<BuildResult> = it.by_ref().take(8).collect();
        let profile_dps: Vec<f32> = rest.iter().map(|r| r.dps_total()).collect();
        let profile_clear: Vec<f32> = rest.iter().map(|r| r.clear.score).collect();
        let ecfg = gd_evaluator::ensemble::EnsembleConfig::default();
        let scores =
            gd_evaluator::ensemble::EnsembleScores::compute(&ecfg, &profile_dps, &profile_clear);
        values[crate::archive::Dimension::Clear as usize] = scores.clear_aggregate;
    }
    if sc.uses_survival() {
        let rest: Vec<BuildResult> = it.collect();
        let scfg = sc.survival_config.clone().unwrap_or_default();
        let scores = survival_scores_from_results(&scfg, rest, base, cand, ev);
        values[crate::archive::Dimension::Survival as usize] = scores.aggregate;
        survival_floor_deficit = scores.floor_deficit;
        let life = primary.sheet.life;
        values[crate::archive::Dimension::Burst as usize] = scores
            .outcomes
            .iter()
            .map(|o| life / o.burst_damage_percentile.max(1.0))
            .fold(f32::INFINITY, f32::min);
    }
    values[crate::archive::Dimension::Energy as usize] = (primary.sheet.energy_regen
        - primary.energy_cost_per_sec)
        / primary
            .sheet
            .energy_regen
            .max(primary.energy_cost_per_sec)
            .max(1.0);
    values[crate::archive::Dimension::Buttons as usize] =
        f32::from(primary.metrics.rotation_buttons);
    values[crate::archive::Dimension::Apm as usize] = primary.metrics.estimated_apm;
    values[crate::archive::Dimension::Farm as usize] = crate::archive::farmability_score(ev, cand);

    ev.cache.record_constraint_check();
    let mut report = constraints.evaluate(&primary);
    report = apply_survival_floor_deficit(report, survival_floor_deficit);
    let mut deficits: Vec<(f32, &str)> = Vec::new();
    if let Some(floor) = sc.survival_floor
        && values[crate::archive::Dimension::Survival as usize] < floor
    {
        deficits.push((
            sc.deficit(
                values[crate::archive::Dimension::Survival as usize],
                floor,
                crate::archive::Dimension::Survival,
            ),
            "survival-floor",
        ));
    }
    if let Some(floor) = sc.clear_floor
        && values[crate::archive::Dimension::Clear as usize] < floor
    {
        deficits.push((
            sc.deficit(
                values[crate::archive::Dimension::Clear as usize],
                floor,
                crate::archive::Dimension::Clear,
            ),
            "clear-floor",
        ));
    }
    if let Some(cap) = sc.max_buttons
        && values[crate::archive::Dimension::Buttons as usize] > cap
    {
        deficits.push((
            sc.deficit(
                values[crate::archive::Dimension::Buttons as usize],
                cap,
                crate::archive::Dimension::Buttons,
            ),
            "buttons",
        ));
    }
    if let Some(cap) = sc.max_apm
        && values[crate::archive::Dimension::Apm as usize] > cap
    {
        deficits.push((
            sc.deficit(
                values[crate::archive::Dimension::Apm as usize],
                cap,
                crate::archive::Dimension::Apm,
            ),
            "apm",
        ));
    }
    if let Some(cap) = sc.max_farm
        && values[crate::archive::Dimension::Farm as usize] > cap
    {
        deficits.push((
            sc.deficit(
                values[crate::archive::Dimension::Farm as usize],
                cap,
                crate::archive::Dimension::Farm,
            ),
            "farm",
        ));
    }
    if !deficits.is_empty() {
        let target = report.total_normalized_deficit.max(1.0);
        for (deficit, _) in &deficits {
            report.violation_count += 1;
            report.total_normalized_deficit += deficit / target;
            report.minimum_normalized_margin =
                report.minimum_normalized_margin.min(-deficit / target);
        }
        report.feasible = report.violation_count == 0;
    }
    if report.feasible {
        let raw = sc.score(&values);
        let objective =
            raw * (1.0 - 0.5 * (report.overcap_waste + report.complexity_waste)).max(0.05);
        (1, objective, report.minimum_normalized_margin, 0.0)
    } else {
        (
            0,
            -(report.violation_count as f32),
            -report.total_normalized_deficit,
            primary.dps_total(),
        )
    }
}

/// Fold per-scenario survival floors into the same report fields and hard
/// feasibility gate used by the ordinary survival rank.
fn apply_survival_floor_deficit(
    mut report: gd_evaluator::quality::ConstraintReport,
    deficit: f32,
) -> gd_evaluator::quality::ConstraintReport {
    report.survival_floor_deficit = deficit;
    if deficit > 0.0 {
        let target = report.total_normalized_deficit.max(1.0);
        report.violation_count += 1;
        report.total_normalized_deficit += deficit / target;
        report.minimum_normalized_margin = report.minimum_normalized_margin.min(-deficit / target);
        report.feasible = false;
    }
    report
}
#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::build_spec::Build;
    use gd_model::charsheet::CharConfig;
    use gd_model::damage::{self, N_TYPES};
    use gd_model::items::{Item, ItemDb, SetRecord, Slot};
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::{SparseStat, StatVocab};
    use std::collections::HashMap;
    use std::time::Duration;

    fn empty_db() -> ItemDb {
        ItemDb {
            items: vec![],
            by_path: HashMap::new(),
            augments: vec![],
            components: vec![],
            prefixes: vec![],
            suffixes: vec![],
            relic_bonuses: vec![],
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        }
    }

    fn make_ev<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        db: &'a ItemDb,
        sets: &'a HashMap<String, SetRecord>,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items: db,
            vocab,
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new())),
            sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            devotion_names: Box::leak(Box::new(HashMap::<String, String>::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    fn skill(
        path: &str,
        type_name: &str,
        max_level: u8,
        ultimate: u8,
        mastery_req: u8,
        exclusive: bool,
        level_stats: Vec<Vec<SparseStat>>,
    ) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req,
            max_level,
            ultimate,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats,
            pet_debuff: None,
            exclusive,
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
            is_charge_skill: false,
        }
    }

    fn mastery(path: &str, max_level: u8, level_stats: Vec<Vec<SparseStat>>) -> Skill {
        skill(
            path,
            "Skill_Mastery",
            max_level,
            max_level,
            0,
            false,
            level_stats,
        )
    }

    /// A Grenado-shaped two-tree model: cooldown main skill with two
    /// modifiers, an exclusive toggle with energy reserve, a permanent buff
    /// with life, OA/cast-speed support skills, mastery bars, actives range
    /// and a life constraint — the mechanics the real fixture exercises.
    fn grenado_shaped_model(vocab: &mut StatVocab) -> Vec<ClassTree> {
        vocab.intern("characterMana");
        vocab.intern("characterStrength");
        vocab.intern("characterDexterity");
        vocab.intern("characterIntelligence");
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let life = vocab.intern("characterLife");
        let oa = vocab.intern("characterOffensiveAbility");
        let cast_speed = vocab.intern("characterSpellCastSpeedModifier");
        let reserve = vocab.intern("characterManaLimitReserve");
        let ele_pct = vocab.intern("offensiveElementalModifier");

        let mut grenado_stats = Vec::new();
        for l in 1..=10 {
            let mut stats = vec![
                (flat_min, 40.0 * l as f32),
                (flat_max, 60.0 * l as f32),
                (fire_pct, 5.0 * l as f32),
            ];
            if l >= 4 {
                stats.push((fire_pct, 20.0));
            }
            grenado_stats.push(stats);
        }
        let mut grenado = skill(
            "grenado",
            "Skill_AttackProjectile",
            8,
            10,
            1,
            false,
            grenado_stats,
        );
        let mod1 = skill(
            "grenado_mod1",
            "Skill_Modifier",
            6,
            6,
            2,
            false,
            (1..=6).map(|l| vec![(fire_pct, 10.0 * l as f32)]).collect(),
        );
        let mod2 = skill(
            "grenado_mod2",
            "Skill_Modifier",
            6,
            6,
            4,
            false,
            (1..=6).map(|l| vec![(fire_pct, 5.0 * l as f32)]).collect(),
        );
        grenado.modifiers = vec!["grenado_mod1".to_string(), "grenado_mod2".to_string()];
        let excl1 = skill(
            "demo_excl",
            "Skill_BuffSelfToggled",
            6,
            6,
            5,
            true,
            (1..=6)
                .map(|l| vec![(fire_pct, 15.0 * l as f32), (reserve, 10.0 * l as f32)])
                .collect(),
        );
        let flame = skill(
            "flame",
            "Skill_BuffRadiusToggled",
            6,
            6,
            3,
            false,
            (1..=6)
                .map(|l| vec![(life, 50.0 * l as f32), (fire_pct, 8.0 * l as f32)])
                .collect(),
        );
        let arc_mastery = mastery(
            "arc_mastery",
            10,
            (1..=10).map(|l| vec![(ele_pct, 4.0 * l as f32)]).collect(),
        );
        let arc_passive = skill(
            "arc_passive",
            "Skill_Passive",
            6,
            6,
            1,
            false,
            (1..=6).map(|l| vec![(oa, 12.0 * l as f32)]).collect(),
        );
        let arc_toggle = skill(
            "arc_toggle",
            "Skill_BuffSelfToggled",
            6,
            6,
            4,
            false,
            (1..=6)
                .map(|l| vec![(cast_speed, 5.0 * l as f32), (reserve, 5.0 * l as f32)])
                .collect(),
        );
        let excl2 = skill(
            "arc_excl",
            "Skill_BuffSelfToggled",
            6,
            6,
            5,
            true,
            (1..=6).map(|l| vec![(fire_pct, 12.0 * l as f32)]).collect(),
        );
        let demo_mastery = mastery(
            "demo_mastery",
            10,
            (1..=10).map(|l| vec![(life, 100.0 * l as f32)]).collect(),
        );
        vec![
            ClassTree {
                id: 2,
                name: "Demo".to_string(),
                mastery: demo_mastery,
                skills: vec![mod2, mod1, grenado, flame, excl1],
            },
            ClassTree {
                id: 5,
                name: "Arc".to_string(),
                mastery: arc_mastery,
                skills: vec![excl2, arc_passive, arc_toggle],
            },
        ]
    }

    /// A spam-caster-shaped variant: the main skill is cast-time-limited
    /// (no cooldown), so cast speed directly multiplies its rate.
    fn spam_shaped_model(vocab: &mut StatVocab) -> Vec<ClassTree> {
        vocab.intern("characterMana");
        let flat = vocab.intern("offensiveFireMin");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let cast_speed = vocab.intern("characterSpellCastSpeedModifier");

        let mut panetti = skill(
            "panetti",
            "Skill_AttackProjectile",
            8,
            10,
            1,
            false,
            (1..=10)
                .map(|l| vec![(flat, 60.0 * l as f32), (fire_pct, 4.0 * l as f32)])
                .collect(),
        );
        panetti.cast_time_seconds = 0.5;
        let echo = skill(
            "echo",
            "Skill_Modifier",
            6,
            6,
            2,
            false,
            (1..=6).map(|l| vec![(fire_pct, 12.0 * l as f32)]).collect(),
        );
        panetti.modifiers = vec!["echo".to_string()];
        let haste = skill(
            "haste",
            "Skill_BuffSelfToggled",
            6,
            6,
            3,
            false,
            (1..=6)
                .map(|l| vec![(cast_speed, 8.0 * l as f32)])
                .collect(),
        );
        vec![
            ClassTree {
                id: 1,
                name: "Cast".to_string(),
                mastery: mastery(
                    "cast_mastery",
                    10,
                    (1..=10).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
                ),
                skills: vec![echo, panetti, haste],
            },
            ClassTree {
                id: 2,
                name: "Sup".to_string(),
                mastery: mastery(
                    "sup_mastery",
                    10,
                    (1..=10)
                        .map(|l| vec![(cast_speed, 2.0 * l as f32)])
                        .collect(),
                ),
                skills: vec![],
            },
        ]
    }

    fn constraints_fixture() -> BuildConstraints {
        let mut c = BuildConstraints::ultimate();
        c.min_resists = [0.0; N_TYPES];
        c.min_life = 1500.0;
        c.actives_range = Some((1, 3));
        c
    }

    fn eval_build(
        ev: &Evaluator,
        build: &Build,
        constraints: &BuildConstraints,
        main: &str,
    ) -> RankKey {
        assert!(
            build
                .classes
                .iter()
                .all(|c| ev.trees.iter().any(|t| t.id == *c)),
            "classes {:?} not in trees {:?}",
            build.classes,
            ev.trees.iter().map(|t| t.id).collect::<Vec<_>>()
        );
        let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
        let result = ev.evaluate_target(
            build,
            Some(main),
            &TargetProfile::from_resists(&[0.0; N_TYPES]),
            &cfg,
        );
        rank_build(
            &Objective::Dps,
            &Baseline::default(),
            constraints,
            &result,
            &ev.cache,
        )
    }

    #[test]
    fn survival_floor_report_matches_shared_rank_contract() {
        let mut vocab = StatVocab::new();
        let trees = grenado_shaped_model(&mut vocab);
        let db = empty_db();
        let sets = HashMap::new();
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let build = Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("grenado".to_string()),
            ..Default::default()
        };
        let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
        let result = ev.evaluate_target(
            &build,
            Some("grenado"),
            &TargetProfile::from_resists(&[0.0; N_TYPES]),
            &cfg,
        );
        let report = constraints_fixture().evaluate(&result);
        let expected_violation_count = report.violation_count + 1;
        let expected_deficit =
            report.total_normalized_deficit + 2.0 / report.total_normalized_deficit.max(1.0);
        let expected_margin = report
            .minimum_normalized_margin
            .min(-2.0 / report.total_normalized_deficit.max(1.0));
        let actual = apply_survival_floor_deficit(report, 2.0);

        assert_eq!(actual.survival_floor_deficit, 2.0);
        assert_eq!(actual.violation_count, expected_violation_count);
        assert_eq!(actual.total_normalized_deficit, expected_deficit);
        assert_eq!(actual.minimum_normalized_margin, expected_margin);
        assert!(!actual.feasible);
    }

    /// Brute force: enumerate every legal allocation spending exactly
    /// `budget` points over the two mastery bars and all skills, evaluate
    /// each with the exact evaluator, return the best rank.
    fn brute_force_best(
        ev: &Evaluator,
        constraints: &BuildConstraints,
        main: &str,
        classes: [u8; 2],
        budget: u32,
    ) -> RankKey {
        let mut skills: Vec<&Skill> = ev.trees.iter().flat_map(|t| t.skills.iter()).collect();
        skills.sort_by(|a, b| a.path.cmp(&b.path));
        let mut best: Option<RankKey> = None;

        fn rec(
            ev: &Evaluator,
            constraints: &BuildConstraints,
            main: &str,
            classes: [u8; 2],
            skills: &[&Skill],
            m0: u16,
            m1: u16,
            idx: usize,
            remaining: i32,
            points: &mut Vec<(String, u8)>,
            best: &mut Option<RankKey>,
        ) {
            if idx == skills.len() {
                if remaining != 0 {
                    return;
                }
                let build = Build {
                    level: 100,
                    classes,
                    mastery: [m0, m1],
                    attributes: [0, 0, 0],
                    skills: gd_model::build_spec::SkillPoints {
                        points: points.iter().cloned().collect(),
                    },
                    main_skill: Some(main.to_string()),
                    ..Default::default()
                };
                let exclusives = points
                    .iter()
                    .filter(|(p, v)| *v > 0 && skills.iter().any(|s| s.path == *p && s.exclusive))
                    .count();
                if exclusives > 1 {
                    return;
                }
                let actives = points
                    .iter()
                    .filter(|(p, v)| {
                        *v > 0
                            && skills
                                .iter()
                                .any(|s| s.path == *p && button_class(s).is_legacy_active())
                    })
                    .count();
                if !(1..=3).contains(&actives) {
                    return;
                }
                let r = eval_build(ev, &build, constraints, main);
                if best.as_ref().is_none_or(|br| r > *br) {
                    *best = Some(r);
                }
                return;
            }
            let s = skills[idx];
            let req = u16::from(s.mastery_req);
            let cap = u16::from(s.max_level);
            let m0_ok = m0 >= req;
            let m1_ok = m1 >= req;
            let max_pts = if m0_ok || m1_ok { cap } else { 0 };
            for pts in 0..=max_pts.min(remaining as u16) {
                points.push((s.path.clone(), pts as u8));
                rec(
                    ev,
                    constraints,
                    main,
                    classes,
                    skills,
                    m0,
                    m1,
                    idx + 1,
                    remaining - pts as i32,
                    points,
                    best,
                );
                points.pop();
            }
        }

        let m_cap = |idx: usize| {
            ev.trees
                .iter()
                .find(|t| t.id == classes[idx])
                .map(|t| u16::from(t.mastery.max_level))
                .unwrap_or(10)
        };
        let (cap0, cap1) = (m_cap(0), m_cap(1));
        for m0 in 0..=cap0 {
            for m1 in 0..=cap1 {
                let spent = u32::from(m0) + u32::from(m1);
                if spent > budget {
                    continue;
                }
                rec(
                    ev,
                    constraints,
                    main,
                    classes,
                    &skills,
                    m0,
                    m1,
                    0,
                    (budget - spent) as i32,
                    &mut Vec::new(),
                    &mut best,
                );
            }
        }
        best.expect("brute force must find at least the empty allocation")
    }

    #[test]
    fn dbg_mastery_climb() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        let trees = grenado_shaped_model(&mut vocab);
        let sets = std::collections::HashMap::new();
        let db = empty_db();
        let constraints = constraints_fixture();
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let mut a = crate::allocator::SkillAllocator::new(
            &ev,
            &constraints,
            crate::search::Objective::Dps,
            crate::search::Baseline::default(),
            gd_model::damage::TargetProfile::from_resists(&[0.0; 10]),
            Some("grenado"),
            100,
            10,
            7,
            [2, 5],
        );
        a.beam_width = 8;
        a.max_rounds = 10;
        a.improvements_per_round = 4;
        let start = gd_model::build_spec::Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("grenado".to_string()),
            ..Default::default()
        };
        let mut evals = 0u64;
        let out = a.allocate(
            &start,
            &mut evals,
            std::time::Instant::now() + std::time::Duration::from_secs(120),
        );
        eprintln!(
            "RESULT mastery {:?} points {:?} spent {}",
            out.mastery,
            out.skills.points,
            out.mastery.iter().map(|&m| m as u32).sum::<u32>()
                + out.skills.points.values().map(|&p| p as u32).sum::<u32>()
        );
        let r = eval_build(&ev, &out, &constraints, "grenado");
        eprintln!("RESULT rank {:?}", r);
    }

    #[test]
    fn allocator_matches_exhaustive_enumeration_on_grenado_shaped_instance() {
        let mut vocab = StatVocab::new();
        let trees = grenado_shaped_model(&mut vocab);
        let sets = HashMap::new();
        let db = empty_db();
        let constraints = constraints_fixture();
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let budget = 10u32;

        let mut allocator = SkillAllocator::new(
            &ev,
            &constraints,
            Objective::Dps,
            Baseline::default(),
            TargetProfile::from_resists(&[0.0; N_TYPES]),
            Some("grenado"),
            100,
            budget,
            7,
            [2, 5],
        );
        allocator.beam_width = 8;
        allocator.max_rounds = 10;
        allocator.improvements_per_round = 4;

        let start = Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("grenado".to_string()),
            ..Default::default()
        };
        let mut evals = 0u64;
        let out = allocator.allocate(
            &start,
            &mut evals,
            Instant::now() + Duration::from_secs(120),
        );

        let spent = u32::from(out.mastery[0])
            + u32::from(out.mastery[1])
            + out
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        assert_eq!(spent, budget, "allocator must spend the full budget");

        let ar = eval_build(&ev, &out, &constraints, "grenado");
        let br = brute_force_best(&ev, &constraints, "grenado", [2, 5], budget);
        assert_eq!(
            ar, br,
            "allocator rank {ar:?} must equal the exhaustive optimum {br:?}\nallocator points: {:?}",
            out.skills.points
        );
    }

    #[test]
    fn allocator_matches_exhaustive_enumeration_on_spam_caster_shaped_instance() {
        let mut vocab = StatVocab::new();
        let trees = spam_shaped_model(&mut vocab);
        let sets = HashMap::new();
        let db = empty_db();
        let mut constraints = constraints_fixture();
        constraints.min_life = 0.0;
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let budget = 10u32;

        let mut allocator = SkillAllocator::new(
            &ev,
            &constraints,
            Objective::Dps,
            Baseline::default(),
            TargetProfile::from_resists(&[0.0; N_TYPES]),
            Some("panetti"),
            100,
            budget,
            11,
            [1, 2],
        );
        allocator.beam_width = 8;
        allocator.max_rounds = 10;
        allocator.improvements_per_round = 4;

        let start = Build {
            level: 100,
            classes: [1, 2],
            main_skill: Some("panetti".to_string()),
            ..Default::default()
        };
        let mut evals = 0u64;
        let out = allocator.allocate(
            &start,
            &mut evals,
            Instant::now() + Duration::from_secs(120),
        );

        let spent = u32::from(out.mastery[0])
            + u32::from(out.mastery[1])
            + out
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        assert_eq!(spent, budget, "allocator must spend the full budget");

        let ar = eval_build(&ev, &out, &constraints, "panetti");
        let br = brute_force_best(&ev, &constraints, "panetti", [1, 2], budget);
        assert_eq!(
            ar, br,
            "allocator rank {ar:?} must equal the exhaustive optimum {br:?}\nallocator points: {:?}",
            out.skills.points
        );
    }

    #[test]
    fn allocator_matches_exhaustive_enumeration_on_compact_instance_at_budget_24() {
        // A compact two-tree model (2 mastery bars + 4 skills) brute-forced
        // at budget 24 — inside the documented "budget <= 30" bound with a
        // tractable enumeration space.
        let mut vocab = StatVocab::new();
        vocab.intern("characterMana");
        let flat_min = vocab.intern("offensivePhysicalMin");
        let flat_max = vocab.intern("offensivePhysicalMax");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let life = vocab.intern("characterLife");
        let reserve = vocab.intern("characterManaLimitReserve");

        let mut main = skill(
            "main",
            "Skill_AttackProjectile",
            10,
            12,
            1,
            false,
            (1..=12)
                .map(|l| {
                    vec![
                        (flat_min, 30.0 * l as f32),
                        (flat_max, 50.0 * l as f32),
                        (fire_pct, 4.0 * l as f32),
                    ]
                })
                .collect(),
        );
        main.modifiers = vec!["mod".to_string()];
        let mod_skill = skill(
            "mod",
            "Skill_Modifier",
            8,
            8,
            2,
            false,
            (1..=8).map(|l| vec![(fire_pct, 10.0 * l as f32)]).collect(),
        );
        let excl = skill(
            "excl",
            "Skill_BuffSelfToggled",
            8,
            8,
            3,
            true,
            (1..=8)
                .map(|l| vec![(fire_pct, 12.0 * l as f32), (reserve, 5.0 * l as f32)])
                .collect(),
        );
        let buff = skill(
            "buff",
            "Skill_BuffRadiusToggled",
            8,
            8,
            2,
            false,
            (1..=8).map(|l| vec![(life, 80.0 * l as f32)]).collect(),
        );
        let trees = vec![
            ClassTree {
                id: 1,
                name: "One".to_string(),
                mastery: mastery(
                    "m1",
                    12,
                    (1..=12).map(|l| vec![(life, 60.0 * l as f32)]).collect(),
                ),
                skills: vec![mod_skill, main, buff],
            },
            ClassTree {
                id: 2,
                name: "Two".to_string(),
                mastery: mastery(
                    "m2",
                    12,
                    (1..=12).map(|l| vec![(fire_pct, 3.0 * l as f32)]).collect(),
                ),
                skills: vec![excl],
            },
        ];
        let sets = HashMap::new();
        let db = empty_db();
        let mut constraints = constraints_fixture();
        constraints.min_life = 2000.0;
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let budget = 24u32;

        let mut allocator = SkillAllocator::new(
            &ev,
            &constraints,
            Objective::Dps,
            Baseline::default(),
            TargetProfile::from_resists(&[0.0; N_TYPES]),
            Some("main"),
            100,
            budget,
            5,
            [1, 2],
        );
        allocator.beam_width = 8;
        allocator.max_rounds = 10;
        allocator.improvements_per_round = 4;

        let start = Build {
            level: 100,
            classes: [1, 2],
            main_skill: Some("main".to_string()),
            ..Default::default()
        };
        let mut evals = 0u64;
        let out = allocator.allocate(
            &start,
            &mut evals,
            Instant::now() + Duration::from_secs(120),
        );
        let spent = u32::from(out.mastery[0])
            + u32::from(out.mastery[1])
            + out
                .skills
                .points
                .values()
                .map(|&p| u32::from(p))
                .sum::<u32>();
        assert_eq!(spent, budget, "allocator must spend the full budget");

        let ar = eval_build(&ev, &out, &constraints, "main");
        let br = brute_force_best(&ev, &constraints, "main", [1, 2], budget);
        assert_eq!(
            ar, br,
            "allocator rank {ar:?} must equal the exhaustive optimum {br:?}\nallocator points: {:?}",
            out.skills.points
        );
    }

    #[test]
    fn allocator_is_deterministic_given_seed() {
        let mut vocab = StatVocab::new();
        let trees = grenado_shaped_model(&mut vocab);
        let sets = HashMap::new();
        let db = empty_db();
        let constraints = constraints_fixture();
        let ev = make_ev(&trees, &vocab, &db, &sets);
        let start = Build {
            level: 100,
            classes: [2, 5],
            main_skill: Some("grenado".to_string()),
            ..Default::default()
        };
        let run = |seed: u64| {
            ev.cache.reset_work_meter().unwrap();
            ev.cache.enable_work_meter();
            let mut a = SkillAllocator::new(
                &ev,
                &constraints,
                Objective::Dps,
                Baseline::default(),
                TargetProfile::from_resists(&[0.0; N_TYPES]),
                Some("grenado"),
                100,
                10,
                seed,
                [2, 5],
            );
            a.max_rounds = 4;
            let mut evals = 0u64;
            let build = a.allocate(
                &start,
                &mut evals,
                Instant::now() + Duration::from_secs(120),
            );
            let work = ev.cache.work_snapshot();
            assert_eq!(
                work.allocator_probes, evals,
                "local allocator probes must reconcile with WorkMeter"
            );
            assert_eq!(
                work.score_requests, work.fast_evaluator_requests,
                "fast score requests must reconcile with score-cache requests"
            );
            build
        };
        let a1 = run(7);
        let a2 = run(7);
        let a3 = run(8);
        assert_eq!(a1.skills.points, a2.skills.points);
        assert_eq!(a1.mastery, a2.mastery);
        let _ = a3;
    }

    /// The old attribute annealer (faithful reimplementation for the
    /// domination test): 800 steps, one-point moves, 5% random acceptance,
    /// gear requirements enforced.
    fn old_attributes_sa(
        ev: &Evaluator,
        constraints: &BuildConstraints,
        start: &Build,
        seed: u64,
    ) -> Build {
        let mut rng = StdRng::seed_from_u64(seed);
        let total = charsheet::attribute_points_total(100);
        let cfg = |b: &Build| CharConfig::from_allocations(100, b.attributes, b.mastery);
        let fitness = |b: &Build| {
            let result = ev.evaluate_target(
                b,
                Some("grenado"),
                &TargetProfile::from_resists(&[0.0; N_TYPES]),
                &cfg(b),
            );
            ev.cache.record_constraint_check();
            let report = constraints.evaluate(&result);
            if report.feasible {
                result.dps
            } else {
                -(report.violation_count as f32) - report.total_normalized_deficit
            }
        };
        let mut cur = start.clone();
        let mut cur_f = fitness(&cur);
        let mut best = cur.clone();
        let mut best_f = cur_f;
        for _ in 0..800 {
            let mut cand = cur.clone();
            let from = rng.gen_range(0..3);
            let to = rng.gen_range(0..3);
            if cand.attributes[from] > 0 {
                cand.attributes[from] -= 1;
                cand.attributes[to] += 1;
            }
            if cand.attributes.iter().map(|&a| u32::from(a)).sum::<u32>() > total {
                continue;
            }
            let mut base = vec![0.0; ev.vocab.len()];
            let c = cfg(&cand);
            charsheet::fold_character(&mut base, ev.vocab, &c);
            ev.fold_gear(&mut base, &mut [], &cand);
            ev.fold_sets(&mut base, &mut [], &cand);
            ev.fold_skills_scoped(&mut base, &mut [], &cand);
            if !gear_requirements_met(ev, &cand, &base, 100) {
                continue;
            }
            let f = fitness(&cand);
            if f > cur_f || rng.r#gen::<f32>() < 0.05 {
                cur = cand;
                cur_f = f;
                if f > best_f {
                    best = cur.clone();
                    best_f = f;
                }
            }
        }
        best
    }

    #[test]
    fn attribute_allocator_dominates_old_attribute_sa() {
        let mut vocab = StatVocab::new();
        let trees = grenado_shaped_model(&mut vocab);
        let sets = HashMap::new();
        let mut db = empty_db();
        // One item with a strength requirement: physique points must unlock it.
        let mut item = Item {
            id: 0,
            path: "sword".to_string(),
            type_name: "WeaponMelee_Sword".to_string(),
            name: "Sword".to_string(),
            slot: Slot::MainHand,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Magical,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            mastery_bonuses: vec![],
            skill_modifiers: vec![],
            pet_bonus: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [100, 500, 200, 100], // level, str, dex, int
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        };
        let fire_pct = vocab.intern("offensiveFireModifier");
        item.stats.push((fire_pct, 100.0));
        db.items.push(item);
        db.by_path.insert("sword".to_string(), 0);
        db.by_slot[gd_model::items::slot_index(Slot::MainHand)].push(0);

        let mut constraints = constraints_fixture();
        constraints.min_life = 0.0;
        let ev = make_ev(&trees, &vocab, &db, &sets);

        let mut build = Build {
            level: 100,
            classes: [2, 5],
            mastery: [10, 10],
            attributes: [0, 0, 0],
            skills: gd_model::build_spec::SkillPoints {
                points: HashMap::from([
                    ("grenado".to_string(), 8),
                    ("grenado_mod1".to_string(), 6),
                ]),
            },
            main_skill: Some("grenado".to_string()),
            ..Default::default()
        };
        build.gear.items.insert(Slot::MainHand, "sword".to_string());

        let mut evals = 0u64;
        let allocator = AttributeAllocator::new(
            &ev,
            &constraints,
            Objective::Dps,
            Baseline::default(),
            TargetProfile::from_resists(&[0.0; N_TYPES]),
            Some("grenado"),
            100,
        );
        let enumerated = allocator.allocate(&build, &mut evals);

        let base_of = |b: &Build| {
            let mut base = vec![0.0; ev.vocab.len()];
            let c = CharConfig::from_allocations(100, b.attributes, b.mastery);
            charsheet::fold_character(&mut base, ev.vocab, &c);
            ev.fold_gear(&mut base, &mut [], b);
            ev.fold_sets(&mut base, &mut [], b);
            ev.fold_skills_scoped(&mut base, &mut [], b);
            base
        };
        assert!(
            gear_requirements_met(&ev, &enumerated, &base_of(&enumerated), 100),
            "the enumerated best must meet gear requirements"
        );
        assert!(
            enumerated.attributes[0] >= 57,
            "the strength-500 gear forces at least 57 physique points"
        );

        let enum_rank = eval_build(&ev, &enumerated, &constraints, "grenado");
        for seed in [1u64, 42, 12345] {
            let sa = old_attributes_sa(&ev, &constraints, &build, seed);
            assert!(
                enum_rank >= eval_build(&ev, &sa, &constraints, "grenado"),
                "enumeration rank {enum_rank:?} must dominate SA rank {:?} (seed {seed})",
                eval_build(&ev, &sa, &constraints, "grenado")
            );
        }
        // The enumeration covers every distribution the SA could ever reach
        // (it filters only on gear requirements, which the SA enforces too).
        assert!(
            evals > 0,
            "the enumeration must evaluate legal distributions"
        );
        let _ = damage::FIRE;
    }
}
