//! Devotion constellations and star skill stats.

use std::collections::HashMap;

use crate::store::Store;
use crate::vocab::{SparseBuilder, SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Maximum devotion points at endgame (VALIDATED: 55 from quests).
pub const DEVOTION_POINT_BUDGET: u32 = 55;

/// Why a final devotion layout is illegal.
///
/// The rules (official): the star point budget; affinity requirements met by
/// the affinity granted by the allocated constellations *including the
/// constellation itself* (a completed constellation supports its own affinity
/// after feeders are removed — the pool for a constellation's requirement is
/// the sum of every allocated constellation's given affinity); and at most
/// one Crossroads variant per granted color (multiple colors may coexist).
#[derive(Debug, Clone, PartialEq)]
pub enum DevotionViolation {
    /// Selected constellation is not in the database.
    Unknown(String),
    /// The same constellation is selected more than once.
    Duplicate(String),
    /// Two Crossroads variants grant the same affinity color.
    CrossroadsColorConflict(String, String, usize),
    /// (constellation, color, required, available pool). `available` is the
    /// total affinity granted by the allocated constellations, including the
    /// constellation itself.
    AffinityUnmet(String, usize, f32, f32),
    /// (points spent, budget).
    BudgetExceeded(u32, u32),
}

/// The devotion rule set shared by the search and the validator: both must
/// agree on final-layout legality so the search never produces a layout the
/// validator rejects.
#[derive(Clone, Copy)]
pub struct DevotionRules<'a> {
    /// constellation path -> ordered star skill paths
    pub constellations: &'a HashMap<String, Vec<String>>,
    /// constellation path -> (given, required) per affinity color
    pub affinity: &'a HashMap<String, [(f32, f32); 5]>,
    /// constellation path -> display name (identifies Crossroads variants)
    pub names: &'a HashMap<String, String>,
    /// Star point budget (ceiling, not floor).
    pub budget: u32,
}

impl<'a> DevotionRules<'a> {
    pub fn new(
        constellations: &'a HashMap<String, Vec<String>>,
        affinity: &'a HashMap<String, [(f32, f32); 5]>,
        names: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            constellations,
            affinity,
            names,
            budget: DEVOTION_POINT_BUDGET,
        }
    }

    /// The five Crossroads color variants are separate records whose display
    /// name is "Crossroads"; each grants exactly one color.
    pub fn is_crossroads(&self, path: &str) -> bool {
        self.names.get(path).is_some_and(|n| n == "Crossroads")
    }

    /// The single affinity color a Crossroads variant grants.
    pub fn crossroads_color(&self, path: &str) -> Option<usize> {
        if !self.is_crossroads(path) {
            return None;
        }
        let given = self.affinity.get(path)?;
        (0..5).find(|&k| given[k].0 > 0.0)
    }

    /// True iff the final layout is legal in isolation.
    pub fn legal(&self, selected: &[String]) -> bool {
        self.violations(selected).is_empty()
    }

    /// Final-layout legality per the official rules (see
    /// [`DevotionViolation`]).
    pub fn violations(&self, selected: &[String]) -> Vec<DevotionViolation> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut known: Vec<&String> = Vec::new();
        let mut pool = [0.0f32; 5];
        let mut cost = 0u32;
        for path in selected {
            if !seen.insert(path.as_str()) {
                out.push(DevotionViolation::Duplicate(path.clone()));
            }
            match self.constellations.get(path) {
                Some(stars) => {
                    cost += stars.len() as u32;
                    known.push(path);
                    if let Some(aff) = self.affinity.get(path) {
                        for k in 0..5 {
                            pool[k] += aff[k].0;
                        }
                    }
                }
                None => out.push(DevotionViolation::Unknown(path.clone())),
            }
        }
        if cost > self.budget {
            out.push(DevotionViolation::BudgetExceeded(cost, self.budget));
        }
        // Affinity: a constellation's requirement is met by the total pool,
        // which includes its own granted affinity (the official
        // completed-constellation self-support rule).
        for path in &known {
            let Some(aff) = self.affinity.get(*path) else {
                continue;
            };
            for k in 0..5 {
                if aff[k].1 > pool[k] {
                    out.push(DevotionViolation::AffinityUnmet(
                        (*path).clone(),
                        k,
                        aff[k].1,
                        pool[k],
                    ));
                }
            }
        }
        // Crossroads: one variant per granted color; different colors may
        // coexist.
        for (i, a) in known.iter().enumerate() {
            let Some(color_a) = self.crossroads_color(a) else {
                continue;
            };
            for b in known.iter().skip(i + 1) {
                if self.crossroads_color(b) == Some(color_a) {
                    out.push(DevotionViolation::CrossroadsColorConflict(
                        (*a).clone(),
                        (*b).clone(),
                        color_a,
                    ));
                }
            }
        }
        out
    }
}

/// Deterministic Zobrist hash of a devotion star set.
///
/// Each star path receives a fixed 64-bit value (SplitMix64 over the sorted
/// star universe, so the table is stable across runs and data orders); a
/// layout hashes to the XOR of its allocated stars' values, which is
/// order-independent and symmetric. M12's incremental-evaluation cache can
/// reuse this scheme for the devotion component of its build-state key.
pub struct DevotionHasher {
    star: HashMap<String, u64>,
}

impl DevotionHasher {
    pub fn new(all_stars: impl Iterator<Item = String>) -> Self {
        let mut paths: Vec<String> = all_stars.collect();
        paths.sort();
        let mut rng = SplitMix64::new(0x9E37_79B9_7F4A_7C15);
        let mut star = HashMap::with_capacity(paths.len());
        for p in paths {
            star.insert(p, rng.next_u64());
        }
        Self { star }
    }

    /// Hash of an allocated star set; order-independent.
    ///
    /// XOR of the per-star values (starting from 0), so the hash of a layout
    /// equals the hash of its star set when every star belongs to one
    /// constellation, and the empty set hashes to 0. Collisions (XOR subset
    /// sums) are possible and must be resolved by comparing the actual star
    /// sets.
    pub fn hash_stars<'b>(&self, stars: impl Iterator<Item = &'b str>) -> u64 {
        let mut h = 0u64;
        for s in stars {
            if let Some(&v) = self.star.get(s) {
                h ^= v;
            }
        }
        h
    }
}

/// SplitMix64 PRNG: the deterministic value source behind the Zobrist tables
/// (this module's `DevotionHasher` and the M12 canonical build hashes).
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

pub struct DevotionDb {
    /// constellation path -> ordered star skill paths (via UI button records)
    pub constellations: HashMap<String, Vec<String>>,
    /// constellation path -> display name
    pub names: HashMap<String, String>,
    /// star skill path -> sparse stats (level 1)
    pub star_stats: HashMap<String, Vec<SparseStat>>,
    /// affinity requirements per constellation: (given, required) per type
    pub affinity: HashMap<String, [(f32, f32); 5]>,
    /// Proc metadata of the allocated-proc star skills (`*_skill.dbr` and
    /// their linked `*_skill_buff.dbr` payloads), parsed from the star's
    /// `templateAutoCast` controller (the proc trigger + activation chance)
    /// and its `skillCooldownTime` (the proc internal cooldown) and linked
    /// buff record's `skillActiveDuration` (the buff window). Only stars
    /// reachable through a constellation's button list are included.
    pub procs: HashMap<String, StarProc>,
}

/// Trigger class of a devotion proc, parsed from the star's `templateAutoCast`
/// controller name (e.g. `cast_@enemyonattack_20%.dbr` -> on attack, 20%).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcTrigger {
    /// Fires per attack of the bound skill (`onattack`; the `selfonattack`
    /// self-buff variant is the same trigger with a self-targeted effect).
    OnAttack,
    /// Fires per critical attack of the bound skill (`onattackcrit`).
    OnCrit,
    /// Fires per hit of the bound skill (`onanyhit`; includes the
    /// `enemylocationonanyhit` ground-target variant).
    OnAnyHit,
    /// Incoming/defensive triggers (on block, on melee hit, on hit taken,
    /// health thresholds): they fire on damage taken, not on the rotation's
    /// casts, so the rotation reports them as unbound rather than binding
    /// them to a skill.
    Defensive,
}

impl ProcTrigger {
    /// Parse a `cast_@<target><trigger>_<chance>%.dbr` controller path.
    pub fn parse(controller: &str) -> Option<(ProcTrigger, f32)> {
        // The controller file name carries the trigger: `cast_@enemyonattack_20%`.
        let base = controller.rsplit('/').next()?.trim_end_matches(".dbr");
        let body = base.strip_prefix("cast_@")?;
        let chance = body
            .rsplit('_')
            .next()?
            .trim_end_matches('%')
            .parse::<f32>()
            .ok()?;
        let trigger = if body.contains("onattackcrit") {
            ProcTrigger::OnCrit
        } else if body.contains("onanyhit") {
            ProcTrigger::OnAnyHit
        } else if body.contains("onattack") {
            ProcTrigger::OnAttack
        } else {
            ProcTrigger::Defensive
        };
        Some((trigger, chance))
    }
}

/// The rotation model of one devotion proc: its trigger, activation chance,
/// internal cooldown, and buff window, plus the star's level-1 damage stats
/// (the per-trigger payload the M16 scheduler evaluates on the action stream).
#[derive(Debug, Clone)]
pub struct StarProc {
    /// The allocated star record path (the `*_skill.dbr` node).
    pub star: String,
    pub trigger: ProcTrigger,
    /// Per-trigger activation chance in percent (from `templateAutoCast`).
    pub chance: f32,
    /// Proc internal cooldown in seconds (`skillCooldownTime`), 0 when none.
    pub icd: f32,
    /// Duration in seconds of the proc's buff/debuff window
    /// (`skillActiveDuration` on the star or its linked buff record at
    /// level 1), 0 for instantaneous damage procs.
    pub duration: f32,
    /// The linked buff record's level-1 stats (buff procs), reported by the
    /// rotation ledger but never folded into the character base.
    pub buff_stats: Vec<SparseStat>,
    /// The star's own level-1 stats: the per-trigger damage payload.
    pub damage_stats: Vec<SparseStat>,
    /// The star skill record's template name.
    pub type_name: String,
    /// Whether the star carries an attack payload (damage/weapon-damage
    /// fields), distinguishing damage procs from pure stat/buff procs.
    pub has_damage: bool,
}

fn string_values<'a>(rec: &'a Record, name: &'a str) -> Vec<&'a str> {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| {
            f.values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn float_first(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Float(x) => Some(*x),
                FieldValue::UInt(u) => Some(*u as f32),
                FieldValue::Str(_) => None,
            })
        })
        .unwrap_or(0.0)
}

/// Affinity types: Ascendant, Chaos, Eldritch, Order, Primordial.
pub const AFFINITY_NAMES: [&str; 5] = ["Ascendant", "Chaos", "Eldritch", "Order", "Primordial"];

pub fn build_devotion_db(store: &Store, vocab: &mut StatVocab) -> DevotionDb {
    let mut db = DevotionDb {
        constellations: HashMap::new(),
        names: HashMap::new(),
        star_stats: HashMap::new(),
        affinity: HashMap::new(),
        procs: HashMap::new(),
    };

    // Star skill records: records/skills/devotion/tierX_YY.dbr
    for rec in store.records.values() {
        if !rec.path.starts_with("records/skills/devotion/") || rec.path.contains("/pets/") {
            continue;
        }
        if !rec.type_name.starts_with("Skill") {
            continue;
        }
        let mut builder = SparseBuilder::default();
        for f in &rec.fields {
            let values: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            if values.is_empty() {
                continue;
            }
            if ["templateName", "skillDisplayName", "skillBaseDescription"]
                .contains(&f.name.as_str())
            {
                continue;
            }
            let idx = vocab.intern(&f.name);
            let v = *values.last().unwrap_or(&0.0);
            builder.add(idx, v);
        }
        db.star_stats.insert(rec.path.clone(), builder.build());
    }

    // Constellations: records/ui/skills/devotion/constellations/constellationNN.dbr
    for rec in store.records.values() {
        if !rec
            .path
            .starts_with("records/ui/skills/devotion/constellations/constellation")
            || rec.path.ends_with("_background.dbr")
        {
            continue;
        }
        let mut stars = Vec::new();
        for i in 1..=8 {
            let field = format!("devotionButton{i}");
            let Some(button_path) = string_values(rec, &field).into_iter().next() else {
                continue;
            };
            // Button UI record -> skillName -> star skill record.
            let Some(button) = store.get(button_path) else {
                continue;
            };
            let Some(skill_path) = string_values(button, "skillName").into_iter().next() else {
                continue;
            };
            if store.get(skill_path).is_some() {
                stars.push(skill_path.to_string());
            }
        }
        if stars.is_empty() {
            continue;
        }
        let name = string_values(rec, "FileDescription")
            .into_iter()
            .next()
            .map(|s| s.to_string())
            .unwrap_or_else(|| rec.path.clone());
        let mut affinity = [(0.0f32, 0.0f32); 5];
        for i in 0..5 {
            let gf = format!("affinityGivenName{}", i + 1);
            let rf = format!("affinityRequiredName{}", i + 1);
            let given_name = string_values(rec, &gf).into_iter().next();
            let req_name = string_values(rec, &rf).into_iter().next();
            let gaf = format!("affinityGiven{}", i + 1);
            let raf = format!("affinityRequired{}", i + 1);
            let given = float_first(rec, &gaf);
            let req = float_first(rec, &raf);
            if let Some(gn) = given_name
                && let Some(idx) = AFFINITY_NAMES.iter().position(|&a| a == gn)
            {
                affinity[idx] = (given, affinity[idx].1);
            }
            if let Some(rn) = req_name
                && let Some(idx) = AFFINITY_NAMES.iter().position(|&a| a == rn)
            {
                affinity[idx] = (affinity[idx].0, req);
            }
        }
        db.constellations.insert(rec.path.clone(), stars);
        db.names.insert(rec.path.clone(), name);
        db.affinity.insert(rec.path.clone(), affinity);
    }

    // Proc metadata (M16): every star reachable through a constellation's
    // button list that carries a `templateAutoCast` controller (damage procs
    // and buff/debuff procs) gets its trigger class, activation chance,
    // internal cooldown, and buff window parsed. Buff procs link the payload
    // through `buffSkillName` to a `*_skill_buff.dbr` record that carries the
    // controller and the buff's level-1 stats and duration. Only reachable
    // stars are parsed, so dead records (`*_skill_old.dbr`) never bind.
    let mut procs: HashMap<String, StarProc> = HashMap::new();
    for stars in db.constellations.values() {
        for star in stars {
            let Some(rec) = store.get(star) else {
                continue;
            };
            if !rec.path.ends_with("_skill.dbr") {
                continue;
            }
            let star_stats = level1_stats(rec, vocab);
            let mut controller = string_values(rec, "templateAutoCast").into_iter().next();
            let mut buff_stats = Vec::new();
            let mut duration = float_level1(rec, "skillActiveDuration");
            let mut icd = float_level1(rec, "skillCooldownTime");
            let mut type_name = rec.type_name.clone();
            // Buff procs: the payload record reached through `buffSkillName`.
            if let Some(buff_path) = string_values(rec, "buffSkillName").into_iter().next()
                && let Some(buff) = store.get(buff_path.as_ref())
            {
                buff_stats = level1_stats(buff, vocab);
                controller = controller
                    .or_else(|| string_values(buff, "templateAutoCast").into_iter().next());
                type_name = buff.type_name.clone();
                let bdur = float_level1(buff, "skillActiveDuration");
                if bdur > 0.0 {
                    duration = bdur;
                }
                let bicd = float_level1(buff, "skillCooldownTime");
                if bicd > 0.0 {
                    icd = bicd;
                }
            }
            let Some(controller) = controller else {
                continue;
            };
            let Some((trigger, chance)) = ProcTrigger::parse(controller) else {
                continue;
            };
            let has_damage = has_damage_payload(rec)
                || type_name.starts_with("Skill_Attack")
                || type_name.starts_with("Skill_Targeted");
            procs.insert(
                star.clone(),
                StarProc {
                    star: star.clone(),
                    trigger,
                    chance,
                    icd,
                    duration,
                    buff_stats,
                    damage_stats: star_stats,
                    type_name,
                    has_damage,
                },
            );
        }
    }
    db.procs = procs;
    db
}

/// Whether a star record carries an attack payload: flat damage
/// (`offensive{Type}Min/Max`, `offensiveElemental{Min/Max}`, single-value
/// `offensive{Type}`), weapon-damage percent, or a DoT
/// (`offensiveSlow{Type}Min/Max`).
fn has_damage_payload(rec: &Record) -> bool {
    rec.fields.iter().any(|f| {
        let n = f.name.as_str();
        let has_min_max = n.starts_with("offensive") && (n.ends_with("Min") || n.ends_with("Max"));
        if n == "weaponDamagePct" || n == "offensiveElemental" || has_min_max {
            return f.values.iter().any(|v| match v {
                FieldValue::Float(x) => *x != 0.0,
                FieldValue::UInt(u) => *u != 0,
                FieldValue::Str(_) => false,
            });
        }
        false
    })
}

/// Level-1 sparse stats of a record, following the class-skill parser's
/// convention: multi-entry arrays are indexed by level (level 1 = first
/// entry), single-entry arrays are constants. Deliberately NOT
/// `star_stats`'s last-value convention — that table predates the rotation
/// scheduler and keeps its own semantics for the passive fold.
fn level1_stats(rec: &Record, vocab: &mut StatVocab) -> Vec<SparseStat> {
    let mut buckets: Vec<HashMap<u16, f32>> = Vec::new();
    for f in &rec.fields {
        let values: Vec<f32> = f
            .values
            .iter()
            .filter_map(|v| match v {
                FieldValue::Float(x) => Some(*x),
                FieldValue::UInt(u) => Some(*u as f32),
                FieldValue::Str(_) => None,
            })
            .collect();
        if values.is_empty() {
            continue;
        }
        if ["templateName", "skillDisplayName", "skillBaseDescription"].contains(&f.name.as_str()) {
            continue;
        }
        let idx = vocab.intern(&f.name);
        let constant = values.len() == 1;
        while buckets.len() < values.len() {
            buckets.push(HashMap::new());
        }
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for bucket in buckets.iter_mut() {
                    *bucket.entry(idx).or_default() += v;
                }
            } else {
                *buckets[i].entry(idx).or_default() += v;
            }
        }
    }
    let mut out: Vec<SparseStat> = buckets
        .first()
        .map(|m| m.iter().map(|(&i, &v)| (i, v)).collect())
        .unwrap_or_default();
    out.sort_unstable_by_key(|&(i, _)| i);
    out
}

/// The first value of a numeric field on a record (the level-1 value of a
/// level array; single-entry arrays are constants).
fn float_level1(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Float(x) => Some(*x),
                FieldValue::UInt(u) => Some(*u as f32),
                FieldValue::Str(_) => None,
            })
        })
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    type ConstellationMap = HashMap<String, Vec<String>>;
    type AffinityMap = HashMap<String, [(f32, f32); 5]>;

    fn aff(given: (f32, f32)) -> [(f32, f32); 5] {
        let mut a = [(0.0f32, 0.0f32); 5];
        a[0] = given;
        a
    }

    /// (constellations, affinity, names): a feeder granting Eldritch (1.0),
    /// a strong constellation requiring Eldritch 1 that self-supports 2.0,
    /// a dependent requiring Eldritch 1 with no own Eldritch, and a plain
    /// constellation with no affinity.
    fn fixture() -> (ConstellationMap, AffinityMap, HashMap<String, String>) {
        let mut constellations = HashMap::new();
        constellations.insert("feeder".to_string(), vec!["star/f1".to_string()]);
        constellations.insert(
            "strong".to_string(),
            (0..8).map(|i| format!("star/strong{i}")).collect(),
        );
        constellations.insert(
            "dependent".to_string(),
            vec!["star/d1".to_string(), "star/d2".to_string()],
        );
        constellations.insert("plain".to_string(), vec!["star/p1".to_string()]);
        let mut affinity = HashMap::new();
        affinity.insert("feeder".to_string(), aff((1.0, 0.0)));
        affinity.insert("strong".to_string(), aff((2.0, 1.0)));
        affinity.insert("dependent".to_string(), aff((0.0, 1.0)));
        affinity.insert("plain".to_string(), [(0.0, 0.0); 5]);
        let names = HashMap::new();
        (constellations, affinity, names)
    }

    #[test]
    fn completed_constellation_supports_its_own_affinity() {
        let (constellations, affinity, names) = fixture();
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        // Strong requires Eldritch 1 and grants Eldritch 2: legal alone.
        assert!(rules.legal(&["strong".to_string()]));
        // A constellation with no own Eldritch is illegal without its feeder.
        assert!(!rules.legal(&["dependent".to_string()]));
        assert!(rules.violations(&["dependent".to_string()]).contains(
            &DevotionViolation::AffinityUnmet("dependent".to_string(), 0, 1.0, 0.0)
        ));
        // Feeder + dependent is legal: the feeder's affinity supports it.
        assert!(rules.legal(&["feeder".to_string(), "dependent".to_string()]));
    }

    #[test]
    fn feeder_removal_requires_no_dependent_star_left_unsupported() {
        let (constellations, affinity, names) = fixture();
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        let layout = ["feeder".to_string(), "dependent".to_string()];
        // Removing the feeder strands the dependent.
        let without_feeder = vec![layout[1].clone()];
        assert!(!rules.legal(&without_feeder));
        // Removing the dependent keeps the feeder legal.
        let without_dependent = vec![layout[0].clone()];
        assert!(rules.legal(&without_dependent));
        // Removing a feeder is fine when the remaining star self-supports.
        let layout = ["feeder".to_string(), "strong".to_string()];
        let without_feeder = vec![layout[1].clone()];
        assert!(rules.legal(&without_feeder));
    }

    #[test]
    fn crossroads_one_variant_per_color_all_colors_may_coexist() {
        let (constellations, affinity, _) = fixture();
        let mut constellations = constellations;
        let mut names = HashMap::new();
        for p in ["cross-eldritch-a", "cross-eldritch-b", "cross-chaos"] {
            constellations.insert(p.to_string(), vec![format!("star/{p}")]);
            names.insert(p.to_string(), "Crossroads".to_string());
        }
        let mut affinity = affinity;
        for p in ["cross-eldritch-a", "cross-eldritch-b"] {
            affinity.insert(p.to_string(), aff((1.0, 0.0)));
        }
        affinity.insert("cross-chaos".to_string(), aff((0.0, 1.0)));
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        // Two variants of the same color conflict.
        let same_color = [
            "cross-eldritch-a".to_string(),
            "cross-eldritch-b".to_string(),
        ];
        assert!(!rules.legal(&same_color));
        assert!(rules.violations(&same_color).contains(
            &DevotionViolation::CrossroadsColorConflict(
                "cross-eldritch-a".to_string(),
                "cross-eldritch-b".to_string(),
                0
            )
        ));
        // Different colors may coexist.
        let different_colors = ["cross-eldritch-a".to_string(), "cross-chaos".to_string()];
        assert!(rules.legal(&different_colors));
    }

    #[test]
    fn budget_unknown_and_duplicate_are_reported() {
        let (mut constellations, affinity, names) = fixture();
        // 8 + 2 = 10 points; raise one constellation's cost past the budget.
        constellations.insert(
            "plain".to_string(),
            (0..DEVOTION_POINT_BUDGET as usize + 1)
                .map(|i| format!("star/plain{i}"))
                .collect(),
        );
        let rules = DevotionRules::new(&constellations, &affinity, &names);
        let layout = ["plain".to_string()];
        assert!(
            rules
                .violations(&layout)
                .contains(&DevotionViolation::BudgetExceeded(
                    DEVOTION_POINT_BUDGET + 1,
                    DEVOTION_POINT_BUDGET
                ))
        );
        let dup = ["plain".to_string(), "plain".to_string()];
        assert!(
            rules
                .violations(&dup)
                .contains(&DevotionViolation::Duplicate("plain".to_string()))
        );
        let unknown = ["nope".to_string()];
        assert!(
            rules
                .violations(&unknown)
                .contains(&DevotionViolation::Unknown("nope".to_string()))
        );
    }

    #[test]
    fn hasher_is_deterministic_and_order_independent() {
        let stars = ["star/a", "star/b", "star/c", "star/d", "star/e"];
        let hasher_a = DevotionHasher::new(stars.iter().map(|s| s.to_string()));
        let hasher_b = DevotionHasher::new(stars.iter().map(|s| s.to_string()));
        let h1 = hasher_a.hash_stars(["star/a", "star/c", "star/e"].iter().copied());
        let h2 = hasher_b.hash_stars(["star/c", "star/e", "star/a"].iter().copied());
        assert_eq!(h1, h2, "order-independent and deterministic");
        // A different star set hashes differently (XOR collision possible but
        // not for this small fixed set).
        let h3 = hasher_a.hash_stars(["star/a", "star/b"].iter().copied());
        assert_ne!(h1, h3);
        // The empty set hashes to zero.
        assert_eq!(hasher_a.hash_stars(std::iter::empty()), 0);
        // XOR composition: the hash of the union equals the XOR of parts.
        let part1 = hasher_a.hash_stars(["star/a", "star/b"].iter().copied());
        let part2 = hasher_a.hash_stars(["star/c"].iter().copied());
        let union = hasher_a.hash_stars(["star/a", "star/b", "star/c"].iter().copied());
        assert_eq!(part1 ^ part2, union);
    }
}
