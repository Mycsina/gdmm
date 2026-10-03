//! Incremental build evaluation: a `BuildDelta` mutates one build
//! while tracking which subsystem slices of the stat fold are dirty, so a
//! change to one gear slot recomputes only the gear-dependent slice and the
//! unchanged branches (skills, devotions, attributes) short-circuit.
//!
//! The fold is decomposed exactly like the full path's:
//!
//! - `char_part`  — `charsheet::fold_character` (attributes/level);
//! - `gear_part`  — `fold_gear` + `fold_sets` (gear, affixes, addons, sets);
//! - `skill_part` — `fold_skills_scoped` (mastery bars + skill points, plus
//!   the combat stats and the point totals it produces);
//! - `devo_part`  — `fold_devotions`.
//!
//! `fold` recombines them in the full path's order (character, gear+sets,
//! skills, devotions). f32 addition is not associative, so the recombined
//! base agrees with `fold_build_base` within a few ULPs per index — the
//! metamorphic test compares evaluations within a relative tolerance of
//! 1e-3, which is far above the grouping noise.
//!
//! Skill legality / devotion affinity / attribute handling never re-run on a
//! gear change. The skill slice is only marked dirty when the *skill-bonus
//! map* (every gear-granted `+X to skill` level, including set tiers) really
//! changed: a boots swap without +skills and without set membership keeps
//! `ticks.skills` at zero. `DeltaTicks` exposes the per-slice recompute
//! counters so tests can observe exactly that.

use std::collections::HashMap;

use crate::build::BuildResult;
use crate::build::Evaluator;
use gd_model::build_spec::Build;
use gd_model::charsheet::{self, CharConfig};
use gd_model::damage::TargetProfile;
use gd_model::items::{SLOTS, Slot};
use gd_model::vocab::SparseStat;

/// How many times each subsystem slice of the fold was recomputed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeltaTicks {
    pub attributes: u64,
    pub gear: u64,
    pub devotions: u64,
    pub skills: u64,
}

/// Which slices are currently dirty (awaiting `fold`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyFlags {
    pub attributes: bool,
    pub gear: bool,
    pub devotions: bool,
    pub skills: bool,
}

/// One incrementally-evaluated build: the authoritative `Build` plus the
/// decomposed fold fragments and the dirty flags that decide what the next
/// `fold` recomputes.
pub struct BuildDelta<'a> {
    ev: &'a Evaluator<'a>,
    cfg: CharConfig,
    build: Build,
    char_part: Vec<f32>,
    gear_part: Vec<f32>,
    devo_part: Vec<f32>,
    skill_part: Vec<f32>,
    /// The parallel fixed/min-only flat pool of each slice (see
    /// `Evaluator::accumulate_min_only`).
    char_pool: Vec<f32>,
    gear_pool: Vec<f32>,
    devo_pool: Vec<f32>,
    skill_pool: Vec<f32>,
    combat: Vec<SparseStat>,
    skill_points: u32,
    devotion_points: u32,
    /// Every gear-granted skill level (items, affixes, addons, relic bonus,
    /// set tiers) per skill path: the gear-side input of the skill slice.
    /// A gear change recomputes this cheap map and only marks the skill
    /// slice dirty when it really changed.
    skill_bonus: HashMap<String, u8>,
    ticks: DeltaTicks,
    dirty: DirtyFlags,
    full_base: Vec<f32>,
    full_pool: Vec<f32>,
}

impl<'a> BuildDelta<'a> {
    /// Full fold of the given build (the reference path: all four slices
    /// recomputed once).
    pub fn new(ev: &'a Evaluator<'a>, build: Build, cfg: CharConfig) -> Self {
        let len = ev.vocab.len();
        let mut char_part = vec![0.0; len];
        charsheet::fold_character(&mut char_part, ev.vocab, &cfg);
        let mut gear_part = vec![0.0; len];
        let mut gear_pool = vec![0.0; len];
        ev.fold_gear(&mut gear_part, &mut gear_pool, &build);
        ev.fold_sets(&mut gear_part, &mut gear_pool, &build);
        let mut devo_part = vec![0.0; len];
        let mut devo_pool = vec![0.0; len];
        ev.fold_devotions(&mut devo_part, &mut devo_pool, &build);
        let mut skill_part = vec![0.0; len];
        let mut skill_pool = vec![0.0; len];
        let skill_fold = ev.fold_skills_scoped(&mut skill_part, &mut skill_pool, &build);
        let devotion_points = if build.devotions.stars.is_empty() {
            build
                .devotions
                .constellations
                .iter()
                .filter_map(|c| ev.constellations.get(c))
                .map(|stars| stars.len() as u32)
                .sum()
        } else {
            build.devotions.stars.len() as u32
        };
        let skill_bonus = Self::gear_skill_bonus_map(ev, &build);
        let mut this = Self {
            ev,
            cfg,
            build,
            char_part,
            gear_part,
            devo_part,
            skill_part,
            char_pool: vec![0.0; len],
            gear_pool,
            devo_pool,
            skill_pool,
            combat: skill_fold.combat_stats,
            skill_points: skill_fold.points_spent,
            devotion_points,
            skill_bonus,
            ticks: DeltaTicks {
                attributes: 1,
                gear: 1,
                devotions: 1,
                skills: 1,
            },
            dirty: DirtyFlags::default(),
            full_base: vec![0.0; len],
            full_pool: vec![0.0; len],
        };
        this.recombine();
        this
    }

    /// The current build (read-only view).
    pub fn build(&self) -> &Build {
        &self.build
    }

    /// The current character config (maintained by the mutators so it always
    /// equals `CharConfig::from_allocations`).
    pub fn cfg(&self) -> &CharConfig {
        &self.cfg
    }

    /// Consume the delta and return the build.
    pub fn into_build(self) -> Build {
        self.build
    }

    /// The per-slice recompute counters (a gear-only change keeps every
    /// other slice at zero).
    pub fn ticks(&self) -> DeltaTicks {
        self.ticks
    }

    /// The currently dirty slices.
    pub fn dirty(&self) -> DirtyFlags {
        self.dirty
    }

    /// Recompute every dirty slice and return the combined base. The
    /// combination order mirrors the full path (character, gear+sets,
    /// skills, devotions), so the result agrees with a full fold within
    /// f32 grouping noise.
    pub fn fold(&mut self) -> &[f32] {
        if self.dirty.attributes {
            self.char_part.fill(0.0);
            self.char_pool.fill(0.0);
            charsheet::fold_character(&mut self.char_part, self.ev.vocab, &self.cfg);
            self.ticks.attributes += 1;
            self.dirty.attributes = false;
        }
        if self.dirty.gear {
            self.gear_part.fill(0.0);
            self.gear_pool.fill(0.0);
            self.ev
                .fold_gear(&mut self.gear_part, &mut self.gear_pool, &self.build);
            self.ev
                .fold_sets(&mut self.gear_part, &mut self.gear_pool, &self.build);
            let new_bonus = Self::gear_skill_bonus_map(self.ev, &self.build);
            if new_bonus != self.skill_bonus {
                self.skill_bonus = new_bonus;
                self.dirty.skills = true;
            }
            self.ticks.gear += 1;
            self.dirty.gear = false;
        }
        if self.dirty.devotions {
            self.devo_part.fill(0.0);
            self.devo_pool.fill(0.0);
            self.devotion_points =
                self.ev
                    .fold_devotions(&mut self.devo_part, &mut self.devo_pool, &self.build);
            self.ticks.devotions += 1;
            self.dirty.devotions = false;
        }
        if self.dirty.skills {
            self.skill_part.fill(0.0);
            self.skill_pool.fill(0.0);
            let fold =
                self.ev
                    .fold_skills_scoped(&mut self.skill_part, &mut self.skill_pool, &self.build);
            self.combat = fold.combat_stats;
            self.skill_points = fold.points_spent;
            self.ticks.skills += 1;
            self.dirty.skills = false;
        }
        self.recombine();
        &self.full_base
    }

    /// The folded dense base (recomputing dirty slices first).
    pub fn base(&mut self) -> &[f32] {
        self.fold()
    }

    /// The skill fold's combat stats (pet debuffs), valid after `fold`.
    pub fn combat_stats(&mut self) -> &[SparseStat] {
        self.fold();
        &self.combat
    }

    /// Points spent by the skill slice (mastery bars + skills).
    pub fn skill_points(&mut self) -> u32 {
        self.fold();
        self.skill_points
    }

    /// Points spent by the devotion slice.
    pub fn devotion_points(&mut self) -> u32 {
        self.fold();
        self.devotion_points
    }

    /// The combined fixed/min-only flat pool (valid after `fold`).
    pub fn min_only(&mut self) -> &[f32] {
        self.fold();
        &self.full_pool
    }

    /// Combine the four fragments in the full path's fold order.
    fn recombine(&mut self) {
        self.full_base.clear();
        self.full_base.extend_from_slice(&self.char_part);
        self.full_pool.clear();
        self.full_pool.extend_from_slice(&self.char_pool);
        for i in 0..self.full_base.len() {
            self.full_base[i] += self.gear_part[i];
            self.full_pool[i] += self.gear_pool[i];
        }
        for i in 0..self.full_base.len() {
            self.full_base[i] += self.skill_part[i];
            self.full_pool[i] += self.skill_pool[i];
        }
        for i in 0..self.full_base.len() {
            self.full_base[i] += self.devo_part[i];
            self.full_pool[i] += self.devo_pool[i];
        }
    }

    // ---- mutators: mutate the build and mark the affected slices ----

    pub fn set_attributes(&mut self, attributes: [u16; 3]) {
        self.build.attributes = attributes;
        self.cfg = CharConfig::from_allocations(self.build.level, attributes, self.build.mastery);
        self.dirty.attributes = true;
    }

    pub fn set_mastery(&mut self, ci: usize, points: u16) {
        self.build.mastery[ci] = points;
        self.cfg = CharConfig::from_allocations(
            self.build.level,
            self.build.attributes,
            self.build.mastery,
        );
        // Mastery stats fold in the skill slice (fold_skills_scoped).
        self.dirty.skills = true;
    }

    pub fn set_classes(&mut self, classes: [u8; 2]) {
        self.build.classes = classes;
        self.dirty.skills = true;
    }

    pub fn set_skill_points(&mut self, path: &str, points: u8) {
        if points == 0 {
            self.build.skills.points.remove(path);
        } else {
            self.build.skills.points.insert(path.to_string(), points);
        }
        self.dirty.skills = true;
    }

    pub fn set_gear_item(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.items, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_gear_prefix(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.prefix, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_gear_suffix(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.suffix, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_gear_ascended(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.ascended, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_gear_augment(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.augment, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_gear_component(&mut self, slot: Slot, path: Option<String>) {
        Self::set_map_entry(&mut self.build.gear.component, slot, path);
        self.dirty.gear = true;
    }

    pub fn set_relic_bonus(&mut self, path: Option<String>) {
        self.build.gear.relic_bonus = path;
        self.dirty.gear = true;
    }

    fn set_map_entry(map: &mut HashMap<Slot, String>, slot: Slot, path: Option<String>) {
        match path {
            Some(p) => {
                map.insert(slot, p);
            }
            None => {
                map.remove(&slot);
            }
        }
    }

    pub fn add_constellation(&mut self, path: &str) {
        if !self
            .build
            .devotions
            .constellations
            .iter()
            .any(|c| c == path)
        {
            self.build.devotions.constellations.push(path.to_string());
            self.dirty.devotions = true;
        }
    }

    pub fn remove_constellation(&mut self, path: &str) {
        let before = self.build.devotions.constellations.len();
        self.build.devotions.constellations.retain(|c| c != path);
        if self.build.devotions.constellations.len() != before {
            self.dirty.devotions = true;
        }
    }

    pub fn set_constellations(&mut self, constellations: Vec<String>) {
        self.build.devotions.constellations = constellations;
        self.dirty.devotions = true;
    }

    /// Replace the constellation representation and clear exact stars. This
    /// is the complete-build mutation used by interaction layers.
    pub fn set_constellations_exclusive(&mut self, constellations: Vec<String>) {
        self.set_constellations(constellations);
        self.build.devotions.stars.clear();
    }

    pub fn set_stars(&mut self, stars: Vec<String>) {
        self.build.devotions.stars = stars;
        self.dirty.devotions = true;
    }

    /// Replace the exact-star representation and clear constellations. This
    /// is the complete-build mutation used by interaction layers.
    pub fn set_stars_exclusive(&mut self, stars: Vec<String>) {
        self.set_stars(stars);
        self.build.devotions.constellations.clear();
    }

    pub fn set_main_skill(&mut self, path: Option<String>) {
        self.build.main_skill = path;
    }

    // ---- evaluation ----

    /// Full evaluation against a list of target profiles, mirroring
    /// [`Evaluator::evaluate_targets`](crate::build::Evaluator::evaluate_targets)
    /// with the fold served by the incremental path.
    pub fn evaluate_targets(
        &mut self,
        main_skill: Option<&str>,
        targets: &[TargetProfile],
    ) -> Vec<BuildResult> {
        // Copy the base out so the immutable evaluator/build reads below do
        // not fight the mutable fold borrow. The fixed/min-only flat pool
        // rides alongside the base.
        let base = self.fold().to_vec();
        let min_only = self.min_only().to_vec();
        let mut sheet = charsheet::compute_sheet_refs(&base, &self.ev.sheet_refs);
        let resists_ok = charsheet::CONSTRAINT_RESISTS
            .iter()
            .all(|&t| sheet.resists[t as usize] >= 80.0);
        let energy_reserved = self.ev.toggle_reserved(&self.build, &base);
        self.ev.apply_attack_speed_display(&mut sheet, &self.build);
        let skill = main_skill.and_then(|p| self.ev.find_action_skill(p));
        targets
            .iter()
            .map(|target| {
                let mut dps = 0.0;
                let mut sheet_dps = 0.0;
                let mut rate = None;
                let mut dmg_breakdown = [0.0; gd_model::damage::N_TYPES];
                let mut dot_breakdown = [0.0; gd_model::damage::N_TYPES];
                let mut dot_dps = 0.0;
                let mut per_hit = [0.0; gd_model::damage::N_TYPES];
                let mut ticks_per_sec = 0.0;
                let mut rata_damage = 0.0;
                let mut energy_cost_per_sec = 0.0;
                let mut energy_cost_per_use = 0.0;
                let mut main_skill_cooldown = 0.0;
                let mut charges = 0.0;
                let mut sheet_per_hit = 0.0;
                let mut reset_chance = 0.0;
                let mut cast_time = 0.0;
                let mut reset_chain_casts = 0.0;
                let mut main_skill_clear = gd_model::clear::ClearScore::default();
                let mut leech = gd_model::leech::LeechReport::default();
                // Mirror the static path exactly —
                // first pass on the raw base for the fold's uptimes, then a
                // combat-base recompute when any modeled proc carries a stat
                // window (the incremental path must agree with the full
                // evaluation to the last digit).
                // Same mirror for the timed self-buff
                // fold — its weighted contribution merges first, then the
                // proc payload fold stacks on top.
                let mut result = if let Some(skill) = skill {
                    Some(self.ev.main_skill_dps(
                        &base,
                        &min_only,
                        &sheet,
                        &self.build,
                        skill,
                        &self.combat,
                        crate::build::DpsContext {
                            target,
                            include_set_bonuses: true,
                        },
                    ))
                } else {
                    None
                };
                let raw_rate = result.as_ref().map(|r| r.rate).unwrap_or(0.0);
                let buff_fold =
                    self.ev
                        .static_buff_fold(&self.build, target, &sheet, raw_rate as f64);
                let timed_buffs_owned = if self.ev.has_timed_buffs(&self.build) {
                    let fold = self.ev.timed_buff_fold(&self.build);
                    fold.has_stats().then_some(fold)
                } else {
                    None
                };
                let mut combat_owned: Option<(Vec<f32>, Vec<f32>)> = None;
                if let Some(timed) = &timed_buffs_owned {
                    let mut b = base.clone();
                    let mut m = min_only.clone();
                    self.ev.apply_timed_buff_fold(timed, &mut b, &mut m);
                    combat_owned = Some((b, m));
                }
                if buff_fold.has_stats() {
                    let (b, m) = match &combat_owned {
                        Some((b, m)) => buff_fold.combat_vectors(b, m),
                        None => buff_fold.combat_vectors(&base, &min_only),
                    };
                    combat_owned = Some((b, m));
                }
                if combat_owned.is_some()
                    && let (Some(skill), Some((cb, cm))) = (skill, combat_owned.as_ref())
                {
                    result = Some(self.ev.main_skill_dps(
                        cb,
                        cm,
                        &sheet,
                        &self.build,
                        skill,
                        &self.combat,
                        crate::build::DpsContext {
                            target,
                            include_set_bonuses: true,
                        },
                    ));
                }
                let (combat_base_ref, combat_min_ref): (&[f32], &[f32]) = match &combat_owned {
                    Some((b, m)) => (b.as_slice(), m.as_slice()),
                    None => (&base, &min_only),
                };
                // Mirror the static path's combat-consistent stream sheet.
                let combat_sheet_owned;
                let combat_sheet: &gd_model::charsheet::Sheet = if combat_owned.is_some() {
                    combat_sheet_owned =
                        charsheet::compute_sheet_refs(combat_base_ref, &self.ev.sheet_refs);
                    &combat_sheet_owned
                } else {
                    &sheet
                };
                let proc_buffs = self.ev.buff_fold_report(
                    &buff_fold,
                    false,
                    "static mode: uptime from the documented default rates \
                     (main skill's isolated rate / default encounter)",
                );
                if let Some(r) = &result {
                    dps = r.dps;
                    sheet_dps = r.sheet_dps;
                    rate = Some(r.rate);
                    charges = r.charges;
                    sheet_per_hit = r.sheet_per_hit;
                    dmg_breakdown = r.dmg_breakdown;
                    dot_breakdown = r.dot_breakdown;
                    dot_dps = r.dot_dps;
                    per_hit = r.per_hit;
                    ticks_per_sec = r.ticks_per_sec;
                    rata_damage = r.rata_damage;
                    energy_cost_per_sec = r.energy_cost_per_sec;
                    energy_cost_per_use = r.energy_cost_per_use;
                    main_skill_cooldown = r.cooldown;
                    reset_chance = r.reset_chance;
                    cast_time = r.cast_time;
                    reset_chain_casts = r.reset_chain_casts;
                    main_skill_clear = r.clear;
                    leech = r.leech.clone();
                }
                let pets = if self.ev.has_allocated_pets(&self.build) {
                    let rr =
                        self.ev
                            .compute_rr(combat_base_ref, &self.build, target.freeze_eligible);
                    self.ev.pet_dps(&self.build, target, &rr)
                } else {
                    Vec::new()
                };
                for pet in &pets {
                    leech.add_exclusion(
                        &pet.path,
                        gd_model::leech::LeechDamageKind::Pet,
                        pet.dps,
                        "pet damage heals the pet, not the player",
                    );
                }
                // The incremental path mirrors the
                // static fold's trigger-stream scheduling exactly (same
                // helper, same assumptions). On the combat base,
                // like the full path.
                let main_rate = rate.unwrap_or(0.0);
                let proc_summary = self.ev.static_trigger_stream(
                    &self.build,
                    target,
                    combat_base_ref,
                    combat_min_ref,
                    combat_sheet,
                    main_rate,
                    &mut leech,
                );
                let dps = dps + proc_summary.total_dps as f32;
                self.ev.add_unmodeled_item_skill_leech_exclusions(
                    &self.build,
                    &mut leech,
                    false,
                    &proc_summary.grants,
                );
                let grant_reports = self
                    .ev
                    .grant_reports(&self.build, false, &proc_summary.grants);
                // Mirror the static path's metrics block: the main
                // button pair carries this target's rate.
                let metrics = gd_model::skills::count_button_metrics(
                    &self.build,
                    self.ev.trees,
                    skill.map(|s| (s, rate.unwrap_or(1.5))),
                )
                .merged_with(&self.ev.grant_button_metrics(&self.build));
                BuildResult {
                    sheet: sheet.clone(),
                    dps,
                    sheet_dps,
                    rate: rate.unwrap_or(1.5),
                    sheet_rate: rate.unwrap_or(1.5),
                    charges,
                    sheet_per_hit,
                    dmg_breakdown,
                    dot_breakdown,
                    dot_dps,
                    per_hit,
                    ticks_per_sec,
                    rata_damage,
                    pets,
                    skill_points: self.skill_points,
                    devotion_points: self.devotion_points,
                    energy_cost_per_sec,
                    energy_cost_per_use,
                    energy_reserved,
                    main_skill_cooldown,
                    reset_chance,
                    cast_time,
                    reset_chain_casts,
                    active_skills: metrics.legacy_active_count,
                    metrics,
                    resists_ok,
                    clear: main_skill_clear,
                    rotation: None,
                    leech,
                    grants: grant_reports,
                    proc_buffs,
                    timed_buffs: timed_buffs_owned.map(|f| f.rows).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Single-target wrapper of [`evaluate_targets`](Self::evaluate_targets).
    pub fn evaluate_target(
        &mut self,
        main_skill: Option<&str>,
        target: &TargetProfile,
    ) -> BuildResult {
        self.evaluate_targets(main_skill, &[*target]).pop().unwrap()
    }

    /// The gear-granted skill-level map, per skill path: the exact gear-side
    /// input of `fold_skills_scoped`'s effective-level math (item + affix +
    /// augment + component + relic-bonus + set-tier bonuses, including the
    /// `_classtree_classNN.dbr` / mastery-bar aliases). The full-fold
    /// `gear_skill_bonus` resolves each skill to its FIRST tree; the map
    /// over-approximates for multi-tree skills (it adds a mastery pair to
    /// every tree it names), which is safe here: the map only decides
    /// whether the skill slice is marked dirty, and
    /// `map unchanged => every gear_skill_bonus unchanged`.
    fn gear_skill_bonus_map(ev: &Evaluator, build: &Build) -> HashMap<String, u8> {
        let mut map: HashMap<String, u8> = HashMap::new();
        // tree path (classtree alias or the mastery bar record) -> the
        // skills of that tree, for the mastery-bonus aliases.
        let mut tree_aliases: HashMap<String, Vec<String>> = HashMap::new();
        for t in ev.trees {
            let tree_path = format!(
                "records/skills/playerclass{:02}/_classtree_class{:02}.dbr",
                t.id, t.id
            );
            let skills: Vec<String> = t.skills.iter().map(|s| s.path.clone()).collect();
            tree_aliases.insert(tree_path, skills.clone());
            tree_aliases.insert(t.mastery.path.clone(), skills);
        }
        let add_pairs = |map: &mut HashMap<String, u8>, pairs: &[(String, u8)]| {
            for (path, lvl) in pairs {
                let entry = map.entry(path.clone()).or_insert(0);
                *entry = entry.saturating_add(*lvl);
                // Mastery aliases grant the level to every skill of the tree.
                if let Some(skills) = tree_aliases.get(path.as_str()) {
                    for skill in skills {
                        let entry = map.entry(skill.clone()).or_insert(0);
                        *entry = entry.saturating_add(*lvl);
                    }
                }
            }
        };
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            let equipped = ev
                .items
                .by_path
                .get(path)
                .and_then(|&id| ev.items.items.get(id as usize));
            let affix_eligible = equipped.is_some_and(|item| {
                matches!(
                    item.classification,
                    gd_model::items::Classification::Magical
                        | gd_model::items::Classification::Rare
                )
            });
            if let Some(item) = equipped {
                add_pairs(&mut map, &item.skill_bonuses);
                add_pairs(&mut map, &item.mastery_bonuses);
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = ev
                        .items
                        .prefixes
                        .iter()
                        .chain(ev.items.suffixes.iter())
                        .find(|a| a.path == *path)
                    && affix_eligible
                {
                    add_pairs(&mut map, &affix.skill_bonuses);
                    add_pairs(&mut map, &affix.mastery_bonuses);
                }
            }
            if let Some(path) = build.gear.ascended.get(slot)
                && let Some(affix) = ev.items.prefixes.iter().find(|item| item.path == *path)
            {
                add_pairs(&mut map, &affix.skill_bonuses);
                add_pairs(&mut map, &affix.mastery_bonuses);
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(augment) = ev.items.augments.iter().find(|a| a.path == *path)
            {
                add_pairs(&mut map, &augment.skill_bonuses);
                add_pairs(&mut map, &augment.mastery_bonuses);
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(component) = ev.items.components.iter().find(|c| c.path == *path)
            {
                add_pairs(&mut map, &component.skill_bonuses);
                add_pairs(&mut map, &component.mastery_bonuses);
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = ev.items.relic_bonuses.iter().find(|b| b.path == path)
        {
            add_pairs(&mut map, &bonus.skill_bonuses);
            add_pairs(&mut map, &bonus.mastery_bonuses);
        }
        for (set_path, count) in {
            let mut counts: HashMap<&str, u32> = HashMap::new();
            for slot in SLOTS {
                let Some(path) = build.gear.items.get(slot) else {
                    continue;
                };
                if let Some(sets) = ev.item_sets.get(path) {
                    for sp in sets {
                        *counts.entry(sp.as_str()).or_insert(0) += 1;
                    }
                }
            }
            counts
        } {
            let Some(set) = ev.sets.get(set_path) else {
                continue;
            };
            let tier = (count as usize).saturating_sub(1);
            if let Some(bonuses) = set.skill_bonuses.get(tier) {
                add_pairs(&mut map, bonuses);
            }
            if let Some(bonuses) = set.mastery_bonuses.get(tier) {
                add_pairs(&mut map, bonuses);
            }
        }
        map
    }
}
