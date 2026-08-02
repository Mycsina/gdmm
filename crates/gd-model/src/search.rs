//! The minmax search engine: beam search over gear (sets couple slots),
//! simulated annealing over skills/attributes, beam search over devotions,
//! iterated coordinate descent with restarts.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::charsheet::{self, CharConfig};
use crate::damage::{self, N_TYPES, TargetProfile};
use crate::items::{ItemDb, SLOTS, Slot};
use crate::skills::ClassTree;

use super::build::{Build, BuildResult, Evaluator};

pub enum Objective {
    Dps,
    DpsPerPhysRes,
}

pub struct SearchConfig {
    pub classes: [u8; 2],
    /// Path of the main skill (damage source).
    pub main_skill: Option<String>,
    pub objective: Objective,
    pub level: u32,
    pub enemy_resist: [f32; N_TYPES],
    pub enemy_da: f32,
    pub enemy_armor: f32,
    pub enemy_absorption: f32,
    pub beam_width: usize,
    pub timeout: Duration,
    pub top_n: usize,
    pub seed: u64,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            classes: [1, 2],
            main_skill: None,
            objective: Objective::Dps,
            level: 100,
            enemy_resist: [0.0; N_TYPES],
            enemy_da: 0.0,
            enemy_armor: 0.0,
            enemy_absorption: 0.0,
            beam_width: 32,
            timeout: Duration::from_secs(60),
            top_n: 5,
            seed: 42,
        }
    }
}

pub struct SearchEngine<'a> {
    pub ev: Evaluator<'a>,
    pub cfg: SearchConfig,
    pub rng: StdRng,
}

/// Per-slot candidate pools.
pub struct Pools {
    /// Item ids per slot.
    pub items: [Vec<u32>; 14],
    /// Augment ids per slot (by slot applicability flags).
    pub augments: [Vec<u32>; 14],
    /// Component ids per slot.
    pub components: [Vec<u32>; 14],
}

pub struct SearchOutcome {
    pub builds: Vec<(f32, Build, BuildResult)>,
    pub evals: u64,
    pub elapsed: Duration,
}

type BeamState = (Build, Vec<f32>, HashMap<String, u8>, [f32; N_TYPES]);
type ScoredBeamState = (
    (u8, f32),
    Build,
    Vec<f32>,
    HashMap<String, u8>,
    [f32; N_TYPES],
);

impl<'a> SearchEngine<'a> {
    pub fn new(ev: Evaluator<'a>, cfg: SearchConfig) -> Self {
        Self {
            ev,
            cfg,
            rng: StdRng::seed_from_u64(0),
        }
    }

    pub fn build_pools(&self, items: &ItemDb) -> Pools {
        build_pools(items)
    }

    fn target(&self) -> TargetProfile {
        TargetProfile {
            resists: self.cfg.enemy_resist,
            da: self.cfg.enemy_da,
            armor: self.cfg.enemy_armor,
            absorption: self.cfg.enemy_absorption,
        }
    }

    /// Missing resist points below the 80% floor (0 when capped).
    fn missing_resists(&self, result: &BuildResult) -> f32 {
        charsheet::CONSTRAINT_RESISTS
            .iter()
            .map(|&t| (80.0 - result.sheet.resists[t as usize]).max(0.0))
            .sum()
    }

    /// Raw objective value (unconstrained).
    fn objective(&self, result: &BuildResult) -> f32 {
        match self.cfg.objective {
            Objective::Dps => result.dps,
            Objective::DpsPerPhysRes => {
                result.dps / (1.0 + result.sheet.resists[damage::PHYS as usize] / 100.0)
            }
        }
    }

    /// Rank key: capped builds always beat uncapped ones (hard constraint);
    /// within a class, higher fitness wins. Within uncapped builds a soft
    /// exponential deficit keeps a gradient toward the cap.
    fn rank(&self, result: &BuildResult) -> (u8, f32) {
        let base = self.objective(result);
        if result.resists_ok {
            (1, base)
        } else {
            let missing = self.missing_resists(result);
            (0, base * (-missing / 60.0).exp())
        }
    }

    fn fitness(&self, result: &BuildResult) -> f32 {
        self.rank(result).1
    }

    pub fn run(&mut self, items: &ItemDb) -> SearchOutcome {
        let pools = self.build_pools(items);
        let start = Instant::now();
        let mut evals = 0u64;
        let top_n = self.cfg.top_n.max(1);
        // Distinct top builds across restarts, kept sorted by the full rank
        // tuple (capped flag first, then fitness) and trimmed to top_n.
        let mut top: Vec<((u8, f32), Build, BuildResult)> = Vec::new();

        let mut restart = 0u32;
        while start.elapsed() < self.cfg.timeout {
            let mut build = self.random_init(restart);
            // Iterated coordinate descent with restarts.
            for pass in 0..3 {
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.gear_beam(&mut build, &pools, &mut evals);
                if std::env::var("GDMM_DEBUG").is_ok() {
                    eprintln!(
                        "[search] restart {restart} pass {pass} gear done, evals {evals}, elapsed {:.1}s",
                        start.elapsed().as_secs_f64()
                    );
                }
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.skills_sa(&mut build, &mut evals);
                if std::env::var("GDMM_DEBUG").is_ok() {
                    eprintln!("[search] skills done");
                }
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.devotions_beam(&mut build, &mut evals);
                if std::env::var("GDMM_DEBUG").is_ok() {
                    eprintln!("[search] devotions done");
                }
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.attributes_sa(&mut build, &mut evals);
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.set_repair(&mut build, &pools, items, &mut evals);
                if start.elapsed() >= self.cfg.timeout {
                    break;
                }
                self.gear_beam(&mut build, &pools, &mut evals);
            }
            // Final full evaluation.
            let cfg = self.char_config(&build);
            let result = self.ev.evaluate_target(
                &build,
                self.cfg.main_skill.as_deref(),
                &self.target(),
                &cfg,
            );
            let r = self.rank(&result);
            if !top.iter().any(|(_, b, _)| builds_equal(b, &build)) {
                top.push((r, build, result));
                top.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap());
                top.truncate(top_n);
            }
            restart += 1;
        }

        let builds: Vec<(f32, Build, BuildResult)> =
            top.into_iter().map(|(r, b, res)| (r.1, b, res)).collect();
        SearchOutcome {
            builds,
            evals,
            elapsed: start.elapsed(),
        }
    }

    fn char_config(&self, build: &Build) -> CharConfig {
        CharConfig {
            level: self.cfg.level,
            physique: 50.0 + build.attributes[0] as f32,
            cunning: 50.0 + build.attributes[1] as f32,
            spirit: 25.0 + build.attributes[2] as f32,
            mastery: [build.mastery[0] as f32, build.mastery[1] as f32],
        }
    }

    fn random_init(&mut self, seed_shift: u32) -> Build {
        self.rng = StdRng::seed_from_u64(self.cfg.seed + seed_shift as u64);
        let mut build = Build {
            level: self.cfg.level,
            classes: self.cfg.classes,
            mastery: [0, 0],
            attributes: [0, 0, 0],
            main_skill: self.cfg.main_skill.clone(),
            ..Default::default()
        };
        // Split mastery ~50/50 (budget 100 total for both at level 100).
        let total = charsheet::skill_points_total(self.cfg.level);
        let mut budget = total as i32;
        for i in 0..2 {
            let m = self.rng.gen_range(35..=50);
            build.mastery[i] = m;
            budget -= m as i32;
        }
        // Max out the main skill and its tree modifiers first, then sprinkle
        // the rest.
        if let Some(ms) = &self.cfg.main_skill
            && let Some(skill) = self.ev.find_skill(ms)
        {
            let mut targets: Vec<&str> = vec![ms.as_str()];
            targets.extend(skill.modifiers.iter().map(|s| s.as_str()));
            for t in targets {
                let cap = self
                    .ev
                    .find_skill(t)
                    .map(|s| s.max_level.min(budget as u8))
                    .unwrap_or(0);
                if cap > 0 {
                    let pts = if t == ms.as_str() {
                        cap
                    } else {
                        self.rng.gen_range(cap / 2..=cap)
                    };
                    build.skills.points.insert(t.to_string(), pts);
                    budget -= pts as i32;
                }
            }
        }
        // Allocate a few points to random skills of both classes.
        for (i, class) in self.cfg.classes.iter().enumerate() {
            let tree = self.ev.tree(*class);
            for skill in &tree.skills {
                if budget <= 0 {
                    break;
                }
                let req = skill.mastery_req as u16;
                if build.mastery[i] < req {
                    continue;
                }
                let max = skill.max_level.min(budget as u8);
                if max == 0 {
                    continue;
                }
                let pts = self.rng.gen_range(0..=max.min(8));
                if pts > 0 {
                    build.skills.points.insert(skill.path.clone(), pts);
                    budget -= pts as i32;
                }
            }
        }
        // Attributes: spread mostly physique.
        let attr_pts = charsheet::attribute_points_total(self.cfg.level) as i32;
        let p = self.rng.gen_range(0..=attr_pts);
        let rest = attr_pts - p;
        build.attributes[0] = p as u16;
        build.attributes[1] = (rest / 2) as u16;
        build.attributes[2] = (rest - rest / 2) as u16;
        build
    }

    /// Beam search over gear slots. Sets couple slots, so we keep a beam of
    /// partial builds and evaluate each slot's candidates against the beam.
    fn gear_beam(&mut self, build: &mut Build, pools: &Pools, evals: &mut u64) {
        use rayon::prelude::*;
        let eval_count = std::sync::atomic::AtomicU64::new(0);
        let cfg = self.char_config(build);
        // Base dense stats without any gear.
        let mut base0 = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base0, self.ev.vocab, &cfg);
        let in_scope: Vec<&str> = self
            .cfg
            .main_skill
            .as_deref()
            .and_then(|ms| self.ev.find_skill(ms))
            .map(|sk| {
                let mut v: Vec<&str> = vec![sk.path.as_str()];
                v.extend(sk.modifiers.iter().map(|m| m.as_str()));
                v
            })
            .unwrap_or_default();
        let mut external_pct = [0.0f32; N_TYPES];
        let (_, _, external_crit, external_flat) =
            self.ev
                .fold_skills_scoped(&mut base0, build, &in_scope, Some(&mut external_pct));
        if self.ev.refs.crit_dmg != u16::MAX {
            base0[self.ev.refs.crit_dmg as usize] =
                (base0[self.ev.refs.crit_dmg as usize] - external_crit).max(0.0);
        }
        for t in 0..N_TYPES {
            if self.ev.refs.flat[t] != u16::MAX {
                base0[self.ev.refs.flat[t] as usize] =
                    (base0[self.ev.refs.flat[t] as usize] - external_flat[t]).max(0.0);
            }
            if self.ev.refs.flat_min[t] != u16::MAX {
                base0[self.ev.refs.flat_min[t] as usize] =
                    (base0[self.ev.refs.flat_min[t] as usize] - external_flat[t]).max(0.0);
            }
            if self.ev.refs.flat_max[t] != u16::MAX {
                base0[self.ev.refs.flat_max[t] as usize] =
                    (base0[self.ev.refs.flat_max[t] as usize] - external_flat[t]).max(0.0);
            }
        }
        self.ev.fold_devotions(&mut base0, build);
        // Clear gear and fold nothing.
        build.gear.items.clear();
        build.gear.augment.clear();
        build.gear.component.clear();

        // Beam of (build, base, folded skill bonuses, external skill damage-%)
        // — we only track base + gear here.
        let mut beam: Vec<BeamState> = vec![(build.clone(), base0, HashMap::new(), external_pct)];

        for (slot_idx, slot) in SLOTS.iter().enumerate() {
            let pool = &pools.items[slot_idx];
            if pool.is_empty() {
                continue;
            }
            let mut next: Vec<BeamState> = Vec::new();
            let target = self.target();
            let ev = &self.ev;
            let beam_cfg = self.cfg.beam_width;
            let scored_prefixes: Vec<Vec<ScoredBeamState>> = beam
                .par_iter()
                .map(|(b, base, folded, ext)| {
                    // Per-slot exhaustive scan with the beam prefix fixed.
                    let mut scored: Vec<ScoredBeamState> =
                        Vec::with_capacity(pool.len() + usize::from(*slot == Slot::OffHand));
                    // A legal two-handed loadout has no offhand. Keep that
                    // state as an explicit candidate instead of dropping the
                    // entire beam prefix when every offhand item is illegal.
                    if *slot == Slot::OffHand {
                        eval_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let result = ev.score_target(base, b, &target, ext);
                        scored.push((
                            self.rank(&result),
                            b.clone(),
                            base.clone(),
                            folded.clone(),
                            *ext,
                        ));
                    }
                    for &item_id in pool {
                        let item = &ev.items.items[item_id as usize];
                        if !item_requirements_met(item, base, ev.vocab, self.cfg.level) {
                            continue;
                        }
                        // Basic loadout legality: a two-handed main-hand weapon
                        // cannot share the loadout with an offhand item.
                        let mut gear = b.gear.items.clone();
                        gear.insert(*slot, item.path.clone());
                        if !loadout_legal(ev.items, &gear) {
                            continue;
                        }
                        let mut cand = b.clone();
                        cand.gear.items = gear;
                        let mut base_c = base.clone();
                        for &(i, v) in &item.stats {
                            base_c[i as usize] += v;
                        }
                        // Fold the +skill deltas of the candidate item for the
                        // main skill and its modifiers (their flat/% stats are
                        // level-dependent and drive the DPS ranking).
                        let mut new_folded = folded.clone();
                        for (sp, lvl) in &item.skill_bonuses {
                            if !self.is_main_skill_or_mod(sp) {
                                continue;
                            }
                            let Some(sk) = ev.find_skill(sp) else {
                                continue;
                            };
                            let pts = cand.skills.points.get(sp).copied().unwrap_or(0);
                            if pts == 0 {
                                continue;
                            }
                            let old_bonus = new_folded.get(sp).copied().unwrap_or(0);
                            let new_bonus = old_bonus + lvl;
                            let old_lvl = (pts + old_bonus).min(sk.ultimate);
                            let new_lvl = (pts + new_bonus).min(sk.ultimate);
                            for &(i, v) in ev.skill_at(sk, old_lvl) {
                                base_c[i as usize] -= v;
                            }
                            for &(i, v) in ev.skill_at(sk, new_lvl) {
                                base_c[i as usize] += v;
                            }
                            new_folded.insert(sp.clone(), new_bonus);
                        }
                        eval_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let result = ev.score_target(&base_c, &cand, &target, ext);
                        scored.push((self.rank(&result), cand, base_c, new_folded, *ext));
                    }
                    scored.sort_by(|a, c| c.0.partial_cmp(&a.0).unwrap());
                    scored.into_iter().take(beam_cfg).collect()
                })
                .collect();
            for scored in scored_prefixes {
                for (_, cand, base_c, folded_c, ext) in scored {
                    next.push((cand, base_c, folded_c, ext));
                }
            }
            // Trim the beam to width.
            next.sort_by(|a, b| {
                let target = self.target();
                let ra = self.rank(&self.ev.score_target(&a.1, &a.0, &target, &a.3));
                let rb = self.rank(&self.ev.score_target(&b.1, &b.0, &target, &b.3));
                rb.partial_cmp(&ra).unwrap()
            });
            next.truncate(self.cfg.beam_width);
            beam = next;
        }
        // Best beam build back into `build`.
        if let Some((b, _, _, _)) = beam.first() {
            *build = b.clone();
        }
        *evals += eval_count.load(std::sync::atomic::Ordering::Relaxed);
        // Per-slot augment/component optimization: independent given gear.
        for (slot_idx, slot) in SLOTS.iter().enumerate() {
            self.pick_addons(
                *slot,
                &pools.augments[slot_idx],
                &pools.components[slot_idx],
                build,
                evals,
            );
        }
    }

    /// Is this skill the configured main skill or one of its tree modifiers?
    fn is_main_skill_or_mod(&self, path: &str) -> bool {
        let Some(ms) = &self.cfg.main_skill else {
            return false;
        };
        if path == ms {
            return true;
        }
        self.ev
            .find_skill(ms)
            .map(|sk| sk.modifiers.iter().any(|m| m == path))
            .unwrap_or(false)
    }

    /// Pick augment + component per slot (independent given items). The
    /// pools hold indices into the item db's own `augments`/`components`
    /// collections respectively; `None` means "leave the slot empty".
    fn pick_addons(
        &mut self,
        slot: Slot,
        aug_pool: &[u32],
        comp_pool: &[u32],
        build: &mut Build,
        evals: &mut u64,
    ) {
        let cfg = self.char_config(build);
        let mut base = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
        self.ev.fold_skills(&mut base, build);
        self.ev.fold_devotions(&mut base, build);
        self.ev.fold_gear(&mut base, build);

        let mut best_f = f32::MIN;
        let mut best: (Option<usize>, Option<usize>) = (None, None);
        for (aug, comp) in addon_candidates(aug_pool, comp_pool) {
            let mut b = base.clone();
            if let Some(a) = aug.and_then(|i| self.ev.items.augments.get(i)) {
                for &(i, v) in &a.stats {
                    b[i as usize] += v;
                }
            }
            if let Some(c) = comp.and_then(|i| self.ev.items.components.get(i)) {
                for &(i, v) in &c.stats {
                    b[i as usize] += v;
                }
            }
            let mut cand = build.clone();
            cand.gear.augment.insert(
                slot,
                aug.and_then(|i| self.ev.items.augments.get(i))
                    .map(|a| a.path.clone())
                    .unwrap_or_default(),
            );
            cand.gear.component.insert(
                slot,
                comp.and_then(|i| self.ev.items.components.get(i))
                    .map(|c| c.path.clone())
                    .unwrap_or_default(),
            );
            *evals += 1;
            let result = self
                .ev
                .score_target(&b, &cand, &self.target(), &[0.0; N_TYPES]);
            let f = self.fitness(&result);
            if f > best_f {
                best_f = f;
                best = (aug, comp);
            }
        }
        build.gear.augment.insert(
            slot,
            best.0
                .and_then(|i| self.ev.items.augments.get(i))
                .map(|a| a.path.clone())
                .unwrap_or_default(),
        );
        build.gear.component.insert(
            slot,
            best.1
                .and_then(|i| self.ev.items.components.get(i))
                .map(|c| c.path.clone())
                .unwrap_or_default(),
        );
    }

    /// Simulated annealing over skill points + mastery.
    fn skills_sa(&mut self, build: &mut Build, evals: &mut u64) {
        let total = charsheet::skill_points_total(self.cfg.level);
        let mut best = build.clone();
        let mut best_f = self.fitness(&self.eval(build));
        let mut cur = build.clone();
        let mut cur_f = best_f;
        let temp = 1.0f32;
        let steps = 4000u32;
        for step in 0..steps {
            let mut cand = cur.clone();
            self.mutate_skills(&mut cand, total, step % 3 == 0);
            let spent: u32 = cand.skills.points.values().map(|&p| p as u32).sum();
            if spent + cand.mastery[0] as u32 + cand.mastery[1] as u32 > total {
                continue;
            }
            if !self.skills_legal(&cand) {
                continue;
            }
            if !self.gear_requirements_met(&cand) {
                continue;
            }
            *evals += 1;
            let f = self.fitness(&self.eval(&cand));
            let t = temp * (1.0 - step as f32 / steps as f32);
            if f > cur_f || self.rng.r#gen::<f32>() < ((f - cur_f) / t).exp() {
                cur = cand;
                cur_f = f;
                if f > best_f {
                    best = cur.clone();
                    best_f = f;
                }
            }
        }
        *build = best;
    }

    fn mutate_skills(&mut self, build: &mut Build, total: u32, big: bool) {
        let trees: Vec<&ClassTree> = self.cfg.classes.iter().map(|c| self.ev.tree(*c)).collect();
        let spent: u32 = build
            .skills
            .points
            .values()
            .map(|&p| u32::from(p))
            .sum::<u32>()
            + u32::from(build.mastery[0])
            + u32::from(build.mastery[1]);
        let roll = if let Some(ms) = &self.cfg.main_skill
            && self.rng.r#gen::<f32>() < 0.5
        {
            // Half the moves touch the main skill or one of its modifiers.
            let mut targets: Vec<String> = vec![ms.clone()];
            if let Some(sk) = self.ev.find_skill(ms) {
                targets.extend(sk.modifiers.iter().cloned());
            }
            let target = &targets[self.rng.gen_range(0..targets.len())];
            let cap = self
                .ev
                .find_skill(target)
                .map(|s| s.max_level.min(26))
                .unwrap_or(26);
            let pts = build.skills.points.entry(target.clone()).or_insert(0);
            if self.rng.r#gen::<f32>() < 0.7 && *pts < cap && spent < total {
                *pts += 1;
            } else if *pts > 1 {
                *pts -= 1;
            }
            return;
        } else {
            self.rng.gen_range(0..4)
        };
        match roll {
            0 => {
                // +1 to a random learnable skill. Modifiers/transmuters of
                // OTHER skills are skipped (their stats are skill-specific
                // and don't help the main skill's damage).
                for _ in 0..24 {
                    let tree = trees[self.rng.gen_range(0..trees.len())];
                    let ci = trees.iter().position(|t| t.id == tree.id).unwrap();
                    let skill = &tree.skills[self.rng.gen_range(0..tree.skills.len())];
                    let is_mod = skill.type_name.contains("Modifier")
                        || skill.type_name.contains("Transmuter");
                    if is_mod && !self.is_main_skill_or_mod(&skill.path) {
                        continue;
                    }
                    if build.mastery[ci] >= skill.mastery_req as u16 && spent < total {
                        let pts = build.skills.points.entry(skill.path.clone()).or_insert(0);
                        if *pts < skill.max_level.min(if big { 26 } else { 22 }) {
                            *pts += 1;
                        }
                    }
                    break;
                }
            }
            1 => {
                // -1 from a random invested skill (seeded rng for
                // reproducibility, unlike HashMap iteration order).
                if !build.skills.points.is_empty() {
                    let mut keys: Vec<String> = build.skills.points.keys().cloned().collect();
                    keys.sort();
                    let k = &keys[self.rng.gen_range(0..keys.len())];
                    if let Some(e) = build.skills.points.get_mut(k)
                        && *e > 0
                    {
                        *e -= 1;
                    }
                }
            }
            2 => {
                // Shift a mastery point.
                let i = self.rng.gen_range(0..2);
                let j = 1 - i;
                if build.mastery[i] > 1 {
                    build.mastery[i] -= 1;
                    if build.mastery[j] < 50 {
                        build.mastery[j] += 1;
                    } else {
                        build.mastery[i] += 1;
                    }
                }
            }
            _ => {
                // Add a point to a mastery bar (up to 50).
                let i = self.rng.gen_range(0..2);
                if build.mastery[i] < 50 && spent < total {
                    build.mastery[i] += 1;
                }
            }
        }
    }

    fn eval(&self, build: &Build) -> BuildResult {
        let cfg = self.char_config(build);
        self.ev
            .evaluate_target(build, self.cfg.main_skill.as_deref(), &self.target(), &cfg)
    }

    fn skills_legal(&self, build: &Build) -> bool {
        build.skills.points.iter().all(|(path, &points)| {
            if points == 0 {
                return true;
            }
            self.cfg
                .classes
                .iter()
                .enumerate()
                .any(|(class_idx, class)| {
                    self.ev.tree(*class).skills.iter().any(|skill| {
                        skill.path == *path
                            && points <= skill.max_level
                            && build.mastery[class_idx] >= skill.mastery_req as u16
                    })
                })
        })
    }

    /// Beam search over devotion constellations (affinity + point budget).
    fn devotions_beam(&mut self, build: &mut Build, evals: &mut u64) {
        const MAX_PTS: u32 = 55;
        // Carry over the build's existing constellations with their true
        // point cost and affinity totals.
        let mut aff = [0.0f32; 5];
        let mut pts = 0u32;
        for path in &build.devotions.constellations {
            if let Some(stars) = self.ev.constellations.get(path) {
                pts += stars.len() as u32;
            }
            if let Some(a) = self.ev.affinity.get(path) {
                for k in 0..5 {
                    aff[k] += a[k].0;
                }
            }
        }
        let mut beam: Vec<(Build, [f32; 5], u32)> = vec![(build.clone(), aff, pts)];
        // Sorted so the search is independent of HashMap iteration order.
        let mut constellation_paths: Vec<&String> = self.ev.constellations.keys().collect();
        constellation_paths.sort();
        // Each round adds at least one star, so the point budget bounds the
        // number of rounds; we stop as soon as no constellation fits.
        for _round in 0..MAX_PTS {
            let mut next: Vec<(Build, [f32; 5], u32)> = Vec::new();
            for (b, aff, pts) in &beam {
                for path in &constellation_paths {
                    let stars = self.ev.constellations.get(*path).unwrap().len() as u32;
                    if pts + stars > MAX_PTS {
                        continue;
                    }
                    let (given, req) = {
                        let a = self.ev.affinity.get(*path);
                        match a {
                            Some(a) => (*a, *a),
                            None => ([(0.0, 0.0); 5], [(0.0, 0.0); 5]),
                        }
                    };
                    // Requirements must be met by current affinity.
                    let mut ok = true;
                    for k in 0..5 {
                        if req[k].1 > aff[k] {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        continue;
                    }
                    let mut cand = b.clone();
                    if cand.devotions.constellations.iter().any(|p| p == *path) {
                        continue;
                    }
                    cand.devotions.constellations.push((*path).clone());
                    let mut aff2 = *aff;
                    for k in 0..5 {
                        aff2[k] += given[k].0;
                    }
                    *evals += 1;
                    let _result = self.eval(&cand);
                    next.push((cand, aff2, pts + stars));
                }
            }
            next.sort_by(|a, b| {
                let ra = self.rank(&self.eval(&a.0));
                let rb = self.rank(&self.eval(&b.0));
                rb.partial_cmp(&ra).unwrap()
            });
            next.truncate(self.cfg.beam_width);
            if next.is_empty() {
                break;
            }
            beam = next;
        }
        if let Some((b, _, _)) = beam.first() {
            *build = b.clone();
        }
    }

    fn attributes_sa(&mut self, build: &mut Build, evals: &mut u64) {
        let total = charsheet::attribute_points_total(self.cfg.level);
        let mut cur = build.clone();
        let mut cur_f = self.fitness(&self.eval(&cur));
        let mut best = cur.clone();
        let mut best_f = cur_f;
        for _ in 0..800 {
            let mut cand = cur.clone();
            // Move one point between attributes.
            let from = self.rng.gen_range(0..3);
            let to = self.rng.gen_range(0..3);
            if cand.attributes[from] > 0 {
                cand.attributes[from] -= 1;
                cand.attributes[to] += 1;
            }
            let s: u32 = cand.attributes.iter().map(|&a| a as u32).sum();
            if s > total {
                continue;
            }
            if !self.gear_requirements_met(&cand) {
                continue;
            }
            *evals += 1;
            let f = self.fitness(&self.eval(&cand));
            if f > cur_f || self.rng.r#gen::<f32>() < 0.05 {
                cur = cand;
                cur_f = f;
                if f > best_f {
                    best = cur.clone();
                    best_f = f;
                }
            }
        }
        *build = best;
    }

    /// Try completing sets present in the build (1-piece sets get their other
    /// members swapped in when the target slots are free).
    fn set_repair(&mut self, build: &mut Build, pools: &Pools, items: &ItemDb, evals: &mut u64) {
        let _ = pools;
        // Link through SetRecord.members. Item.itemSetName is a display/tag
        // field in some records and is not guaranteed to equal the set DBR
        // path used as the map key.
        let set_counts: Vec<(&String, Vec<String>)> = self
            .ev
            .sets
            .iter()
            .filter_map(|(set_path, set)| {
                let equipped: Vec<String> = build
                    .gear
                    .items
                    .values()
                    .filter(|path| set.members.contains(path))
                    .cloned()
                    .collect();
                (!equipped.is_empty()).then_some((set_path, equipped))
            })
            .collect();
        let cur_f = self.fitness(&self.eval(build));
        let mut best = build.clone();
        let mut best_f = cur_f;
        // For each set with members, find which slots they occupy and try
        // equipping missing members.
        for (set, members) in set_counts {
            let set_rec = self.ev.sets.get(set);
            let Some(set_rec) = set_rec else { continue };
            let mut cand = build.clone();
            let mut changed = false;
            for member in &set_rec.members {
                if members.contains(member) {
                    continue;
                }
                // Which slot does this member fit?
                let Some(mut slot) = items
                    .by_path
                    .get(member)
                    .and_then(|&id| items.items.get(id as usize))
                    .map(|i| i.slot)
                else {
                    continue;
                };
                if slot == Slot::Ring1 {
                    let ring1_is_set = cand
                        .gear
                        .items
                        .get(&Slot::Ring1)
                        .is_some_and(|p| set_rec.members.contains(p));
                    slot = if !ring1_is_set {
                        Slot::Ring1
                    } else {
                        Slot::Ring2
                    };
                }
                cand.gear.items.insert(slot, member.clone());
                changed = true;
            }
            if changed
                && (!loadout_legal(items, &cand.gear.items) || !self.gear_requirements_met(&cand))
            {
                continue;
            }
            if changed {
                *evals += 1;
                let f = self.fitness(&self.eval(&cand));
                if f > best_f {
                    best = cand;
                    best_f = f;
                }
            }
        }
        *build = best;
    }

    fn gear_requirements_met(&self, build: &Build) -> bool {
        if build.gear.items.is_empty() {
            return true;
        }
        let cfg = self.char_config(build);
        let mut base = vec![0.0; self.ev.vocab.len()];
        charsheet::fold_character(&mut base, self.ev.vocab, &cfg);
        self.ev.fold_skills(&mut base, build);
        self.ev.fold_devotions(&mut base, build);
        build.gear.items.values().all(|path| {
            self.ev
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.ev.items.items.get(id as usize))
                .is_some_and(|item| {
                    item_requirements_met(item, &base, self.ev.vocab, self.cfg.level)
                })
        })
    }
}

/// Does an augment/component slot flag apply to the given equipment slot?
fn flag_matches_slot(flag: &str, slot: Slot) -> bool {
    match slot {
        Slot::Head => flag == "head",
        Slot::Shoulders => flag == "shoulders",
        Slot::Chest => flag == "chest",
        Slot::Hands => flag == "hands",
        Slot::Legs => flag == "legs",
        Slot::Waist => flag == "waist",
        Slot::Feet => flag == "feet",
        Slot::Amulet => flag == "amulet",
        Slot::Medal => flag == "medal",
        Slot::Ring1 | Slot::Ring2 => flag == "ring" || flag == "bracelet",
        Slot::MainHand => matches!(
            flag,
            "axe"
                | "axe2h"
                | "dagger"
                | "mace"
                | "mace2h"
                | "scepter"
                | "spear2h"
                | "sword"
                | "sword2h"
                | "gun1h"
                | "gun2h"
        ),
        Slot::OffHand => matches!(flag, "shield" | "offhand" | "focus"),
        Slot::Relic => flag == "relic",
    }
}

/// Build the per-slot candidate pools from the item db.
///
/// `augments`/`components` hold indices into the db's own `augments` and
/// `components` collections (separate from `items`), filtered by each
/// slot's applicability flags.
fn build_pools(items: &ItemDb) -> Pools {
    let mut pools = Pools {
        items: std::array::from_fn(|_| Vec::new()),
        augments: std::array::from_fn(|_| Vec::new()),
        components: std::array::from_fn(|_| Vec::new()),
    };
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        pools.items[slot_idx] = items.by_slot[slot_idx].clone();
        for (id, aug) in items.augments.iter().enumerate() {
            if aug
                .augment_slots
                .iter()
                .any(|(flag, _)| flag_matches_slot(flag, *slot))
            {
                pools.augments[slot_idx].push(id as u32);
            }
        }
        for (id, comp) in items.components.iter().enumerate() {
            if comp
                .augment_slots
                .iter()
                .any(|(flag, _)| flag_matches_slot(flag, *slot))
            {
                pools.components[slot_idx].push(id as u32);
            }
        }
    }
    pools
}

/// Every (augment, component) combination for one slot, including "leave
/// empty" for either. The `usize` values are indices into the item db's
/// `augments`/`components` collections.
fn addon_candidates<'a>(
    aug_pool: &'a [u32],
    comp_pool: &'a [u32],
) -> impl Iterator<Item = (Option<usize>, Option<usize>)> + 'a {
    let augs = aug_pool.iter().map(|&id| Some(id as usize)).chain([None]);
    augs.flat_map(move |a| {
        let comps = comp_pool.iter().map(|&id| Some(id as usize)).chain([None]);
        comps.map(move |c| (a, c))
    })
}

/// Basic loadout legality: a two-handed main-hand weapon cannot coexist with
/// an offhand item.
fn loadout_legal(items: &ItemDb, gear: &HashMap<Slot, String>) -> bool {
    let Some(mh) = gear.get(&Slot::MainHand) else {
        return true;
    };
    let two_hand = items
        .by_path
        .get(mh)
        .map(|&id| items.items[id as usize].two_hand)
        .unwrap_or(false);
    !(two_hand && gear.contains_key(&Slot::OffHand))
}

/// Requirements are checked against the character and already-equipped
/// prefix, before applying the candidate item's own stats.
fn item_requirements_met(
    item: &crate::items::Item,
    base: &[f32],
    vocab: &crate::vocab::StatVocab,
    level: u32,
) -> bool {
    let stat = |name: &str| {
        vocab
            .get(name)
            .and_then(|i| base.get(i as usize))
            .copied()
            .unwrap_or(0.0)
    };
    level >= item.reqs[0]
        && stat("characterStrength") >= item.reqs[1] as f32
        && stat("characterDexterity") >= item.reqs[2] as f32
        && stat("characterIntelligence") >= item.reqs[3] as f32
}

/// Two builds are the same loadout+skills if every searchable field matches.
fn builds_equal(a: &Build, b: &Build) -> bool {
    a.classes == b.classes
        && a.mastery == b.mastery
        && a.attributes == b.attributes
        && a.skills.points == b.skills.points
        && a.devotions.constellations == b.devotions.constellations
        && a.gear.items == b.gear.items
        && a.gear.augment == b.gear.augment
        && a.gear.component == b.gear.component
        && a.main_skill == b.main_skill
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::{Classification, Item, slot_index};

    fn empty_db() -> ItemDb {
        ItemDb {
            items: vec![],
            by_path: HashMap::new(),
            augments: vec![],
            components: vec![],
            prefixes: vec![],
            suffixes: vec![],
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: HashMap::new(),
        }
    }

    fn gear_item(path: &str, slot: Slot, two_hand: bool) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: String::new(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: vec![],
            conversions: vec![],
            skill_bonuses: vec![],
            pierce_ratio: 0.0,
            augment_slots: vec![],
            links: vec![],
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            two_hand,
        }
    }

    fn addon(path: &str, flags: Vec<(&str, bool)>) -> Item {
        let mut it = gear_item(path, Slot::Amulet, false);
        it.augment_slots = flags.into_iter().map(|(f, b)| (f.to_string(), b)).collect();
        it
    }

    #[test]
    fn ring_items_fill_both_ring_pools() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("ring-a", Slot::Ring1, false),
            gear_item("head-a", Slot::Head, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        db.by_path = HashMap::from([("ring-a".to_string(), 0u32), ("head-a".to_string(), 1u32)]);
        db.by_slot[slot_index(Slot::Ring1)].push(0);
        db.by_slot[slot_index(Slot::Ring2)].push(0);
        db.by_slot[slot_index(Slot::Head)].push(1);

        let pools = build_pools(&db);
        assert_eq!(pools.items[slot_index(Slot::Ring1)], vec![0]);
        assert_eq!(pools.items[slot_index(Slot::Ring2)], vec![0]);
        assert_eq!(pools.items[slot_index(Slot::Head)], vec![1]);
        assert!(pools.items[slot_index(Slot::MainHand)].is_empty());
    }

    #[test]
    fn pools_filter_augments_and_components_by_slot_flags() {
        let mut db = empty_db();
        db.augments = vec![
            addon("aug-head", vec![("head", true)]),
            addon("aug-ring", vec![("ring", true)]),
            addon("aug-none", vec![]),
        ];
        db.components = vec![addon("comp-shield", vec![("shield", true)])];

        let pools = build_pools(&db);
        assert_eq!(pools.augments[slot_index(Slot::Head)], vec![0]);
        assert_eq!(pools.augments[slot_index(Slot::Ring1)], vec![1]);
        assert_eq!(pools.augments[slot_index(Slot::Ring2)], vec![1]);
        assert!(pools.augments[slot_index(Slot::MainHand)].is_empty());
        assert_eq!(pools.components[slot_index(Slot::OffHand)], vec![0]);
        assert!(pools.components[slot_index(Slot::Head)].is_empty());
        // Augments and components live in separate pools/collections.
        assert!(pools.components[slot_index(Slot::Ring1)].is_empty());
    }

    #[test]
    fn addon_candidates_cover_every_pool_pair_and_none() {
        let augs = vec![3u32, 7u32];
        let comps = vec![9u32];
        let cands: Vec<(Option<usize>, Option<usize>)> = addon_candidates(&augs, &comps).collect();
        assert_eq!(cands.len(), (augs.len() + 1) * (comps.len() + 1));
        assert!(cands.contains(&(None, None)));
        assert!(cands.contains(&(Some(3), None)));
        assert!(cands.contains(&(Some(7), None)));
        assert!(cands.contains(&(None, Some(9))));
        assert!(cands.contains(&(Some(3), Some(9))));
        assert!(cands.contains(&(Some(7), Some(9))));
    }

    #[test]
    fn loadout_legal_rejects_two_hander_with_offhand() {
        let mut db = empty_db();
        db.items = vec![
            gear_item("big", Slot::MainHand, true),
            gear_item("small", Slot::MainHand, false),
            gear_item("board", Slot::OffHand, false),
        ];
        for (i, it) in db.items.iter_mut().enumerate() {
            it.id = i as u32;
        }
        db.by_path = HashMap::from([
            ("big".to_string(), 0u32),
            ("small".to_string(), 1u32),
            ("board".to_string(), 2u32),
        ]);

        let two_and_off = HashMap::from([
            (Slot::MainHand, "big".to_string()),
            (Slot::OffHand, "board".to_string()),
        ]);
        assert!(!loadout_legal(&db, &two_and_off));

        let one_and_off = HashMap::from([
            (Slot::MainHand, "small".to_string()),
            (Slot::OffHand, "board".to_string()),
        ]);
        assert!(loadout_legal(&db, &one_and_off));

        let two_alone = HashMap::from([(Slot::MainHand, "big".to_string())]);
        assert!(loadout_legal(&db, &two_alone));

        let off_alone = HashMap::from([(Slot::OffHand, "board".to_string())]);
        assert!(loadout_legal(&db, &off_alone));
    }

    #[test]
    fn builds_equal_detects_identical_and_distinct() {
        let a = Build {
            classes: [1, 2],
            mastery: [35, 40],
            ..Default::default()
        };
        let b = Build {
            classes: [1, 2],
            mastery: [35, 40],
            ..Default::default()
        };
        let c = Build {
            classes: [1, 3],
            mastery: [35, 40],
            ..Default::default()
        };
        assert!(builds_equal(&a, &b));
        assert!(!builds_equal(&a, &c));
    }

    #[test]
    fn slot_flags_match_expected_slots() {
        assert!(flag_matches_slot("head", Slot::Head));
        assert!(!flag_matches_slot("head", Slot::Chest));
        assert!(flag_matches_slot("ring", Slot::Ring1));
        assert!(flag_matches_slot("bracelet", Slot::Ring2));
        assert!(!flag_matches_slot("ring", Slot::Amulet));
        assert!(flag_matches_slot("sword2h", Slot::MainHand));
        assert!(flag_matches_slot("gun1h", Slot::MainHand));
        assert!(!flag_matches_slot("shield", Slot::MainHand));
        assert!(flag_matches_slot("shield", Slot::OffHand));
        assert!(flag_matches_slot("focus", Slot::OffHand));
        assert!(!flag_matches_slot("offhand", Slot::MainHand));
    }
}
