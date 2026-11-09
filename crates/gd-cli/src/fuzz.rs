//! Business-rule checks for armor mitigation and channeled damage over time.

use gd_evaluator::build::Evaluator;
use gd_model::build_spec::Build;
use gd_model::charsheet::CharConfig;
use gd_model::damage::TargetProfile;
use gd_model::items::ItemDb;
use gd_model::skills::ClassTree;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct CheckFail {
    pub invariant: &'static str,
    pub seed: u64,
    pub detail: String,
}

impl CheckFail {
    fn new(invariant: &'static str, seed: u64, detail: impl Into<String>) -> Self {
        Self {
            invariant,
            seed,
            detail: detail.into(),
        }
    }
}

/// Metamorphic a (pure part): the 1000 phys / 50% resist / 400 armor /
/// 100% absorption example yields ~100 (resist before armor), not ~300.
pub fn check_armor_after_resist_pure(seed: u64) -> Option<CheckFail> {
    use gd_model::damage::{armor_factor_post_resist, effective_resist};
    let resist = effective_resist(50.0, 0.0, 0.0, 0.0);
    let post_resist = 1000.0 * (1.0 - resist);
    let factor = armor_factor_post_resist(400.0, 1.0, post_resist);
    let mitigated = post_resist * factor;
    let wrong_order = 1000.0 * armor_factor_post_resist(400.0, 1.0, 1000.0) * (1.0 - resist);
    if (mitigated - 100.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "armor-after-resist",
            seed,
            format!(
                "example yields {mitigated}, expected ~100 (wrong order would give {wrong_order})"
            ),
        ));
    }
    if (mitigated - wrong_order).abs() < 10.0 {
        return Some(CheckFail::new(
            "armor-after-resist",
            seed,
            format!("the two mitigation orders must differ ({mitigated} vs {wrong_order})"),
        ));
    }
    None
}

/// Metamorphic c: the channeled DoT application rate is hold_fraction x
/// ticks_per_sec, independent of direct damage magnitude.
pub fn check_channeled_dot_rate() -> Option<CheckFail> {
    let dot_dps = |direct: f32| -> f32 {
        let (vocab, channel, interrupter) = synthetic_channel_setup(direct);
        let ev = synthetic_evaluator(&vocab, vec![channel, interrupter]);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/channel.dbr".to_string(), 1);
        build
            .skills
            .points
            .insert("skills/interrupter.dbr".to_string(), 1);
        let mut results = gd_rotation::evaluate_rotation_targets(
            &ev,
            &build,
            Some("skills/channel.dbr"),
            &[TargetProfile::default()],
            &CharConfig::default(),
            &gd_rotation::RotationConfig {
                duration_seconds: 10.0,
                priority: vec![
                    "skills/interrupter.dbr".to_string(),
                    "skills/channel.dbr".to_string(),
                ],
                ..Default::default()
            },
        );
        results.pop().unwrap().dot_dps
    };
    let low = dot_dps(25.0);
    let high = dot_dps(10_000.0);
    if (low - 50.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "channeled-dot-rate",
            0,
            format!("five held seconds at 4 ticks/s of a 0.25 s DoT: expected 50, got {low}"),
        ));
    }
    if (high - low).abs() > 1e-2 {
        return Some(CheckFail::new(
            "channeled-dot-rate",
            0,
            format!("DoT rate changed with direct damage magnitude: {low} vs {high}"),
        ));
    }
    None
}

/// Metamorphic a (pipeline part): the worked example through the evaluator's
/// own hit pipeline.
pub fn check_armor_after_resist_pipeline() -> Option<CheckFail> {
    let mut vocab = gd_model::vocab::StatVocab::new();
    let phys_min = vocab.intern("offensivePhysicalMin");
    let mut skill = synthetic_skill("skills/physical.dbr", "Skill_AttackProjectile");
    skill.max_level = 1;
    skill.ultimate = 1;
    skill.level_stats = vec![vec![(phys_min, 1_000.0)]];
    let ev = synthetic_evaluator(&vocab, vec![skill]);
    let mut build = Build::default();
    build
        .skills
        .points
        .insert("skills/physical.dbr".to_string(), 1);
    let mut target = TargetProfile::default();
    target.resists[gd_model::damage::PHYS as usize] = 50.0;
    target.armor = 400.0;
    target.absorption = 100.0;
    let result = ev.evaluate_target(
        &build,
        Some("skills/physical.dbr"),
        &target,
        &CharConfig::from_allocations(100, [0; 3], [0, 0]),
    );
    let dealt = result.dmg_breakdown[gd_model::damage::PHYS as usize];
    if (dealt - 100.0).abs() > 1e-2 {
        return Some(CheckFail::new(
            "armor-after-resist",
            0,
            format!("pipeline dealt {dealt} physical, expected ~100 (not ~300)"),
        ));
    }
    None
}

// ---------------------------------------------------------------------------
// Synthetic evaluators (no game data needed)
// ---------------------------------------------------------------------------

/// A minimal empty skill (the delta.rs fixture shape).
fn synthetic_skill(path: &str, type_name: &str) -> gd_model::skills::Skill {
    gd_model::skills::Skill {
        path: path.to_string(),
        type_name: type_name.to_string(),
        name: path.to_string(),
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
        pet_bonuses: vec![],
        damage_payload_levels: vec![],
        is_charge_skill: false,
    }
}

/// The channeled-DoT fixture pair (mirror of the scheduler tests): the
/// channel ticks 4/s with a 0.25 s fire DoT; the interrupter holds the
/// channel to five held seconds in a ten-second window.
fn synthetic_channel_setup(
    direct: f32,
) -> (
    gd_model::vocab::StatVocab,
    gd_model::skills::Skill,
    gd_model::skills::Skill,
) {
    let mut vocab = gd_model::vocab::StatVocab::new();
    for n in [
        "skillCooldownTime",
        "skillManaCost",
        "offensiveFireMin",
        "offensiveFireMax",
        "duration",
        "offensiveSlowFireMin",
        "offensiveSlowFireMax",
        "offensiveSlowFireDurationMin",
    ] {
        vocab.intern(n);
    }
    let cd = vocab.get("skillCooldownTime").unwrap();
    let cost = vocab.get("skillManaCost").unwrap();
    let fmin = vocab.get("offensiveFireMin").unwrap();
    let fmax = vocab.get("offensiveFireMax").unwrap();
    let mut channel = synthetic_skill("skills/channel.dbr", "Skill_AttackSpellBeam");
    channel.max_level = 1;
    channel.ultimate = 1;
    channel.level_stats = vec![vec![(fmin, direct), (fmax, direct), (cd, 0.0), (cost, 0.0)]];
    channel.level_stats[0].extend([
        (vocab.get("duration").unwrap(), 0.25),
        (vocab.get("offensiveSlowFireMin").unwrap(), 100.0),
        (vocab.get("offensiveSlowFireMax").unwrap(), 100.0),
        (vocab.get("offensiveSlowFireDurationMin").unwrap(), 0.25),
    ]);
    let mut interrupter = synthetic_skill("skills/interrupter.dbr", "Skill_AttackProjectile");
    interrupter.max_level = 1;
    interrupter.ultimate = 1;
    interrupter.level_stats = vec![vec![(fmin, 0.0), (fmax, 0.0), (cd, 2.0), (cost, 0.0)]];
    interrupter.cast_time_seconds = 1.0;
    (vocab, channel, interrupter)
}

/// The empty item db for the synthetic evaluators.
fn synthetic_items() -> ItemDb {
    ItemDb {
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
    }
}

/// The synthetic evaluator over two empty trees with the given skills.
fn synthetic_evaluator<'a>(
    vocab: &'a gd_model::vocab::StatVocab,
    skills: Vec<gd_model::skills::Skill>,
) -> Evaluator<'a> {
    let tree = ClassTree {
        id: 0,
        name: "T0".to_string(),
        mastery: synthetic_skill("mastery0", ""),
        skills,
    };
    let empty = ClassTree {
        id: 1,
        name: "T1".to_string(),
        mastery: synthetic_skill("mastery1", ""),
        skills: Vec::new(),
    };
    let trees = Box::new([tree, empty]);
    let items = Box::new(synthetic_items());
    let constellations = Box::new(HashMap::new());
    let star_stats = Box::new(HashMap::new());
    let affinity = Box::new(HashMap::new());
    let devotion_names = Box::new(HashMap::new());
    let procs = Box::new(HashMap::new());
    let sets = Box::new(HashMap::<String, gd_model::items::SetRecord>::new());
    let mut ev = Evaluator {
        trees: Box::leak(trees),
        items: Box::leak(items),
        vocab,
        constellations: Box::leak(constellations),
        star_stats: Box::leak(star_stats),
        affinity: Box::leak(affinity),
        devotion_names: Box::leak(devotion_names),
        procs: Box::leak(procs),
        sets: Box::leak(sets),
        skill_index: HashMap::new(),
        item_sets: HashMap::new(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint: 0,
        hash_values: HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    ev.build_index();
    ev
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Armor mitigation follows resistance reduction before armor absorption.
    #[test]
    fn fuzz_armor_after_resist_order() {
        let failure = check_armor_after_resist_pure(0xF00D);
        assert!(failure.is_none(), "{failure:?}");
    }

    /// The metamorphic checks over synthetic evaluator data: the worked
    /// armor example through the real hit pipeline and the channeled DoT
    /// application-rate contract.
    #[test]
    fn fuzz_metamorphic_pipeline() {
        let mut failures = Vec::new();
        if let Some(f) = check_armor_after_resist_pipeline() {
            failures.push(f);
        }
        if let Some(f) = check_channeled_dot_rate() {
            failures.push(f);
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
}
