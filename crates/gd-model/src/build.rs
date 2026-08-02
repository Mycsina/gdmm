//! A build: skills + devotions + gear, and its evaluation.

use std::collections::HashMap;

use crate::charsheet::{self, CharConfig, Sheet};
use crate::damage::{self, N_TYPES, TargetProfile};
use crate::items::{self, Item, ItemDb, SLOTS, Slot};
use crate::skills::{ClassTree, Skill};
use crate::vocab::{SparseStat, StatVocab};

#[derive(Debug, Clone, Default)]
pub struct SkillPoints {
    /// skill path -> hard points invested
    pub points: HashMap<String, u8>,
}

#[derive(Debug, Clone, Default)]
pub struct DevotionSet {
    pub constellations: Vec<String>,
    /// points spent (defaults to star count if 0)
    pub points_spent: u32,
}

#[derive(Debug, Clone, Default)]
pub struct GearChoice {
    /// base item path per slot
    pub items: HashMap<Slot, String>,
    /// prefix/suffix affix paths per slot
    pub prefix: HashMap<Slot, String>,
    pub suffix: HashMap<Slot, String>,
    /// augment path per slot
    pub augment: HashMap<Slot, String>,
    /// component path per slot
    pub component: HashMap<Slot, String>,
}

#[derive(Debug, Clone, Default)]
pub struct Build {
    pub level: u32,
    pub classes: [u8; 2],
    pub mastery: [u16; 2],
    pub attributes: [u16; 3], // physique, cunning, spirit
    pub skills: SkillPoints,
    pub devotions: DevotionSet,
    pub gear: GearChoice,
    /// Explicit main skill path (used by the search engine).
    pub main_skill: Option<String>,
}

struct DpsContext<'a> {
    target: &'a TargetProfile,
    include_set_bonuses: bool,
    external_pct: &'a [f32; N_TYPES],
}

/// All stat indices the sheet/DPS pipeline reads, resolved once.
#[derive(Default)]
pub struct StatRefs {
    pub flat: [u16; N_TYPES],
    pub flat_min: [u16; N_TYPES],
    pub flat_max: [u16; N_TYPES],
    pub pct: [u16; N_TYPES],
    pub resists: [u16; N_TYPES],
    pub resists_mod: [u16; N_TYPES],
    pub max_resists: [u16; N_TYPES],
    /// Dense arrays over vocab indices (255 = no mapping).
    pub rr_pct: Vec<u8>,
    pub rr_flat: Vec<u8>,
    /// Debuff fields (negative defensive*Resistance): index -> affected types.
    pub rr_debuff: Vec<&'static [u8]>,
    pub dmg_mult: u16,
    pub total_dmg: u16,
    pub crit_dmg: u16,
    pub atk_speed: u16,
    pub total_speed: u16,
    pub cast_speed: u16,
    pub weapon_damage_pct: u16,
    pub weapon_damage_mult: u16,
    pub two_h_factor: u16,
    pub cooldown: u16,
    pub mana_cost: u16,
    pub armor: u16,
    pub armor_mod: u16,
    pub absorption: u16,
    pub all_max: u16,
}

pub struct Evaluator<'a> {
    pub trees: &'a [ClassTree],
    pub items: &'a ItemDb,
    pub vocab: &'a StatVocab,
    /// constellation path -> [star skill paths]
    pub constellations: &'a HashMap<String, Vec<String>>,
    /// star skill path -> level stats
    pub star_stats: &'a HashMap<String, Vec<SparseStat>>,
    /// constellation path -> per-affinity (given, required)
    pub affinity: &'a HashMap<String, [(f32, f32); 5]>,
    /// set path -> set record
    pub sets: &'a std::collections::HashMap<String, crate::items::SetRecord>,
    /// skill path -> &Skill (built lazily by `build_index`).
    pub skill_index: HashMap<String, usize>,
    /// Precomputed stat indices for the damage pipeline.
    pub refs: StatRefs,
    /// Precomputed sheet indices.
    pub sheet_refs: charsheet::SheetRefs,
}

impl<'a> Evaluator<'a> {
    /// Fold stats attached to one equipped slot. `defensiveBonusProtection`
    /// is local armor and therefore uses the same region weighting as the
    /// base armor piece (belt applies to every region); all other stats retain
    /// their ordinary global semantics.
    pub fn fold_slot_stats(&self, base: &mut [f32], stats: &[SparseStat], slot: Slot) {
        let bonus_armor = self.vocab.get("defensiveBonusProtection");
        let armor = self.vocab.get("defensiveProtection");
        for &(idx, value) in stats {
            if Some(idx) == bonus_armor {
                if let (Some(armor_idx), Some(weight)) = (armor, items::armor_slot_weight(slot)) {
                    base[armor_idx as usize] += value * weight;
                }
            } else {
                base[idx as usize] += value;
            }
        }
    }

    /// Build the skill path index + stat references (call once after
    /// construction).
    pub fn build_index(&mut self) {
        let mut map = HashMap::new();
        for (ti, t) in self.trees.iter().enumerate() {
            for (si, s) in t.skills.iter().enumerate() {
                map.insert(s.path.clone(), ti * 10_000 + si);
            }
        }
        self.skill_index = map;
        let i = |name: &str| self.vocab.get(name).unwrap_or(u16::MAX);
        let mut refs = StatRefs {
            flat: [0; N_TYPES],
            flat_min: [0; N_TYPES],
            flat_max: [0; N_TYPES],
            pct: [0; N_TYPES],
            resists: [0; N_TYPES],
            resists_mod: [0; N_TYPES],
            max_resists: [0; N_TYPES],
            rr_pct: Vec::new(),
            rr_flat: Vec::new(),
            rr_debuff: Vec::new(),
            dmg_mult: i("offensiveDamageMultModifier"),
            total_dmg: i("offensiveTotalDamageModifier"),
            crit_dmg: i("offensiveCritDamageModifier"),
            atk_speed: i("characterAttackSpeedModifier"),
            total_speed: i("characterTotalSpeedModifier"),
            cast_speed: i("characterSpellCastSpeedModifier"),
            weapon_damage_pct: i("weaponDamagePct"),
            weapon_damage_mult: i("weaponDamageMultiplier"),
            two_h_factor: i("2hWeaponDamageFactor"),
            cooldown: i("skillCooldownTime"),
            mana_cost: i("skillManaCost"),
            armor: i("defensiveProtection"),
            armor_mod: i("defensiveProtectionModifier"),
            absorption: i("defensiveAbsorption"),
            all_max: i("defensiveAllMaxResist"),
        };
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            refs.flat[t] = i(&format!("offensive{tn}"));
            refs.flat_min[t] = i(&format!("offensive{tn}Min"));
            refs.flat_max[t] = i(&format!("offensive{tn}Max"));
            refs.pct[t] = i(&format!("offensive{tn}Modifier"));
            refs.resists[t] = i(&format!("defensive{tn}"));
            refs.resists_mod[t] = i(&format!("defensive{tn}Modifier"));
            refs.max_resists[t] = i(&format!("defensive{tn}MaxResist"));
        }
        // RR stat names map to damage types.
        refs.rr_pct.resize(self.vocab.len(), 255);
        refs.rr_flat.resize(self.vocab.len(), 255);
        refs.rr_debuff.resize(self.vocab.len(), &[]);
        let rr_names: [(&str, &str); 4] = [
            ("ResistanceReductionPercent", "ResistanceReductionAbsolute"),
            ("ResistanceReductionPercent", "ResistanceReductionAbsolute"),
            ("ReductionPercent", "ReductionAbsolute"),
            ("ReductionPercent", "ReductionAbsolute"),
        ];
        for (i, (suff_pct, suff_abs)) in rr_names.iter().enumerate() {
            for t in 0..N_TYPES {
                let tn = damage::field_name(t as u8);
                if i < 2 {
                    if let Some(idx) = self.vocab.get(&format!("offensive{tn}{suff_pct}")) {
                        refs.rr_pct[idx as usize] = t as u8;
                    }
                    if let Some(idx) = self.vocab.get(&format!("offensive{tn}{suff_abs}")) {
                        refs.rr_flat[idx as usize] = t as u8;
                    }
                } else {
                    for base in [
                        "offensiveElemental",
                        "offensivePhysical",
                        "offensiveTotalResistance",
                        "offensiveTotal",
                    ] {
                        if let Some(idx) = self.vocab.get(&format!("{base}{suff_pct}")) {
                            refs.rr_pct[idx as usize] = t as u8;
                        }
                        if let Some(idx) = self.vocab.get(&format!("{base}{suff_abs}")) {
                            refs.rr_flat[idx as usize] = t as u8;
                        }
                    }
                }
            }
        }
        // Enemy resist debuffs stored as NEGATIVE defensive resist fields on
        // skill debuff records (e.g. Thermite Mines' pet debuff). Negative
        // values are consumed as % RR for the affected types.
        if let Some(idx) = self.vocab.get("__petRrElemental") {
            refs.rr_debuff[idx as usize] = &[2, 3, 4]; // fire, cold, lightning
        }
        if let Some(idx) = self.vocab.get("__petRrAll") {
            refs.rr_debuff[idx as usize] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        }
        self.refs = refs;
        self.sheet_refs = charsheet::sheet_refs(self.vocab);
    }
}

impl<'a> Evaluator<'a> {
    pub fn tree(&self, class: u8) -> &'a ClassTree {
        self.trees
            .iter()
            .find(|t| t.id == class)
            .expect("class tree")
    }

    /// Per-level stats of a skill at the given total level.
    pub fn skill_at(&self, skill: &'a Skill, level: u8) -> &'a [SparseStat] {
        let lvl = (level as usize)
            .saturating_sub(1)
            .min(skill.level_stats.len() - 1);
        &skill.level_stats[lvl]
    }

    /// Gather skill stats into the buffer. Returns total points spent.
    /// Sum of +skill-level bonuses from all equipped gear for a skill path.
    pub fn gear_skill_bonus(&self, build: &Build, skill_path: &str) -> u8 {
        let mut bonus = 0u8;
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                if std::env::var("GDMM_DEBUG").is_ok() && !item.skill_bonuses.is_empty() {
                    println!(
                        "DEBUG gear {} bonuses: {:?} (looking for {skill_path})",
                        item.path, item.skill_bonuses
                    );
                }
                bonus = bonus.saturating_add(skill_bonus_for(item, skill_path));
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    bonus = bonus.saturating_add(skill_bonus_for(affix, skill_path));
                }
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(augment) = self.items.augments.iter().find(|a| a.path == *path)
            {
                bonus = bonus.saturating_add(skill_bonus_for(augment, skill_path));
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(component) = self.items.components.iter().find(|a| a.path == *path)
            {
                bonus = bonus.saturating_add(skill_bonus_for(component, skill_path));
            }
        }
        bonus
    }

    pub fn fold_skills(&self, base: &mut [f32], build: &Build) -> u32 {
        self.fold_skills_scoped(base, build, &[], None).0
    }

    /// Scoped variant used by the main-skill DPS path.
    pub fn fold_skills_scoped(
        &self,
        base: &mut [f32],
        build: &Build,
        in_scope: &[&str],
        external_out: Option<&mut [f32; N_TYPES]>,
    ) -> (u32, [f32; N_TYPES], f32, [f32; N_TYPES]) {
        let mut external = [0.0f32; N_TYPES];
        let mut external_crit = 0.0f32;
        let mut external_flat = [0.0f32; N_TYPES];
        let mut spent = 0u32;
        for (ci, class) in build.classes.iter().enumerate() {
            let tree = self.tree(*class);
            let m = build.mastery[ci];
            // Mastery arrays are CUMULATIVE per point: value = array[points-1]
            // (validated: every mastery number matched the user's sheet).
            if m > 0 {
                let idx = (m as usize)
                    .saturating_sub(1)
                    .min(tree.mastery.level_stats.len() - 1);
                for &(i, v) in &tree.mastery.level_stats[idx] {
                    base[i as usize] += v;
                }
                if std::env::var("GDMM_DEBUG").is_ok() {
                    let life: f32 = tree.mastery.level_stats[idx]
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    println!("DEBUG mastery {} pts {} life_delta {}", tree.name, m, life);
                }
                spent += m as u32;
            }
            for skill in &tree.skills {
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                spent += pts as u32;
                // Gear +skill bonuses raise the effective level (the game
                // lets gear push a skill past its hard cap toward ultimate).
                let level = (pts + self.gear_skill_bonus(build, &skill.path)).min(skill.ultimate);
                let stats = self.skill_at(skill, level);
                // Passives and buffs/auras grant GLOBAL bonuses; modifiers and
                // other skills' damage-% are skill-specific.
                let global_skill = skill.type_name.starts_with("Skill_Passive")
                    || skill.type_name.starts_with("Skill_Buff")
                    || skill.type_name.starts_with("Skill_Disguise");
                let in_scope = in_scope.contains(&skill.path.as_str()) || global_skill;
                if !in_scope {
                    for &(i, v) in stats {
                        for t in 0..N_TYPES {
                            if i == self.refs.pct[t] {
                                external[t] += v;
                            } else if i == self.refs.flat[t]
                                || i == self.refs.flat_min[t]
                                || i == self.refs.flat_max[t]
                            {
                                external_flat[t] += v;
                            }
                        }
                        if i == self.refs.crit_dmg {
                            external_crit += v;
                        }
                    }
                }
                if std::env::var("GDMM_DEBUG").is_ok() {
                    let life: f32 = stats
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    if life.abs() > 1.0 {
                        println!(
                            "DEBUG skill {} lvl {} life_delta {}",
                            skill.name, level, life
                        );
                    }
                }
                for &(i, v) in stats {
                    base[i as usize] += v;
                }
                // Pet-spawn debuff stats (e.g. Thermite Mines): fold the
                // per-level debuff values into base (negative = RR).
                if let Some(debuff) = &skill.pet_debuff
                    && let Some(level_stats) =
                        debuff.get((level as usize).saturating_sub(1).min(debuff.len() - 1))
                {
                    for &(i, v) in level_stats {
                        base[i as usize] += v;
                    }
                }
                for (field, target) in &skill.links {
                    if field == "buffSkillName"
                        && let Some(buff) = self.find_skill(target)
                    {
                        let buff_level =
                            (level + self.gear_skill_bonus(build, target)).min(buff.ultimate);
                        let bstats = self.skill_at(buff, buff_level);
                        for &(i, v) in bstats {
                            base[i as usize] += v;
                            if !in_scope {
                                for t in 0..N_TYPES {
                                    if i == self.refs.pct[t] {
                                        external[t] += v;
                                    } else if i == self.refs.flat[t]
                                        || i == self.refs.flat_min[t]
                                        || i == self.refs.flat_max[t]
                                    {
                                        external_flat[t] += v;
                                    }
                                }
                                if i == self.refs.crit_dmg {
                                    external_crit += v;
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(out) = external_out {
            *out = external;
        }
        (spent, external, external_crit, external_flat)
    }

    pub fn find_skill(&self, path: &str) -> Option<&'a Skill> {
        let key = *self.skill_index.get(path)?;
        Some(&self.trees[key / 10_000].skills[key % 10_000])
    }

    pub fn fold_devotions(&self, base: &mut [f32], build: &Build) -> u32 {
        let mut points = 0u32;
        for c in &build.devotions.constellations {
            let stars = self.constellations.get(c);
            let stars = match stars {
                Some(s) => s,
                None => continue,
            };
            points += stars.len() as u32;
            for star in stars {
                if let Some(stats) = self.star_stats.get(star) {
                    for &(i, v) in stats {
                        base[i as usize] += v;
                    }
                }
            }
        }
        points
    }

    pub fn fold_gear(&self, base: &mut [f32], build: &Build) {
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                self.fold_slot_stats(base, &item.stats, *slot);
                if std::env::var("GDMM_DEBUG").is_ok() {
                    let life: f32 = item
                        .stats
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    if life.abs() > 0.01 {
                        println!("DEBUG gear {} life_delta {}", item.path, life);
                    }
                }
            }
            for affix_slot in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(apath) = affix_slot.get(slot)
                    && let Some(affix) = self.find_affix(apath)
                {
                    self.fold_slot_stats(base, &affix.stats, *slot);
                }
            }
            if let Some(apath) = build.gear.augment.get(slot)
                && let Some(aug) = self.items.augments.iter().find(|a| a.path == *apath)
            {
                self.fold_slot_stats(base, &aug.stats, *slot);
            }
            if let Some(cpath) = build.gear.component.get(slot)
                && let Some(comp) = self.items.components.iter().find(|c| c.path == *cpath)
            {
                self.fold_slot_stats(base, &comp.stats, *slot);
            }
        }
    }

    fn find_affix(&self, path: &str) -> Option<&Item> {
        self.items
            .prefixes
            .iter()
            .chain(self.items.suffixes.iter())
            .find(|a| a.path == path)
    }

    /// Equipped piece count per set record path. A piece is matched to a set
    /// via the set's member list (an item belongs to a set iff its record path
    /// appears in that set's `members`), so sets are counted exactly once each.
    fn set_piece_counts(&self, build: &Build) -> HashMap<&'a str, u32> {
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            for (set_path, rec) in self.sets.iter() {
                if rec.members.iter().any(|m| m == path) {
                    *counts.entry(set_path.as_str()).or_insert(0) += 1;
                    break;
                }
            }
        }
        counts
    }

    /// Fold each equipped set's per-piece-count bonus into `base`, exactly
    /// once per set (not per piece). `stats[i]` is the bonus at `i + 1` pieces.
    pub fn fold_sets(&self, base: &mut [f32], build: &Build) {
        for (set_path, count) in self.set_piece_counts(build) {
            let Some(rec) = self.sets.get(set_path) else {
                continue;
            };
            if let Some(stats) = rec.stats.get((count as usize).saturating_sub(1)) {
                for &(i, v) in stats {
                    base[i as usize] += v;
                }
            }
        }
    }

    /// Evaluate the build: sheet + main-skill DPS (sheet-grade).
    /// Evaluate from a pre-folded dense base (no folding) — used by the
    /// beam search for per-candidate scoring.
    pub fn score(
        &self,
        base: &[f32],
        build: &Build,
        enemy_resist: &[f32; N_TYPES],
        external_pct: &[f32; N_TYPES],
    ) -> BuildResult {
        self.score_target(
            base,
            build,
            &TargetProfile::from_resists(enemy_resist),
            external_pct,
        )
    }

    /// Score against an explicit target profile (resists + DA + armor).
    ///
    /// The fast beam-search path feeds a pre-folded `base` (which does not
    /// include set bonuses), so it also excludes set conversions here to keep
    /// the two consistent.
    pub fn score_target(
        &self,
        base: &[f32],
        build: &Build,
        target: &TargetProfile,
        external_pct: &[f32; N_TYPES],
    ) -> BuildResult {
        self.score_target_inner(base, build, target, external_pct, false)
    }

    /// Fast score for a base that already has exact set stat tiers folded.
    /// Unlike [`score_target`](Self::score_target), this also applies the
    /// equipped set's current conversion tier.
    pub fn score_target_with_sets(
        &self,
        base: &[f32],
        build: &Build,
        target: &TargetProfile,
        external_pct: &[f32; N_TYPES],
    ) -> BuildResult {
        self.score_target_inner(base, build, target, external_pct, true)
    }

    fn score_target_inner(
        &self,
        base: &[f32],
        build: &Build,
        target: &TargetProfile,
        external_pct: &[f32; N_TYPES],
        include_set_conversions: bool,
    ) -> BuildResult {
        let sheet = charsheet::compute_sheet_refs(base, &self.sheet_refs);
        let mut dps = 0.0;
        let mut rate = None;
        let mut dmg_breakdown = [0.0; N_TYPES];
        let mut energy_cost_per_sec = 0.0;
        if let Some(skill_path) = build.main_skill.as_deref().or_else(|| {
            build
                .skills
                .points
                .iter()
                .max_by_key(|(_, v)| *v)
                .map(|(k, _)| k.as_str())
        }) && let Some(skill) = self.find_skill(skill_path)
        {
            let context = DpsContext {
                target,
                include_set_bonuses: include_set_conversions,
                external_pct,
            };
            let (d, cost, r) = self.main_skill_dps(base, &sheet, build, skill, context);
            dps = d.0;
            rate = Some(r);
            dmg_breakdown = d.1;
            energy_cost_per_sec = cost;
        }
        let resists_ok = charsheet::CONSTRAINT_RESISTS
            .iter()
            .all(|&t| sheet.resists[t as usize] >= 80.0);
        BuildResult {
            sheet,
            dps,
            rate: rate.unwrap_or(1.5),
            dmg_breakdown,
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_sec,
            resists_ok,
        }
    }

    pub fn evaluate(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        enemy_resist: &[f32; N_TYPES],
        cfg: &CharConfig,
    ) -> BuildResult {
        self.evaluate_target(
            build,
            main_skill,
            &TargetProfile::from_resists(enemy_resist),
            cfg,
        )
    }

    /// Full evaluation against an explicit target profile (resists + DA +
    /// armor). Folds equipment set bonuses exactly once per equipped set
    /// according to the piece count, including set conversions.
    pub fn evaluate_target(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        target: &TargetProfile,
        cfg: &CharConfig,
    ) -> BuildResult {
        let mut base = vec![0.0; self.vocab.len()];
        charsheet::fold_character(&mut base, self.vocab, cfg);
        // Gear first so its +skill bonuses apply when folding the skills.
        self.fold_gear(&mut base, build);
        // Set bonuses (by equipped piece count) fold once per set; their
        // conversions are applied in the DPS pipeline below.
        self.fold_sets(&mut base, build);
        let mut external_pct = [0.0f32; N_TYPES];
        let in_scope: Vec<&str> = main_skill
            .and_then(|ms| self.find_skill(ms))
            .map(|sk| {
                let mut v: Vec<&str> = vec![sk.path.as_str()];
                v.extend(sk.modifiers.iter().map(|m| m.as_str()));
                v
            })
            .unwrap_or_default();
        let (skill_points, external, external_crit, external_flat) =
            self.fold_skills_scoped(&mut base, build, &in_scope, Some(&mut external_pct));
        let _ = external;
        // Skill-specific crit damage % and flat damage do not apply to the
        // main skill's hit.
        if self.refs.crit_dmg != u16::MAX {
            base[self.refs.crit_dmg as usize] =
                (base[self.refs.crit_dmg as usize] - external_crit).max(0.0);
        }
        for t in 0..N_TYPES {
            if self.refs.flat[t] != u16::MAX {
                base[self.refs.flat[t] as usize] =
                    (base[self.refs.flat[t] as usize] - external_flat[t]).max(0.0);
            }
            if self.refs.flat_min[t] != u16::MAX {
                base[self.refs.flat_min[t] as usize] =
                    (base[self.refs.flat_min[t] as usize] - external_flat[t]).max(0.0);
            }
            if self.refs.flat_max[t] != u16::MAX {
                base[self.refs.flat_max[t] as usize] =
                    (base[self.refs.flat_max[t] as usize] - external_flat[t]).max(0.0);
            }
        }
        let devotion_points = self.fold_devotions(&mut base, build);
        let sheet = charsheet::compute_sheet_refs(&base, &self.sheet_refs);

        if std::env::var("GDMM_DEBUG").is_ok() {
            let mut life_stats: Vec<(&str, f32)> = base
                .iter()
                .enumerate()
                .filter(|(_, v)| v.abs() > 0.01)
                .map(|(i, v)| (self.vocab.name(i as u16), *v))
                .filter(|(n, _)| n.contains("Life") || n.contains("ife"))
                .collect();
            life_stats.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap());
            for (n, v) in life_stats.iter().take(15) {
                println!("DEBUG {n} = {v}");
            }
        }

        let mut dps = 0.0;
        let mut rate = None;
        let mut dmg_breakdown = [0.0; N_TYPES];
        let mut energy_cost_per_sec = 0.0;
        if let Some(skill_path) = main_skill
            && let Some(skill) = self.find_skill(skill_path)
        {
            let context = DpsContext {
                target,
                include_set_bonuses: true,
                external_pct: &external_pct,
            };
            let (d, cost, r) = self.main_skill_dps(&base, &sheet, build, skill, context);
            dps = d.0;
            rate = Some(r);
            dmg_breakdown = d.1;
            energy_cost_per_sec = cost;
        }

        let resists_ok = charsheet::CONSTRAINT_RESISTS
            .iter()
            .all(|&t| sheet.resists[t as usize] >= 80.0);

        BuildResult {
            sheet,
            dps,
            rate: rate.unwrap_or(1.5),
            dmg_breakdown,
            skill_points,
            devotion_points,
            energy_cost_per_sec,
            resists_ok,
        }
    }

    /// Sheet-grade DPS of the given skill with the current build.
    ///
    /// Outgoing hits use the character's OA against the target's DA for the
    /// crit roll, and the target's armor/absorption (never the player's sheet
    /// armor) for physical mitigation.
    #[allow(clippy::needless_range_loop)]
    fn main_skill_dps(
        &self,
        base: &[f32],
        sheet: &Sheet,
        build: &Build,
        skill: &Skill,
        context: DpsContext<'_>,
    ) -> ((f32, [f32; N_TYPES]), f32, f32) {
        let level = (build.skills.points.get(&skill.path).copied().unwrap_or(0)
            + self.gear_skill_bonus(build, &skill.path))
        .min(skill.ultimate)
        .max(1);
        // The main skill's stats plus its tree modifiers at their point
        // levels (e.g. Grenado's transmuter/modifiers, Cadence's Fighting
        // Form): their flat/%-fields apply to this skill's damage only.
        let mut stats: Vec<SparseStat> = self.skill_at(skill, level).to_vec();
        let mut skill_conversions: Vec<(u8, u8, f32)> = skill.conversions.clone();
        for mod_path in &skill.modifiers {
            let Some(pts) = build.skills.points.get(mod_path) else {
                continue;
            };
            if *pts == 0 {
                continue;
            }
            if let Some(m) = self.find_skill(mod_path) {
                let level = (*pts + self.gear_skill_bonus(build, mod_path)).min(m.ultimate);
                stats.extend_from_slice(self.skill_at(m, level));
                skill_conversions.extend(m.conversions.iter().copied());
            }
        }
        let r = &self.refs;

        // Flat damage per type from the skill itself. A record stores either
        // `offensive{X}` (single value), `offensive{X}Min`+`offensive{X}Max`
        // (range), or Min only — in which case the damage is FIXED (max=min).
        let mut flat = [0.0; N_TYPES];
        let mut flat_min = [0.0; N_TYPES];
        let mut flat_max = [0.0; N_TYPES];
        for &(i, v) in &stats {
            for t in 0..N_TYPES {
                if i == r.flat[t] {
                    flat[t] += v;
                } else if i == r.flat_min[t] {
                    flat_min[t] += v;
                } else if i == r.flat_max[t] {
                    flat_max[t] += v;
                }
            }
        }
        for t in 0..N_TYPES {
            let mx = if flat_max[t] > 0.0 {
                flat_max[t]
            } else {
                flat_min[t]
            };
            flat[t] += (flat_min[t] + mx) * 0.5;
        }

        // % damage bonuses (main skill + modifiers + passives + gear +
        // devotions), by type and global. Damage-% folded from OTHER skills'
        // modifiers is skill-specific in-game and is excluded.
        let mut pct = [0.0; N_TYPES];
        let mut global_pct = 0.0;
        for t in 0..N_TYPES {
            pct[t] = if r.pct[t] == u16::MAX {
                0.0
            } else {
                (base[r.pct[t] as usize] - context.external_pct[t]).max(0.0)
            };
        }
        if r.dmg_mult != u16::MAX {
            global_pct += base[r.dmg_mult as usize];
        }
        if r.total_dmg != u16::MAX {
            global_pct += base[r.total_dmg as usize];
        }

        // Weapon damage (avg of Min/Max) per type, if the skill uses weapons.
        let mut weapon = [0.0; N_TYPES];
        let mut weapon_min = [0.0; N_TYPES];
        let mut weapon_max = [0.0; N_TYPES];
        let mut wpct = 0.0;
        // Unarmed attack speed (VALIDATED: sheet shows 1.5 APS with no weapon);
        // replaced by the weapon's base APS (baseline 1.5 * tag factor) plus
        // its per-record offset when one is equipped.
        let mut base_aps = 1.5_f32;
        let mut is_weapon_skill = skill.type_name.starts_with("Skill_WeaponPool")
            || skill.type_name.starts_with("Skill_AttackWeapon")
            || skill.type_name.starts_with("Skill_AttackWave")
            || skill.type_name.starts_with("Skill_MeleeAttack")
            || skill.type_name.starts_with("Skill_Targeted");
        for &(i, v) in &stats {
            if i == r.weapon_damage_pct || i == r.weapon_damage_mult {
                wpct = v;
                is_weapon_skill = true;
            }
        }
        let mut wd_factor = 1.0f32;
        for &(i, v) in &stats {
            if i == r.two_h_factor {
                wd_factor = v;
            }
        }
        if let Some(mh) = build.gear.items.get(&Slot::MainHand)
            && let Some(item) = self
                .items
                .by_path
                .get(mh)
                .and_then(|&id| self.items.items.get(id as usize))
        {
            if let Some(tag) = &item.attack_speed_tag {
                // The record's characterBaseAttackSpeed offset is a fractional
                // factor applied to the 1.5 baseline (VALIDATED: Fast -0.04 ->
                // 1.5 * 0.96 = 1.44 sheet APS), not a raw APS addition.
                base_aps = damage::weapon_aps(Some(tag), item.base_attack_speed);
            }
            for &(i, v) in &item.stats {
                for t in 0..N_TYPES {
                    if i == r.flat_min[t] {
                        weapon_min[t] += v;
                    } else if i == r.flat_max[t] {
                        weapon_max[t] += v;
                    }
                }
            }
            for t in 0..N_TYPES {
                let mx = if weapon_max[t] > 0.0 {
                    weapon_max[t]
                } else {
                    weapon_min[t]
                };
                weapon[t] = (weapon_min[t] + mx) * 0.5;
            }
            for &(src, dst, pct) in &item.conversions {
                let amount = weapon[src as usize] * pct / 100.0;
                weapon[src as usize] -= amount;
                weapon[dst as usize] += amount;
            }
        }

        // Global flat damage per type from gear + devotions: everything folded
        // into base minus the weapon's own damage and the skill's own flat
        // (both already accounted for below).
        let mut global_flat = [0.0; N_TYPES];
        for t in 0..N_TYPES {
            let mut gmin = 0.0;
            let mut gmax = 0.0;
            if r.flat_min[t] != u16::MAX {
                gmin = base[r.flat_min[t] as usize] - weapon_min[t] - flat_min[t];
            }
            if r.flat_max[t] != u16::MAX {
                gmax = base[r.flat_max[t] as usize] - weapon_max[t] - flat_max[t];
            }
            let mut single = 0.0;
            if r.flat[t] != u16::MAX {
                single = base[r.flat[t] as usize];
            }
            let mx = if gmax > 0.0 { gmax } else { gmin };
            global_flat[t] = single + (gmin + mx).max(0.0) * 0.5;
        }

        let is_two_hand = build
            .gear
            .items
            .get(&Slot::MainHand)
            .and_then(|p| self.items.by_path.get(p))
            .map(|&id| self.items.items[id as usize].two_hand)
            .unwrap_or(false);
        let wpct_factor = wpct / 100.0 * if is_two_hand { wd_factor } else { 1.0 };

        // Armor piercing: converts that share of the weapon-damage pool's
        // physical damage to pierce (weapon damage at weaponDamagePct% plus
        // global flat phys from gear/buffs; NOT skill flat phys).
        let mut ap_pct = 0.0f32;
        if let Some(mh) = build.gear.items.get(&Slot::MainHand)
            && let Some(item) = self
                .items
                .by_path
                .get(mh)
                .and_then(|&id| self.items.items.get(id as usize))
        {
            ap_pct = item.pierce_ratio;
        }

        let mut hit = [0.0; N_TYPES];
        for t in 0..N_TYPES {
            let mut d = flat[t] + global_flat[t] + weapon[t] * wpct_factor;
            // Skill conversions first (transmuters), then gear conversions,
            // then armor piercing (lowest priority, per the forums).
            for &(src, dst, pct) in &skill_conversions {
                if src == t as u8 {
                    let amount = d * pct / 100.0;
                    d -= amount;
                    hit[dst as usize] += amount;
                }
            }
            for &(src, dst, pct) in &self.gear_conversions(build, context.include_set_bonuses) {
                if src == t as u8 {
                    let amount = d * pct / 100.0;
                    d -= amount;
                    hit[dst as usize] += amount;
                }
            }
            if t as u8 == damage::PHYS && ap_pct > 0.0 {
                // AP converts only the weapon-damage pool (weapon + global
                // flat phys from gear/buffs), not the skill's own flat phys.
                let pool = global_flat[t] + weapon[t] * wpct_factor;
                let amount = pool * ap_pct / 100.0;
                d -= amount;
                hit[damage::PIERCE as usize] += amount;
            }
            hit[t] += d;
        }
        for t in 0..N_TYPES {
            hit[t] *= 1.0 + (pct[t] + global_pct) / 100.0;
        }

        // Enemy resists with RR from the build.
        let mut rr_pct = [0.0; N_TYPES];
        let mut rr_flat = [0.0; N_TYPES];
        for (i, v) in base.iter().enumerate() {
            let t = r.rr_pct[i];
            if t != 255 {
                rr_pct[t as usize] += v;
            }
            let t = r.rr_flat[i];
            if t != 255 {
                rr_flat[t as usize] += v;
            }
            // Debuff fields: negative values are % RR on the enemy.
            if *v < 0.0 {
                for &t in r.rr_debuff[i] {
                    rr_pct[t as usize] += -v;
                }
            }
        }

        let mut final_per_type = [0.0; N_TYPES];
        let mut total = 0.0;
        for t in 0..N_TYPES {
            let resist = damage::effective_resist(context.target.resists[t], rr_pct[t], rr_flat[t]);
            let mut d = hit[t] * (1.0 - resist);
            // Physical mitigation uses the TARGET's armor/absorption, never
            // the player's sheet armor.
            if t as u8 == damage::PHYS {
                d *= damage::armor_factor(
                    context.target.armor,
                    context.target.absorption / 100.0,
                    hit[t],
                );
            }
            final_per_type[t] = d;
            total += d;
        }

        let cooldown = stats
            .iter()
            .find(|(i, _)| *i == r.cooldown)
            .map(|(_, v)| *v)
            .unwrap_or(0.0);
        let rate = if is_weapon_skill {
            base_aps * sheet.attack_speed_pct / 100.0
        } else if cooldown > 0.0 {
            1.0 / cooldown
        } else {
            sheet.cast_speed_pct / 100.0
        };

        // Outgoing crit roll: character OA against the target's DA, never the
        // character's own DA.
        let crit_mult = damage::crit_mult(sheet.oa, context.target.da, sheet.crit_damage_pct);
        let dps = total * crit_mult * rate;
        let energy_cost = stats
            .iter()
            .find(|(i, _)| *i == r.mana_cost)
            .map(|(_, v)| *v)
            .unwrap_or(0.0);
        ((dps, final_per_type), energy_cost * rate, rate)
    }

    fn gear_conversions(&self, build: &Build, include_sets: bool) -> Vec<(u8, u8, f32)> {
        let mut out = Vec::new();
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                // The main-hand weapon's own conversions (incl. pierce ratio)
                // are already applied to the weapon damage only; applying them
                // again to the whole hit would double-count.
                if *slot != Slot::MainHand {
                    out.extend(item.conversions.iter().copied());
                }
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    out.extend(affix.conversions.iter().copied());
                }
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(addon) = self.items.augments.iter().find(|a| a.path == *path)
            {
                out.extend(addon.conversions.iter().copied());
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(addon) = self.items.components.iter().find(|a| a.path == *path)
            {
                out.extend(addon.conversions.iter().copied());
            }
        }
        if include_sets {
            // Each equipped set contributes its per-piece-count conversion
            // exactly once (parallel to fold_sets).
            for (set_path, count) in self.set_piece_counts(build) {
                let Some(rec) = self.sets.get(set_path) else {
                    continue;
                };
                if let Some(&(src, dst, pct)) =
                    rec.conversions.get((count as usize).saturating_sub(1))
                {
                    out.push((src, dst, pct));
                }
            }
        }
        out
    }
}

fn skill_bonus_for(item: &Item, skill_path: &str) -> u8 {
    item.skill_bonuses
        .iter()
        .filter(|(path, _)| path == skill_path)
        .map(|(_, level)| *level)
        .fold(0u8, u8::saturating_add)
}

pub struct BuildResult {
    pub sheet: Sheet,
    pub dps: f32,
    /// Attacks per second used for the main skill (weapon base or unarmed).
    pub rate: f32,
    pub dmg_breakdown: [f32; N_TYPES],
    pub skill_points: u32,
    pub devotion_points: u32,
    pub energy_cost_per_sec: f32,
    pub resists_ok: bool,
}

pub fn print_result(_vocab: &StatVocab, result: &BuildResult) {
    let s = &result.sheet;
    println!("== character sheet ==");
    println!(
        "life {:.0}  energy {:.0}  regen {:.1}/s  energy_regen {:.1}/s",
        s.life, s.energy, s.life_regen, s.energy_regen
    );
    println!(
        "OA {:.0}  DA {:.0}  PTH {:.1}  crit {:.1}%  crit_mult {:.2}",
        s.oa,
        s.da,
        s.pth,
        s.crit_chance * 100.0,
        s.crit_mult
    );
    println!(
        "armor {:.0}  absorption {:.1}%  atk_speed {:.1}%  cast_speed {:.1}%",
        s.armor, s.absorption, s.attack_speed_pct, s.cast_speed_pct
    );
    for t in 0..N_TYPES {
        let name = damage::type_name(t as u8);
        println!(
            "  {name:10} resist {:>5.1}% / cap {:.0}  dps_share {:.0}",
            s.resists[t], s.max_resists[t], result.dmg_breakdown[t]
        );
    }
    println!(
        "DPS {:.0}  energy_cost {:.1}/s  skill pts {}  devotion pts {}",
        result.dps, result.energy_cost_per_sec, result.skill_points, result.devotion_points
    );
    println!("resists_ok: {}", result.resists_ok);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::{Classification, Item, ItemDb, SetRecord, Slot};
    use crate::skills::{ClassTree, Skill};
    use crate::vocab::StatVocab;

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
            name_tag: None,
        }
    }

    fn empty_items() -> ItemDb {
        ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: HashMap::new(),
        }
    }

    fn item(path: &str, slot: Slot, conversions: Vec<(u8, u8, f32)>) -> Item {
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
            conversions,
            skill_bonuses: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            two_hand: false,
        }
    }

    /// Synthetic evaluator with no real game data: one empty class tree and
    /// the caller-provided set records.
    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        sets: &'a HashMap<String, SetRecord>,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new())),
            sets,
            skill_index: HashMap::new(),
            refs: StatRefs::default(),
            sheet_refs: charsheet::SheetRefs::default(),
        };
        ev.build_index();
        ev
    }

    fn tree0() -> ClassTree {
        ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: Vec::new(),
        }
    }

    #[test]
    fn fold_sets_applies_once_per_set_by_piece_count() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                // stats[i] is the bonus at i+1 pieces.
                stats: vec![vec![(life, 10.0)], vec![(life, 25.0)], vec![(life, 50.0)]],
                conversions: vec![],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());

        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &build);
        assert_eq!(
            base[life as usize], 25.0,
            "2 pieces fold the 2-piece tier exactly once"
        );

        build.gear.items.insert(Slot::Amulet, "item3".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &build);
        assert_eq!(
            base[life as usize], 50.0,
            "3 pieces fold the 3-piece tier exactly once, not 3x"
        );

        build.gear.items.clear();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &build);
        assert_eq!(base[life as usize], 10.0, "1 piece folds the 1-piece tier");
    }

    #[test]
    fn gear_conversions_include_set_conversion_once() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                stats: vec![vec![], vec![], vec![]],
                conversions: vec![
                    (damage::PHYS, damage::PIERCE, 0.0),
                    (damage::PHYS, damage::PIERCE, 50.0),
                    (damage::PHYS, damage::PIERCE, 100.0),
                ],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());

        let convs = ev.gear_conversions(&build, true);
        assert!(convs.contains(&(damage::PHYS, damage::PIERCE, 50.0)));
        assert_eq!(
            convs.iter().filter(|c| c.0 == damage::PHYS).count(),
            1,
            "set conversion folded exactly once"
        );

        let convs = ev.gear_conversions(&build, false);
        assert!(
            !convs.contains(&(damage::PHYS, damage::PIERCE, 50.0)),
            "set conversions excluded when include_sets=false"
        );

        build.gear.items.insert(Slot::Amulet, "item3".to_string());
        let convs = ev.gear_conversions(&build, true);
        assert!(convs.contains(&(damage::PHYS, damage::PIERCE, 100.0)));
    }

    #[test]
    fn gear_conversions_include_components_and_augments() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let sets = HashMap::new();
        let mut items = empty_items();
        items.items.push(item("head", Slot::Head, vec![]));
        items.by_path.insert("head".to_string(), 0);
        items.augments.push(item(
            "augment",
            Slot::Head,
            vec![(damage::FIRE, damage::COLD, 20.0)],
        ));
        items.components.push(item(
            "component",
            Slot::Head,
            vec![(damage::COLD, damage::LIGHTNING, 30.0)],
        ));
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.augment.insert(Slot::Head, "augment".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "component".to_string());

        let conversions = ev.gear_conversions(&build, false);
        assert!(conversions.contains(&(damage::FIRE, damage::COLD, 20.0)));
        assert!(conversions.contains(&(damage::COLD, damage::LIGHTNING, 30.0)));
    }

    #[test]
    fn local_bonus_armor_is_region_weighted_and_belt_armor_is_global() {
        let mut vocab = StatVocab::new();
        let armor = vocab.intern("defensiveProtection");
        let bonus = vocab.intern("defensiveBonusProtection");
        let sets = HashMap::new();
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let stats = vec![(bonus, 100.0)];

        let mut head = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut head, &stats, Slot::Head);
        assert!((head[armor as usize] - 15.0).abs() < 1e-5);

        let mut belt = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut belt, &stats, Slot::Waist);
        assert_eq!(belt[armor as usize], 100.0);

        let mut amulet = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut amulet, &stats, Slot::Amulet);
        assert_eq!(amulet[armor as usize], 0.0);
    }

    #[test]
    fn gear_skill_bonus_includes_affixes_augments_and_components() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let sets = HashMap::new();
        let mut items = empty_items();
        let skill = "records/skills/test.dbr";
        let mut base_item = item("head", Slot::Head, vec![]);
        base_item.skill_bonuses.push((skill.to_string(), 1));
        items.items.push(base_item);
        items.by_path.insert("head".to_string(), 0);
        let mut prefix = item("prefix", Slot::Head, vec![]);
        prefix.skill_bonuses.push((skill.to_string(), 2));
        items.prefixes.push(prefix);
        let mut augment = item("augment", Slot::Head, vec![]);
        augment.skill_bonuses.push((skill.to_string(), 3));
        items.augments.push(augment);
        let mut component = item("component", Slot::Head, vec![]);
        component.skill_bonuses.push((skill.to_string(), 4));
        items.components.push(component);

        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.prefix.insert(Slot::Head, "prefix".to_string());
        build.gear.augment.insert(Slot::Head, "augment".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "component".to_string());

        assert_eq!(ev.gear_skill_bonus(&build, skill), 10);
    }

    #[test]
    fn main_skill_damage_uses_gear_bonus_on_modifier_level() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let lightning_min = vocab.intern("offensiveLightningMin");
        let lightning_max = vocab.intern("offensiveLightningMax");
        let main_path = "records/skills/main.dbr";
        let modifier_path = "records/skills/modifier.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: vec![modifier_path.to_string()],
            conversions: Vec::new(),
            level_stats: vec![vec![(fire_min, 100.0), (fire_max, 100.0)]],
            pet_debuff: None,
            name_tag: None,
        };
        let modifier = Skill {
            path: modifier_path.to_string(),
            type_name: "Skill_Modifier".to_string(),
            name: "Modifier".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 2,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![
                vec![(lightning_min, 10.0), (lightning_max, 10.0)],
                vec![(lightning_min, 100.0), (lightning_max, 100.0)],
            ],
            pet_debuff: None,
            name_tag: None,
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, modifier],
        }];
        let sets = HashMap::new();
        let mut items = empty_items();
        let mut helm = item("modifier-helm", Slot::Head, vec![]);
        helm.skill_bonuses.push((modifier_path.to_string(), 1));
        items.items.push(helm);
        items.by_path.insert("modifier-helm".to_string(), 0);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet {
            oa: 2_000.0,
            attack_speed_pct: 100.0,
            ..Sheet::default()
        };
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(modifier_path.to_string(), 1);

        let score = |build: &Build| {
            ev.main_skill_dps(
                &base,
                &sheet,
                build,
                main,
                DpsContext {
                    target: &target,
                    include_set_bonuses: false,
                    external_pct: &[0.0; N_TYPES],
                },
            )
        };
        let without_bonus = score(&build);
        build
            .gear
            .items
            .insert(Slot::Head, "modifier-helm".to_string());
        let with_bonus = score(&build);

        assert_eq!(without_bonus.0.1[damage::LIGHTNING as usize], 10.0);
        assert_eq!(with_bonus.0.1[damage::LIGHTNING as usize], 100.0);
        assert!(with_bonus.0.0 > without_bonus.0.0);
    }

    #[test]
    fn evaluate_folds_set_bonus_in_full_evaluation() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                stats: vec![vec![(life, 10.0)], vec![(life, 25.0)], vec![(life, 50.0)]],
                conversions: vec![],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());
        build.gear.items.insert(Slot::Amulet, "item3".to_string());

        let cfg = CharConfig::default();
        let res = ev.evaluate(&build, None, &[0.0; N_TYPES], &cfg);
        // Base life at level 100 and the base 50 attributes is
        // 250 + 9.34*99 = 1174.66; the 3-piece set adds +50 exactly once.
        assert!(
            (res.sheet.life - (1174.66 + 50.0)).abs() < 1e-3,
            "life was {}",
            res.sheet.life
        );
    }

    #[test]
    fn resists_only_entry_points_delegate_to_zero_defense_target() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let sets = HashMap::new();
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let build = Build::default();
        let cfg = CharConfig::default();
        let enemy_resist = [15.0; N_TYPES];

        let a = ev.evaluate(&build, None, &enemy_resist, &cfg);
        let b = ev.evaluate_target(
            &build,
            None,
            &TargetProfile::from_resists(&enemy_resist),
            &cfg,
        );
        assert!((a.sheet.life - b.sheet.life).abs() < 1e-6);
        assert_eq!(a.dps, b.dps);

        let base = vec![0.0; vocab.len()];
        let ext = [0.0; N_TYPES];
        let s1 = ev.score(&base, &build, &enemy_resist, &ext);
        let s2 = ev.score_target(
            &base,
            &build,
            &TargetProfile::from_resists(&enemy_resist),
            &ext,
        );
        assert_eq!(s1.dps, s2.dps);
    }
}
