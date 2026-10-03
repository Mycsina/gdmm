//! Build skeletons: the outer discovery layer's archetype
//! candidates.
//!
//! A [`BuildSkeleton`] names one plausible build shape: a mastery pair, the
//! offensive engine skill that carries the build, the playstyle the engine's
//! data implies, and any mandatory mechanic the record declares. Mastery
//! selection never enters the inner search state; the discovery funnel
//! feeds skeletons into improve-style optimization as fixed class + main-skill
//! seeds.
//!
//! Everything here is derived from already-loaded model data: engine
//! candidacy comes from the skill template families the model parses
//! (`type_name` through [`button_class`]), and the attacker/caster split
//! comes from weapon-scaling signals (the weapon-attack template families
//! plus nonzero `weaponDamagePct`/`weaponDamageMultiplier` levels). Where
//! the parsed data does not answer a question, the value stays `Unknown` —
//! the confidence gate depends on that honesty. The per-weapon-type
//! requirement flags (`Axe`, `Sword2h`, `dualWieldOnly`, ...) are not parsed
//! onto [`Skill`] records, so [`WeaponRequirement`] is `Unknown` for every
//! skeleton today.

use crate::skills::{ButtonClass, ClassTree, Skill, button_class};
use crate::vocab::StatVocab;

/// How a skeleton's engine deals its damage, from its template family and
/// parsed stats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Playstyle {
    /// Scales with weapon damage: a weapon-attack template family or a
    /// nonzero `weaponDamagePct`/`weaponDamageMultiplier` level.
    Attacker,
    /// An offensive active with no weapon-scaling signal at any level.
    Caster,
    /// Beam/drain/channeled tick damage (held main, per-tick energy).
    Channel,
    /// The engine summons a pet (`SpawnPet`-family template).
    Pet,
    /// The parsed data did not determine a playstyle; never guessed.
    Unknown,
}

/// The weapon/form requirement of the engine skill. Only derivable from an
/// explicit weapon-mode field on the parsed record; no such field is carried
/// on [`Skill`] today, so every skeleton reports [`WeaponRequirement::Unknown`]
/// until the model parses the requirement flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponRequirement {
    OneHand,
    DualWield,
    TwoHand,
    Ranged,
    Caster,
    Unknown,
}

/// One plausible build shape: a mastery pair plus its primary damage engine.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BuildSkeleton {
    /// The two class tree ids, ascending.
    pub mastery_pair: [u8; 2],
    /// The engine skill's record path.
    pub main_skill: String,
    /// The engine skill's display name.
    pub skill_name: String,
    pub playstyle: Playstyle,
    pub weapon_requirement: WeaponRequirement,
    /// Mandatory mechanics the engine record declares.
    pub notes: Option<String>,
}

/// The `gdmm dev skeletons` output format.
pub const SKELETONS_FORMAT: &str = "gdmm-skeletons-v1";

/// The skeleton discovery file: the full candidate list over the loaded
/// model, self-describing via [`SKELETONS_FORMAT`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SkeletonFile {
    pub format: String,
    pub skeletons: Vec<BuildSkeleton>,
}

impl SkeletonFile {
    pub fn new(skeletons: Vec<BuildSkeleton>) -> Self {
        Self {
            format: SKELETONS_FORMAT.to_string(),
            skeletons,
        }
    }
}

/// The pet-summon templates: the only pets that count as engine candidates
/// (every other pet-flagged or passive/modifier/toggle family is skipped).
const PET_SPAWN_TYPES: &[&str] = &["Skill_TargetedSpawnPet", "Skill_SpawnPet"];

/// The default-attack replacer templates (Cadence/Savagery/Righteous
/// Fervor): held mains that scale with the wielded weapon.
const WEAPON_POOL_TYPES: &[&str] = &[
    "Skill_WeaponPool_BasicAttack",
    "Skill_WeaponPool_Default",
    "Skill_WeaponPool_ChargedFinale",
    "Skill_WeaponPool_ChargedScaling",
];

/// The channeled families: damage lands per tick while held (the same set
/// the evaluator's channel rate model treats as channeled).
fn is_channel_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "Skill_AttackSpellBeam" | "Skill_AttackSpellDrain"
    ) || type_name.starts_with("SkillChanneled")
        || type_name.starts_with("Skill_Channeler")
}

/// Whether the template family itself is weapon-bound (the same prefixes the
/// evaluator's weapon-damage fold treats as weapon skills).
fn is_weapon_template(type_name: &str) -> bool {
    type_name.starts_with("Skill_WeaponPool")
        || type_name.starts_with("Skill_AttackWeapon")
        || type_name.starts_with("Skill_MeleeAttack")
}

/// Generate one skeleton per (unordered mastery pair, offensive engine
/// candidate), sorted by pair then record path. Pure function over the
/// loaded class trees; the vocabulary supplies the weapon-scaling stat
/// indices (a name the vocabulary does not know simply cannot mark a skill
/// as weapon-scaling).
pub fn generate_skeletons(trees: &[ClassTree], vocab: &StatVocab) -> Vec<BuildSkeleton> {
    let weapon_stats: Vec<u16> = [
        vocab.get("weaponDamagePct"),
        vocab.get("weaponDamageMultiplier"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut order: Vec<&ClassTree> = trees.iter().collect();
    order.sort_by_key(|t| t.id);
    let engines: Vec<Vec<(&Skill, Playstyle)>> = order
        .iter()
        .map(|t| {
            t.skills
                .iter()
                .filter_map(|s| engine_playstyle(s, &weapon_stats).map(|p| (s, p)))
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for i in 0..order.len() {
        for j in i + 1..order.len() {
            let pair = [order[i].id, order[j].id];
            for half in [&engines[i], &engines[j]] {
                for (skill, playstyle) in half {
                    out.push(BuildSkeleton {
                        mastery_pair: pair,
                        main_skill: skill.path.clone(),
                        skill_name: skill.name.clone(),
                        playstyle: *playstyle,
                        weapon_requirement: WeaponRequirement::Unknown,
                        notes: mechanic_notes(skill),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.mastery_pair, &a.main_skill).cmp(&(&b.mastery_pair, &b.main_skill)));
    out.dedup_by(|a, b| a.mastery_pair == b.mastery_pair && a.main_skill == b.main_skill);
    out
}

/// The playstyle of one offensive engine candidate, or `None` when the skill
/// is not an engine: passives, modifiers, toggles, procs, movement skills,
/// and utility actives are skipped. Pets are skipped unless their template
/// is a `SpawnPet` family (those summon the archetype's damage dealer).
fn engine_playstyle(skill: &Skill, weapon_stats: &[u16]) -> Option<Playstyle> {
    let t = skill.type_name.as_str();
    let pet = PET_SPAWN_TYPES.contains(&t);
    let attack =
        t.starts_with("Skill_Attack") || WEAPON_POOL_TYPES.contains(&t) || is_channel_type(t);
    match button_class(skill) {
        ButtonClass::HeldMain => Some(attack_style(t, skill, weapon_stats)),
        ButtonClass::Rotation if pet => Some(Playstyle::Pet),
        ButtonClass::Rotation if attack => Some(attack_style(t, skill, weapon_stats)),
        _ => None,
    }
}

/// The attack-engine playstyle: channels win (execution cadence), then the
/// weapon-scaling signal decides attacker vs caster. Every candidate here
/// carries an offensive template family, so the absence of any weapon
/// signal is itself the caster evidence.
fn attack_style(t: &str, skill: &Skill, weapon_stats: &[u16]) -> Playstyle {
    if is_channel_type(t) {
        return Playstyle::Channel;
    }
    if is_weapon_template(t) || has_weapon_scaling(skill, weapon_stats) {
        return Playstyle::Attacker;
    }
    Playstyle::Caster
}

/// Whether any parsed level of the skill scales it with weapon damage.
fn has_weapon_scaling(skill: &Skill, weapon_stats: &[u16]) -> bool {
    !weapon_stats.is_empty()
        && skill
            .level_stats
            .iter()
            .flatten()
            .any(|(i, v)| *v != 0.0 && weapon_stats.contains(i))
}

/// The mandatory mechanics the engine record declares (joined for display).
fn mechanic_notes(skill: &Skill) -> Option<String> {
    let mut notes = Vec::new();
    if skill.exclusive {
        notes.push("exclusive skill");
    }
    if skill.is_charge_skill {
        notes.push("cooldown charges");
    }
    (!notes.is_empty()).then(|| notes.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn bare_skill(path: &str, type_name: &str) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            tier: 1,
            mastery_req: 0,
            max_level: 12,
            ultimate: 16,
            links: vec![],
            modifiers: vec![],
            conversions: vec![],
            level_stats: vec![vec![]],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            charge_level: 0,
            cast_time_seconds: 0.0,
            cast_time_default: 0.0,
            pet_spawn: None,
            granted_attack: None,
            sub_skill: None,
            name_tag: None,
            clear_meta: Default::default(),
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

    fn tree(id: u8, name: &str, skills: Vec<Skill>) -> ClassTree {
        ClassTree {
            id,
            name: name.to_string(),
            mastery: bare_skill(
                &format!("records/test/class{id}/mastery.dbr"),
                "Skill_Mastery",
            ),
            skills,
        }
    }

    #[test]
    fn synthetic_trees_classify_engines_and_enumerate_pairs() {
        let mut vocab = StatVocab::new();
        let wd = vocab.intern("weaponDamagePct");

        let mut projectile =
            bare_skill("records/test/class03/grenade.dbr", "Skill_AttackProjectile");
        // %Weapon Damage from rank 2 on: an attacker signal in parsed stats.
        projectile.level_stats = vec![vec![], vec![(wd, 15.0)]];
        let ray = bare_skill("records/test/class03/ray.dbr", "Skill_AttackSpellBeam");
        let raven = bare_skill("records/test/class03/raven1.dbr", "Skill_TargetedSpawnPet");
        let passive = bare_skill("records/test/class03/passive.dbr", "Skill_Passive");
        let aura = bare_skill("records/test/class03/aura.dbr", "Skill_BuffSelfToggled");
        let modifier = bare_skill("records/test/class03/mod1.dbr", "Skill_Modifier");

        let nuke = bare_skill("records/test/class07/devastation.dbr", "Skill_AttackSpell");
        let cadence = bare_skill(
            "records/test/class07/cadence.dbr",
            "Skill_WeaponPool_ChargedFinale",
        );
        let leap = bare_skill("records/test/class07/leap.dbr", "Skill_AttackRadiusLeap");
        // The shared pet record listed in a second tree (cross-tree dupe).
        let raven_dupe = bare_skill(&raven.path, &raven.type_name);

        let trees = vec![
            tree(7, "seven", vec![nuke, cadence, leap, raven_dupe]),
            tree(
                3,
                "three",
                vec![projectile, ray, raven, passive, aura, modifier],
            ),
            tree(
                9,
                "nine",
                vec![bare_skill(
                    "records/test/class09/ward.dbr",
                    "Skill_BuffSelfToggled",
                )],
            ),
        ];

        let skeletons = generate_skeletons(&trees, &vocab);

        // Pair enumeration: three unordered pairs from three trees, each
        // ascending and valid.
        let pairs: BTreeSet<[u8; 2]> = skeletons.iter().map(|s| s.mastery_pair).collect();
        assert_eq!(
            pairs,
            BTreeSet::from([[3, 7], [3, 9], [7, 9]]),
            "every unordered pair is enumerated"
        );

        let style = |pair: [u8; 2], suffix: &str| {
            skeletons
                .iter()
                .find(|s| s.mastery_pair == pair && s.main_skill.ends_with(suffix))
                .map(|s| s.playstyle)
                .unwrap_or_else(|| panic!("{pair:?} has no engine ending in {suffix}"))
        };
        assert_eq!(style([3, 7], "grenade.dbr"), Playstyle::Attacker);
        assert_eq!(style([3, 7], "ray.dbr"), Playstyle::Channel);
        assert_eq!(style([3, 7], "raven1.dbr"), Playstyle::Pet);
        assert_eq!(style([3, 7], "cadence.dbr"), Playstyle::Attacker);
        assert_eq!(style([3, 7], "devastation.dbr"), Playstyle::Caster);

        // Deduplication: the shared pet record yields ONE skeleton for the
        // pair listing it twice, and one per pair that sees it once through
        // either tree.
        let ravens: Vec<&BuildSkeleton> = skeletons
            .iter()
            .filter(|s| s.main_skill.ends_with("raven1.dbr"))
            .collect();
        assert_eq!(
            ravens.len(),
            3,
            "one skeleton per (pair, main_skill); the cross-tree dupe collapses"
        );
        assert_eq!(
            ravens.iter().filter(|s| s.mastery_pair == [3, 7]).count(),
            1,
            "the pet shared by both trees deduplicates within the pair"
        );

        // Excluded families produce nothing.
        assert!(!skeletons.iter().any(|s| s.main_skill.ends_with("passive")));
        assert!(!skeletons.iter().any(|s| s.main_skill.ends_with("aura")));
        assert!(!skeletons.iter().any(|s| s.main_skill.ends_with("mod1")));
        assert!(!skeletons.iter().any(|s| s.main_skill.ends_with("leap")));

        // A toggle-only tree contributes no engine of its own: its pairs
        // carry exactly the other tree's engines.
        for pair in [[3_u8, 9], [7, 9]] {
            let in_pair: Vec<&BuildSkeleton> = skeletons
                .iter()
                .filter(|s| s.mastery_pair == pair)
                .collect();
            assert_eq!(
                in_pair.len(),
                3,
                "{pair:?} carries the other tree's engines"
            );
            assert!(
                in_pair.iter().all(|s| !s.main_skill.ends_with("ward")),
                "the toggle-only tree lists no engine"
            );
        }
        // Total: 5 engines on (3, 7), 3 on each toggle-only pair.
        assert_eq!(skeletons.len(), 11);

        // Output is deterministic: sorted by pair then path.
        let mut sorted = skeletons.clone();
        sorted.sort_by(|a, b| {
            (&a.mastery_pair, &a.main_skill).cmp(&(&b.mastery_pair, &b.main_skill))
        });
        assert_eq!(skeletons, sorted);
    }

    #[test]
    fn mandatory_mechanics_land_in_notes() {
        let vocab = StatVocab::new();
        let mut grenado = bare_skill("records/test/class02/grenado.dbr", "Skill_AttackProjectile");
        grenado.is_charge_skill = true;
        let mut exclusive = bare_skill("records/test/class05/x.dbr", "Skill_AttackSpell");
        exclusive.exclusive = true;
        let trees = vec![
            tree(2, "two", vec![grenado]),
            tree(5, "five", vec![exclusive]),
        ];
        let skeletons = generate_skeletons(&trees, &vocab);
        assert_eq!(skeletons.len(), 2);
        let charges = skeletons
            .iter()
            .find(|s| s.main_skill.ends_with("grenado.dbr"))
            .unwrap();
        assert_eq!(charges.notes.as_deref(), Some("cooldown charges"));
        let excl = skeletons
            .iter()
            .find(|s| s.main_skill.ends_with("/x.dbr"))
            .unwrap();
        assert_eq!(excl.notes.as_deref(), Some("exclusive skill"));
    }

    /// Live-data smoke: generation over the real store yields skeletons for
    /// the installed game build, including the Grenado engine record, and
    /// every mastery pair is valid ascending ids of real class trees.
    #[test]
    fn skeleton_generation_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = crate::store::load_model_store(&game_dir).expect("model store loads");
        let mut vocab = StatVocab::new();
        let trees = crate::skills::class_trees(&store, &mut vocab);
        let skeletons = generate_skeletons(&trees, &vocab);
        assert!(!skeletons.is_empty(), "live data yields skeletons");
        assert_eq!(
            SkeletonFile::new(skeletons.clone()).format,
            SKELETONS_FORMAT
        );
        assert!(
            skeletons
                .iter()
                .any(|s| s.main_skill == "records/skills/playerclass02/grenado1.dbr"),
            "the Grenado engine record is a discovered skeleton"
        );
        let ids: BTreeSet<u8> = trees.iter().map(|t| t.id).collect();
        for pair in skeletons.iter().map(|s| s.mastery_pair) {
            assert!(pair[0] < pair[1], "ascending pair {pair:?}");
            assert!(ids.contains(&pair[0]) && ids.contains(&pair[1]));
        }
    }
}
