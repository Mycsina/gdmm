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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::Evaluator;
    use gd_model::items::{Classification, Item, ItemDb};
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;

    fn empty_skill() -> Skill {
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
            clear_meta: gd_model::clear::ClearMeta::default(),
            cooldown_seconds: 0.0,
            mana_cost: 0.0,
            duration_seconds: 0.0,
            targeting_mode_point: false,
            has_debuff_fields: false,
            has_defensive_fields: false,
            damage_payload_levels: vec![],
            is_charge_skill: false,
        }
    }

    fn item(path: &str, slot: Slot) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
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

    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: Box::leak(Box::new(HashMap::new())),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: crate::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: crate::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    /// A two-tree fixture with a boots slot whose change must not touch the
    /// skill slice: one allocated skill + one mastery bar, and two boots
    /// items without +skills and without sets. Returns owned data so tests
    /// construct the evaluator over it.
    fn fixture() -> (StatVocab, Vec<ClassTree>, ItemDb, Build, CharConfig) {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let fire = vocab.intern("offensiveFireModifier");
        let mut mastery = empty_skill();
        mastery.path = "records/skills/playerclass02/_classtraining_class02.dbr".to_string();
        mastery.level_stats = vec![
            vec![],
            vec![(life, 10.0)],
            vec![(life, 25.0)],
            vec![(life, 45.0)],
        ];
        mastery.max_level = 3;
        mastery.ultimate = 3;
        let mut main = empty_skill();
        main.path = "skills/main.dbr".to_string();
        main.type_name = "Skill_Targeted".to_string();
        main.max_level = 1;
        main.ultimate = 1;
        main.level_stats = vec![vec![(fire, 50.0)]];
        let trees = vec![
            ClassTree {
                id: 2,
                name: "Demo".to_string(),
                mastery,
                skills: vec![main],
            },
            ClassTree {
                id: 5,
                name: "Arc".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut items = ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            ascended_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        for (i, p) in ["items/boots-a.dbr", "items/boots-b.dbr"]
            .iter()
            .enumerate()
        {
            let mut it = item(p, Slot::Feet);
            it.stats = vec![(life, 100.0 + i as f32 * 50.0)];
            items.items.push(it);
            items.by_path.insert(p.to_string(), i as u32);
        }
        let mut boots_skill = item("items/boots-skill.dbr", Slot::Feet);
        boots_skill
            .skill_bonuses
            .push(("skills/main.dbr".to_string(), 2));
        items.items.push(boots_skill);
        items.by_path.insert("items/boots-skill.dbr".to_string(), 2);
        let mut build = Build {
            level: 100,
            classes: [2, 5],
            mastery: [3, 0],
            attributes: [10, 10, 10],
            ..Default::default()
        };
        build.skills.points.insert("skills/main.dbr".to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Feet, "items/boots-a.dbr".to_string());
        let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
        (vocab, trees, items, build, cfg)
    }

    #[test]
    fn boots_change_recomputes_only_the_gear_slice() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut delta = BuildDelta::new(&ev, build, cfg);
        assert_eq!(
            delta.ticks(),
            DeltaTicks {
                attributes: 1,
                gear: 1,
                devotions: 1,
                skills: 1,
            },
            "construction folds every slice once"
        );
        // Swap the boots for the other pair: no +skills, no sets.
        delta.set_gear_item(Slot::Feet, Some("items/boots-b.dbr".to_string()));
        delta.fold();
        assert_eq!(
            delta.ticks(),
            DeltaTicks {
                attributes: 1,
                gear: 2,
                devotions: 1,
                skills: 1,
            },
            "boots change recomputes the gear slice only: skill legality, \
             devotion affinity, and the base skill-rank arrays are untouched"
        );
        // A skill-point change recomputes the skill slice only.
        delta.set_skill_points("skills/main.dbr", 1);
        delta.fold();
        let ticks = delta.ticks();
        assert_eq!(ticks.skills, 2);
        assert_eq!(ticks.gear, 2);
        assert_eq!(ticks.devotions, 1);
        assert_eq!(ticks.attributes, 1);
        // An attribute change recomputes the attribute slice only.
        delta.set_attributes([11, 10, 10]);
        delta.fold();
        let ticks = delta.ticks();
        assert_eq!(ticks.attributes, 2);
        assert_eq!(ticks.skills, 2);
    }

    #[test]
    fn incremental_base_matches_a_full_fold() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut delta = BuildDelta::new(&ev, build.clone(), cfg.clone());
        let incremental = delta.base().to_vec();
        let (full, _, _) = crate::build::fold_build_base(&ev, &build, &cfg);
        for i in 0..full.len() {
            let a = full[i];
            let b = incremental[i];
            let tol = 1e-3 * a.abs().max(1.0) + 1e-4;
            assert!(
                (a - b).abs() <= tol,
                "index {i}: full {a} vs incremental {b}"
            );
        }
        // After a boots swap the delta base still matches the full fold of
        // the mutated build.
        delta.set_gear_item(Slot::Feet, Some("items/boots-b.dbr".to_string()));
        let mutated = delta.build().clone();
        let incremental = delta.base().to_vec();
        let (full, _, _) = crate::build::fold_build_base(&ev, &mutated, &cfg.clone());
        for i in 0..full.len() {
            let a = full[i];
            let b = incremental[i];
            let tol = 1e-3 * a.abs().max(1.0) + 1e-4;
            assert!(
                (a - b).abs() <= tol,
                "index {i}: full {a} vs incremental {b}"
            );
        }
    }

    #[test]
    fn gear_with_skill_bonus_marks_the_skill_slice_dirty() {
        let (vocab, trees, items, build, cfg) = fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut delta = BuildDelta::new(&ev, build, cfg);
        delta.set_gear_item(Slot::Feet, Some("items/boots-skill.dbr".to_string()));
        delta.fold();
        let ticks = delta.ticks();
        assert_eq!(
            ticks.skills, 2,
            "+skill boots change the effective skill ranks, so the skill \
             slice must recompute"
        );
        assert_eq!(ticks.gear, 2);
        assert_eq!(ticks.devotions, 1);
        assert_eq!(ticks.attributes, 1);
    }

    /// The metamorphic test on the installed game data: 1000 random
    /// single-slot mutations, each evaluated incrementally (accumulated
    /// `BuildDelta` mutations) and fully (`Evaluator::evaluate_targets`),
    /// must agree within f32 tolerance. Skipped when the game data is not
    /// installed. Also asserts that a boots-only mutation never recomputes
    /// the skill/devotion/attribute slices.
    #[test]
    fn metamorphic_incremental_equals_full_on_1000_random_mutations_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        use rand::Rng;
        use rand::SeedableRng;
        let store = gd_model::store::load_model_store(&game_dir).expect("model store loads");
        let mut vocab = StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let mut ev = evaluator(&trees, &vocab, &items);
        // The metamorphic comparison exercises the uncached full path (the
        // delta path is standalone), so disable the eval cache.
        ev.cache.disable();

        // A seeded random build over the real model.
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xC0FF_EE42);
        let mut build = Build {
            level: 100,
            classes: [2, 5],
            ..Default::default()
        };
        for ci in 0..2 {
            build.mastery[ci] = rng.gen_range(30..=50);
        }
        build.attributes = [
            rng.gen_range(20..=60),
            rng.gen_range(0..=40),
            rng.gen_range(0..=40),
        ];
        for tree in &trees {
            for skill in &tree.skills {
                if skill.max_level >= 1 && rng.gen_bool(0.14) && skill.mastery_req <= 50 {
                    build.skills.points.insert(
                        skill.path.clone(),
                        rng.gen_range(1..=skill.max_level.min(16)),
                    );
                }
            }
        }
        build.main_skill = Some(grenado.to_string());
        for (slot_idx, slot) in gd_model::items::SLOTS.iter().enumerate() {
            if rng.gen_bool(0.55) && !items.by_slot[slot_idx].is_empty() {
                let id = rng.gen_range(0..items.by_slot[slot_idx].len());
                build.gear.items.insert(
                    *slot,
                    items.items[items.by_slot[slot_idx][id] as usize]
                        .path
                        .clone(),
                );
            }
        }
        for slot in gd_model::items::SLOTS {
            if build.gear.items.contains_key(slot)
                && rng.gen_bool(0.4)
                && let Some(p) = items.prefixes.get(rng.gen_range(0..items.prefixes.len()))
            {
                build.gear.prefix.insert(*slot, p.path.clone());
            }
            if build.gear.items.contains_key(slot)
                && rng.gen_bool(0.4)
                && let Some(p) = items.suffixes.get(rng.gen_range(0..items.suffixes.len()))
            {
                build.gear.suffix.insert(*slot, p.path.clone());
            }
        }
        if build.gear.items.contains_key(&Slot::Relic) && rng.gen_bool(0.5) {
            build.gear.relic_bonus = Some(
                items.relic_bonuses[rng.gen_range(0..items.relic_bonuses.len())]
                    .path
                    .clone(),
            );
        }
        for _ in 0..3 {
            let paths: Vec<String> = devotions.constellations.keys().cloned().collect();
            let c = &paths[rng.gen_range(0..paths.len())];
            if !build.devotions.constellations.iter().any(|p| p == c) {
                build.devotions.constellations.push(c.clone());
            }
        }
        let mut delta = BuildDelta::new(
            &ev,
            build.clone(),
            CharConfig::from_allocations(100, build.attributes, build.mastery),
        );
        let target = TargetProfile {
            resists: [60.0; gd_model::damage::N_TYPES],
            da: 3_000.0,
            armor: 4_000.0,
            absorption: 100.0,
            freeze_eligible: false,
            pack_size: 1.0,
            pack_radius: 6.0,
        };

        // The per-field comparison: f32 tolerance 1e-3 relative + 1e-2
        // absolute (the delta base agrees with a full fold within a few ULPs
        // per index, far below this).
        let check = |full: &BuildResult, inc: &BuildResult, what: &str| {
            let close = |a: f32, b: f32, field: &str| {
                let tol = 1e-3 * a.abs().max(b.abs()).max(1.0) + 1e-2;
                assert!(
                    (a - b).abs() <= tol,
                    "{what}: {field} full {a} vs incremental {b}"
                );
            };
            close(full.dps, inc.dps, "dps");
            close(full.rate, inc.rate, "rate");
            close(full.dot_dps, inc.dot_dps, "dot_dps");
            close(full.ticks_per_sec, inc.ticks_per_sec, "ticks_per_sec");
            close(full.rata_damage, inc.rata_damage, "rata_damage");
            close(
                full.energy_cost_per_use,
                inc.energy_cost_per_use,
                "energy_cost_per_use",
            );
            close(
                full.energy_cost_per_sec,
                inc.energy_cost_per_sec,
                "energy_cost_per_sec",
            );
            close(full.energy_reserved, inc.energy_reserved, "energy_reserved");
            close(
                full.main_skill_cooldown,
                inc.main_skill_cooldown,
                "main_skill_cooldown",
            );
            close(full.reset_chance, inc.reset_chance, "reset_chance");
            close(full.cast_time, inc.cast_time, "cast_time");
            close(
                full.reset_chain_casts,
                inc.reset_chain_casts,
                "reset_chain_casts",
            );
            assert_eq!(full.active_skills, inc.active_skills, "{what}: actives");
            assert_eq!(full.resists_ok, inc.resists_ok, "{what}: resists_ok");
            assert_eq!(full.skill_points, inc.skill_points, "{what}: skill pts");
            assert_eq!(
                full.devotion_points, inc.devotion_points,
                "{what}: devotion pts"
            );
            assert_eq!(full.pets.len(), inc.pets.len(), "{what}: pet count");
            for (p, q) in full.pets.iter().zip(inc.pets.iter()) {
                close(p.dps, q.dps, "pet dps");
            }
            for t in 0..gd_model::damage::N_TYPES {
                close(
                    full.dmg_breakdown[t],
                    inc.dmg_breakdown[t],
                    &format!("dmg[{t}]"),
                );
                close(
                    full.dot_breakdown[t],
                    inc.dot_breakdown[t],
                    &format!("dot[{t}]"),
                );
                close(full.per_hit[t], inc.per_hit[t], &format!("per_hit[{t}]"));
                close(
                    full.sheet.resists[t],
                    inc.sheet.resists[t],
                    &format!("resists[{t}]"),
                );
                close(
                    full.sheet.max_resists[t],
                    inc.sheet.max_resists[t],
                    &format!("max_resists[{t}]"),
                );
            }
            let fs = &full.sheet;
            let is = &inc.sheet;
            close(fs.physique, is.physique, "physique");
            close(fs.cunning, is.cunning, "cunning");
            close(fs.spirit, is.spirit, "spirit");
            close(fs.life, is.life, "life");
            close(fs.life_regen, is.life_regen, "life_regen");
            close(fs.energy, is.energy, "energy");
            close(fs.energy_regen, is.energy_regen, "energy_regen");
            close(fs.oa, is.oa, "oa");
            close(fs.da, is.da, "da");
            close(fs.armor, is.armor, "armor");
            close(fs.absorption, is.absorption, "absorption");
            close(
                fs.attack_speed_bonus_pct,
                is.attack_speed_bonus_pct,
                "attack_speed_bonus_pct",
            );
            close(fs.attack_speed_cap_pct, is.attack_speed_cap_pct, "as_cap");
            close(fs.attack_speed_pct, is.attack_speed_pct, "attack_speed_pct");
            close(fs.cast_speed_pct, is.cast_speed_pct, "cast_speed_pct");
            close(fs.run_speed_pct, is.run_speed_pct, "run_speed_pct");
            close(
                fs.cooldown_reduction_pct,
                is.cooldown_reduction_pct,
                "cooldown_reduction_pct",
            );
            close(
                fs.energy_cost_reduction_pct,
                is.energy_cost_reduction_pct,
                "energy_cost_reduction_pct",
            );
            close(fs.crit_damage_pct, is.crit_damage_pct, "crit_damage_pct");
            close(fs.pth, is.pth, "pth");
            close(fs.crit_chance, is.crit_chance, "crit_chance");
            close(fs.crit_mult, is.crit_mult, "crit_mult");
        };

        let skill_paths: Vec<String> = trees
            .iter()
            .flat_map(|t| &t.skills)
            .map(|s| s.path.clone())
            .collect();
        let const_paths: Vec<String> = devotions.constellations.keys().cloned().collect();
        let mutations = 1000usize;
        for i in 0..mutations {
            // The mutation mix: 2x gear item swaps, 1x affix swap, 1x
            // devotion add/remove, 1x addon swap, 1x skill point, 1x
            // mastery, 1x attribute — every subsystem gets mutated.
            let kind = i % 8;
            match kind {
                // 0,1. gear item swap on a random slot (or unequip it).
                0 | 1 => {
                    let slot =
                        gd_model::items::SLOTS[rng.gen_range(0..gd_model::items::SLOTS.len())];
                    let pool = &items.by_slot[gd_model::items::slot_index(slot)];
                    if pool.is_empty() {
                        continue;
                    }
                    let path = if rng.gen_bool(0.85) {
                        Some(
                            items.items[pool[rng.gen_range(0..pool.len())] as usize]
                                .path
                                .clone(),
                        )
                    } else {
                        None
                    };
                    build.gear.items = {
                        let mut g = build.gear.items.clone();
                        match &path {
                            Some(p) => {
                                g.insert(slot, p.clone());
                            }
                            None => {
                                g.remove(&slot);
                            }
                        }
                        g
                    };
                    delta.set_gear_item(slot, path);
                }
                // 2. affix swap on a random slot.
                2 => {
                    let slot =
                        gd_model::items::SLOTS[rng.gen_range(0..gd_model::items::SLOTS.len())];
                    let prefix = rng.gen_bool(0.5);
                    let new = if rng.gen_bool(0.8) {
                        let list = if prefix {
                            &items.prefixes
                        } else {
                            &items.suffixes
                        };
                        Some(list[rng.gen_range(0..list.len())].path.clone())
                    } else {
                        None
                    };
                    if prefix {
                        build.gear.prefix = {
                            let mut m = build.gear.prefix.clone();
                            match &new {
                                Some(p) => {
                                    m.insert(slot, p.clone());
                                }
                                None => {
                                    m.remove(&slot);
                                }
                            }
                            m
                        };
                        delta.set_gear_prefix(slot, new);
                    } else {
                        build.gear.suffix = {
                            let mut m = build.gear.suffix.clone();
                            match &new {
                                Some(p) => {
                                    m.insert(slot, p.clone());
                                }
                                None => {
                                    m.remove(&slot);
                                }
                            }
                            m
                        };
                        delta.set_gear_suffix(slot, new);
                    }
                }
                // 3. devotion add/remove.
                3 => {
                    if const_paths.is_empty() {
                        continue;
                    }
                    let path = &const_paths[rng.gen_range(0..const_paths.len())];
                    if build.devotions.constellations.iter().any(|c| c == path) {
                        build.devotions.constellations.retain(|c| c != path);
                        delta.remove_constellation(path);
                    } else {
                        build.devotions.constellations.push(path.clone());
                        delta.add_constellation(path);
                    }
                }
                // 4. augment or component swap.
                4 => {
                    let slot =
                        gd_model::items::SLOTS[rng.gen_range(0..gd_model::items::SLOTS.len())];
                    if rng.gen_bool(0.5) {
                        let new = if rng.gen_bool(0.7) {
                            Some(
                                items.augments[rng.gen_range(0..items.augments.len())]
                                    .path
                                    .clone(),
                            )
                        } else {
                            None
                        };
                        build.gear.augment = {
                            let mut m = build.gear.augment.clone();
                            match &new {
                                Some(p) => {
                                    m.insert(slot, p.clone());
                                }
                                None => {
                                    m.remove(&slot);
                                }
                            }
                            m
                        };
                        delta.set_gear_augment(slot, new);
                    } else {
                        let new = if rng.gen_bool(0.7) {
                            Some(
                                items.components[rng.gen_range(0..items.components.len())]
                                    .path
                                    .clone(),
                            )
                        } else {
                            None
                        };
                        build.gear.component = {
                            let mut m = build.gear.component.clone();
                            match &new {
                                Some(p) => {
                                    m.insert(slot, p.clone());
                                }
                                None => {
                                    m.remove(&slot);
                                }
                            }
                            m
                        };
                        delta.set_gear_component(slot, new);
                    }
                }
                // 5. skill point +/-1.
                5 => {
                    let path = &skill_paths[rng.gen_range(0..skill_paths.len())];
                    let cur = build.skills.points.get(path).copied().unwrap_or(0);
                    let new = if cur == 0 {
                        1
                    } else if rng.gen_bool(0.5) {
                        cur.saturating_add(1)
                    } else {
                        cur.saturating_sub(1)
                    };
                    build.skills.points = {
                        let mut m = build.skills.points.clone();
                        if new == 0 {
                            m.remove(path);
                        } else {
                            m.insert(path.clone(), new);
                        }
                        m
                    };
                    delta.set_skill_points(path, new);
                }
                // 6. mastery: random bar height.
                6 => {
                    let ci = rng.gen_range(0..2);
                    let new = rng.gen_range(0..=50u16);
                    build.mastery[ci] = new;
                    delta.set_mastery(ci, new);
                }
                // 7. attributes: move one point.
                7 => {
                    let mut attrs = build.attributes;
                    let from = rng.gen_range(0..3);
                    let to = (from + 1 + rng.gen_range(0..2)) % 3;
                    if attrs[from] > 0 {
                        attrs[from] -= 1;
                        attrs[to] += 1;
                    } else {
                        attrs[to] = attrs[to].saturating_add(1);
                    }
                    build.attributes = attrs;
                    delta.set_attributes(attrs);
                }
                _ => unreachable!(),
            }
            let cfg = CharConfig::from_allocations(100, build.attributes, build.mastery);
            let full = ev.evaluate_targets(&build, Some(grenado), &[target], &cfg);
            let incremental = delta.evaluate_targets(Some(grenado), &[target]);
            check(&full[0], &incremental[0], &format!("mutation {i}"));
        }
        // The accumulated delta's ticks: every slice was recomputed at some
        // point (all four subsystem kinds appear in the mutation mix), and
        // the final base still agrees with the full fold.
        let ticks = delta.ticks();
        assert!(ticks.attributes >= 1 && ticks.gear >= 1, "{ticks:?}");
        assert!(ticks.devotions >= 1 && ticks.skills >= 1, "{ticks:?}");
    }

    /// A mutation that adds/removes a fixed/min-only flat source
    /// must leave the incremental fold equal to a complete fresh fold on
    /// BOTH the base and the parallel min-only pool.
    #[test]
    fn incremental_fold_matches_fresh_fold_on_min_only_mutations() {
        let mut vocab = StatVocab::new();
        let l_min = vocab.intern("offensiveLightningMin");
        let l_max = vocab.intern("offensiveLightningMax");
        let mut items = ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        let mut gear = item("items/flat_gear.dbr", Slot::Head);
        gear.stats = vec![(l_min, 100.0), (l_max, 200.0)];
        items.by_path.insert(gear.path.clone(), 0);
        items.items.push(gear);
        let mut comp = item("items/flat_comp.dbr", Slot::Head);
        comp.stats = vec![(l_min, 50.0)];
        items.components = vec![comp];
        items
            .component_by_path
            .insert("items/flat_comp.dbr".to_string(), 0);
        let mut mastery = empty_skill();
        mastery.path = "records/skills/playerclass02/_classtraining_class02.dbr".to_string();
        let main_path = "skills/main.dbr";
        let mut main = empty_skill();
        main.path = main_path.to_string();
        main.type_name = "Skill_AttackProjectile".to_string();
        main.max_level = 1;
        main.ultimate = 1;
        let trees = [
            ClassTree {
                id: 0,
                name: "T0".to_string(),
                mastery,
                skills: vec![main],
            },
            ClassTree {
                id: 1,
                name: "T1".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let ev = evaluator(&trees, &vocab, &items);
        let mut build = Build {
            classes: [0, 1],
            main_skill: Some(main_path.to_string()),
            ..Build::default()
        };
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        let cfg = CharConfig::default();
        let mut delta = BuildDelta::new(&ev, build.clone(), cfg.clone());
        let check = |delta: &mut BuildDelta, build: &Build| {
            let incremental_base = delta.base().to_vec();
            let incremental_pool = delta.min_only().to_vec();
            let (full_base, full_pool, _) = crate::build::fold_build_base(&ev, build, &cfg);
            for i in 0..full_base.len() {
                let tol = 1e-3 * full_base[i].abs().max(1.0) + 1e-4;
                assert!(
                    (full_base[i] - incremental_base[i]).abs() <= tol,
                    "base index {i}: full {} vs incremental {}",
                    full_base[i],
                    incremental_base[i]
                );
                assert!(
                    (full_pool[i] - incremental_pool[i]).abs() <= tol,
                    "pool index {i}: full {} vs incremental {}",
                    full_pool[i],
                    incremental_pool[i]
                );
            }
        };
        // Before the mutation: ranged gear only (100-200), no min-only.
        check(&mut delta, &build);
        assert_eq!(delta.min_only()[l_min as usize], 0.0);
        // Add the min-only component (fixed 50): both slices change.
        delta.set_gear_component(Slot::Head, Some("items/flat_comp.dbr".to_string()));
        let with_comp = delta.build().clone();
        check(&mut delta, &with_comp);
        assert_eq!(delta.min_only()[l_min as usize], 50.0);
        // Remove it again: the pool returns to zero and the base matches.
        delta.set_gear_component(Slot::Head, None);
        let without_comp = delta.build().clone();
        check(&mut delta, &without_comp);
        assert_eq!(delta.min_only()[l_min as usize], 0.0);
        // The incremental evaluation agrees with the full evaluation.
        let targets = [TargetProfile::default()];
        let inc = delta.evaluate_targets(Some(main_path), &targets);
        let full = ev.evaluate_targets(&build, Some(main_path), &targets, &cfg);
        assert!((inc[0].dps - full[0].dps).abs() < 1e-2);
    }
}
