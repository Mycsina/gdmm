//! Devotion constellations and star skill stats.

use std::collections::{HashMap, HashSet};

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
    /// A selected star has no selected path from a root of its constellation.
    StarPrerequisiteUnmet {
        constellation: String,
        star: String,
        required_any_of: Vec<String>,
    },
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

    /// Affinity and Crossroads legality for an exact-star layout.
    ///
    /// Unknown stars, duplicate stars, and star-point budget are checked at
    /// the star level by `BuildValidator::validate_devotions`. Here we map
    /// selected stars back to their constellations:
    /// - Only *completed* constellations (every star selected) contribute to
    ///   the affinity pool (honoring completed-constellation self-support).
    /// - Every *touched* constellation (completed or partial) must satisfy its
    ///   required affinity from that completed pool.
    /// - At most one Crossroads variant per granted color may be touched.
    pub fn violations_for_stars(&self, selected_stars: &[String]) -> Vec<DevotionViolation> {
        let mut out = Vec::new();
        let selected: std::collections::HashSet<&str> =
            selected_stars.iter().map(String::as_str).collect();
        if selected.is_empty() {
            return out;
        }

        let mut constellation_paths: Vec<&String> = self.constellations.keys().collect();
        constellation_paths.sort();

        let mut touched: Vec<&String> = Vec::new();
        let mut pool = [0.0f32; 5];
        for path in constellation_paths {
            let stars = &self.constellations[path];
            if stars.is_empty() {
                continue;
            }
            let selected_count = stars
                .iter()
                .filter(|star| selected.contains(star.as_str()))
                .count();
            if selected_count == 0 {
                continue;
            }
            touched.push(path);
            if selected_count == stars.len()
                && let Some(aff) = self.affinity.get(path)
            {
                for k in 0..5 {
                    pool[k] += aff[k].0;
                }
            }
        }

        for path in &touched {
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

        for (i, a) in touched.iter().enumerate() {
            let Some(color_a) = self.crossroads_color(a) else {
                continue;
            };
            for b in touched.iter().skip(i + 1) {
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

    /// Check that every selected star is reachable through selected parents.
    pub fn validate_star_prerequisites(
        &self,
        db: &DevotionDb,
        selected_stars: &[String],
    ) -> Vec<DevotionViolation> {
        let selected: HashSet<&str> = selected_stars.iter().map(String::as_str).collect();
        let mut out = Vec::new();
        if selected.is_empty() {
            return out;
        }

        let mut graphs: Vec<_> = db.star_links.iter().collect();
        graphs.sort_unstable_by_key(|(path, _)| *path);
        for (path, links) in graphs {
            let Some(stars) = self.constellations.get(path) else {
                continue;
            };
            if links.is_empty() || links.len() != stars.len() {
                continue;
            }
            let allocated: Vec<_> = stars
                .iter()
                .map(|s| selected.contains(s.as_str()))
                .collect();
            if !allocated.contains(&true) {
                continue;
            }

            let mut reachable = vec![false; stars.len()];
            loop {
                let mut changed = false;
                for (i, parents) in links.iter().enumerate() {
                    if allocated[i]
                        && !reachable[i]
                        && (parents.is_empty()
                            || parents.iter().any(|&p| reachable.get(p) == Some(&true)))
                    {
                        reachable[i] = true;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }

            for (i, parents) in links.iter().enumerate() {
                if allocated[i] && !reachable[i] {
                    out.push(DevotionViolation::StarPrerequisiteUnmet {
                        constellation: path.clone(),
                        star: stars[i].clone(),
                        required_any_of: parents
                            .iter()
                            .filter_map(|&p| stars.get(p))
                            .cloned()
                            .collect(),
                    });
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
/// order-independent and symmetric. incremental-evaluation cache can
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
/// (this module's `DevotionHasher` and the canonical build hashes).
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
    /// Constellation path -> parent indices for each star, in constellation order.
    /// Omitted when a non-root star has no resolvable parent.
    pub star_links: HashMap<String, Vec<Vec<usize>>>,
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
    pub procs: HashMap<String, crate::procs::ProcSkill>,
}

/// The rotation model of one devotion proc: its trigger, activation chance,
/// internal cooldown, and buff window, plus the star's level-1 damage stats
/// (the per-trigger payload the scheduler evaluates on the action
/// stream). Shared with item-granted skills: the type is
/// [`crate::procs::ProcSkill`], parsed here for stars and by the item model
/// for `itemSkillName` grants.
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

fn parse_star_links(
    rec: &Record,
    button_index_to_star_pos: &HashMap<usize, usize>,
) -> Option<Vec<Vec<usize>>> {
    let mut links = vec![Vec::new(); button_index_to_star_pos.len()];
    for (&button, &star) in button_index_to_star_pos {
        if button == 1 {
            continue;
        }
        let field = format!("devotionLinks{button}");
        let parents = &mut links[star];
        parents.extend(
            rec.fields
                .iter()
                .find(|f| f.name == field)?
                .values
                .iter()
                .filter_map(|v| {
                    let button = match v {
                        FieldValue::UInt(n) => *n as usize,
                        FieldValue::Float(n) if (1.0..=8.0).contains(n) && n.fract() == 0.0 => {
                            *n as usize
                        }
                        _ => return None,
                    };
                    button_index_to_star_pos.get(&button).copied()
                }),
        );
        // A missing prerequisite record cannot turn this star into a root.
        if parents.is_empty() {
            return None;
        }
    }
    Some(links)
}

pub fn build_devotion_db(store: &Store, vocab: &mut StatVocab) -> DevotionDb {
    crate::procs::ensure_proc_rr_fields(vocab);
    let mut db = DevotionDb {
        constellations: HashMap::new(),
        star_links: HashMap::new(),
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
        let mut button_index_to_star_pos = HashMap::new();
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
                button_index_to_star_pos.insert(i, stars.len());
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
        if let Some(links) = parse_star_links(rec, &button_index_to_star_pos) {
            db.star_links.insert(rec.path.clone(), links);
        }
        db.constellations.insert(rec.path.clone(), stars);
        db.names.insert(rec.path.clone(), name);
        db.affinity.insert(rec.path.clone(), affinity);
    }

    // Proc metadata: every star reachable through a constellation's
    // button list that carries a `templateAutoCast` controller (damage procs
    // and buff/debuff procs) gets its trigger class, activation chance,
    // internal cooldown, and buff window parsed. Buff procs link the payload
    // through `buffSkillName` to a `*_skill_buff.dbr` record that carries the
    // controller and the buff's level-1 stats and duration. Only reachable
    // stars are parsed, so dead records (`*_skill_old.dbr`) never bind.
    let mut procs: HashMap<String, crate::procs::ProcSkill> = HashMap::new();
    for stars in db.constellations.values() {
        for star in stars {
            let Some(rec) = store.get(star) else {
                continue;
            };
            if !rec.path.ends_with("_skill.dbr") {
                continue;
            }
            // The controller: the star's `templateAutoCast`, else the linked
            // buff record's. The controller record's own `triggerType` and
            // `chanceToRun` fields are authoritative (the filename is the
            // fallback); `onanyhit` is the player-hit trigger (HitByEnemy),
            // matching the controller records and the tooltip convention.
            let mut controller = string_values(rec, "templateAutoCast").into_iter().next();
            let mut buff_rec: Option<&Record> = None;
            if let Some(buff_path) = string_values(rec, "buffSkillName").into_iter().next()
                && let Some(buff) = store.get(buff_path.as_ref())
            {
                buff_rec = Some(buff);
                controller = controller
                    .or_else(|| string_values(buff, "templateAutoCast").into_iter().next());
            }
            let Some(controller) = controller else {
                continue;
            };
            let Some((trigger, chance)) = crate::procs::parse_controller(store, controller) else {
                continue;
            };
            let proc = crate::procs::skill_to_proc(rec, vocab, 1, trigger, chance, buff_rec);
            procs.insert(star.clone(), proc);
        }
    }
    db.procs = procs;
    db
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::Field;

    #[test]
    fn devotion_links_use_resolved_button_positions_and_keep_multiple_parents() {
        let constellation = "records/ui/skills/devotion/constellations/constellation_test.dbr";
        let mut records = HashMap::new();
        let mut fields = Vec::new();
        // Button 2 has no record. Later button numbers must still resolve
        // correctly as both children and parents.
        for i in [1, 2, 3, 5, 8] {
            let button = format!("button/{i}");
            let star = format!("records/skills/devotion/test_{i}.dbr");
            fields.push(Field {
                name: format!("devotionButton{i}"),
                values: vec![FieldValue::Str(button.clone())],
            });
            if i == 2 {
                continue;
            }
            records.insert(
                button.clone(),
                Record {
                    path: button,
                    type_name: "Button".into(),
                    fields: vec![Field {
                        name: "skillName".into(),
                        values: vec![FieldValue::Str(star.clone())],
                    }],
                },
            );
            records.insert(
                star.clone(),
                Record {
                    path: star,
                    type_name: "Skill".into(),
                    fields: vec![],
                },
            );
        }
        for (i, values) in [
            (3, vec![FieldValue::UInt(1)]),
            (5, vec![FieldValue::Float(3.0)]),
            (8, vec![FieldValue::UInt(3), FieldValue::Float(5.0)]),
        ] {
            fields.push(Field {
                name: format!("devotionLinks{i}"),
                values,
            });
        }
        records.insert(
            constellation.into(),
            Record {
                path: constellation.into(),
                type_name: "Constellation".into(),
                fields,
            },
        );
        let store = Store {
            records,
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let db = build_devotion_db(&store, &mut StatVocab::default());
        assert_eq!(
            db.constellations[constellation],
            [1, 3, 5, 8].map(|i| format!("records/skills/devotion/test_{i}.dbr"))
        );
        assert_eq!(
            db.star_links[constellation],
            [vec![], vec![0], vec![1], vec![1, 2]]
        );
    }

    #[test]
    fn star_prerequisites_accept_either_reachable_parent_and_reject_cycles() {
        let db = DevotionDb {
            constellations: HashMap::from([(
                "graph".into(),
                ["root", "join", "left", "right", "cycle-a", "cycle-b"]
                    .map(String::from)
                    .to_vec(),
            )]),
            star_links: HashMap::from([(
                "graph".into(),
                vec![vec![], vec![2, 3], vec![0], vec![0], vec![5], vec![4]],
            )]),
            names: HashMap::new(),
            star_stats: HashMap::new(),
            affinity: HashMap::new(),
            procs: HashMap::new(),
        };
        let rules = DevotionRules::new(&db.constellations, &db.affinity, &db.names);
        for parent in ["left", "right"] {
            let selected = ["join", parent, "root"].map(String::from);
            assert!(rules.validate_star_prerequisites(&db, &selected).is_empty());
        }
        let selected = ["cycle-b", "root", "cycle-a", "join"].map(String::from);
        assert_eq!(
            rules.validate_star_prerequisites(&db, &selected),
            [
                ("join", vec!["left", "right"]),
                ("cycle-a", vec!["cycle-b"]),
                ("cycle-b", vec!["cycle-a"]),
            ]
            .map(|(star, parents)| DevotionViolation::StarPrerequisiteUnmet {
                constellation: "graph".into(),
                star: star.into(),
                required_any_of: parents.into_iter().map(String::from).collect(),
            })
        );
    }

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
    fn exact_stars_enforce_completed_affinity_and_crossroads_rules() {
        let (mut constellations, mut affinity, _) = fixture();
        let mut names = HashMap::new();
        for p in ["cross-a", "cross-b"] {
            constellations.insert(p.to_string(), vec![format!("star/{p}")]);
            names.insert(p.to_string(), "Crossroads".to_string());
            affinity.insert(p.to_string(), aff((1.0, 0.0)));
        }
        let rules = DevotionRules::new(&constellations, &affinity, &names);

        // Partial star in `dependent` without feeder fails affinity.
        let partial_dep = ["star/d1".to_string()];
        assert!(rules.violations_for_stars(&partial_dep).contains(
            &DevotionViolation::AffinityUnmet("dependent".to_string(), 0, 1.0, 0.0)
        ));

        // Partial `strong` cannot self-support until completed.
        let partial_strong = ["star/strong0".to_string(), "star/strong1".to_string()];
        assert!(rules.violations_for_stars(&partial_strong).contains(
            &DevotionViolation::AffinityUnmet("strong".to_string(), 0, 1.0, 0.0)
        ));

        // Completed `strong` (all 8 stars) self-supports cleanly.
        let full_strong: Vec<String> = (0..8).map(|i| format!("star/strong{i}")).collect();
        assert!(rules.violations_for_stars(&full_strong).is_empty());

        // Completed feeder + partial dependent is legal.
        let fed_partial = ["star/f1".to_string(), "star/d1".to_string()];
        assert!(rules.violations_for_stars(&fed_partial).is_empty());

        // Two Crossroads stars of the same color conflict.
        let conflict = ["star/cross-a".to_string(), "star/cross-b".to_string()];
        assert!(rules.violations_for_stars(&conflict).contains(
            &DevotionViolation::CrossroadsColorConflict(
                "cross-a".to_string(),
                "cross-b".to_string(),
                0
            )
        ));
    }
}
