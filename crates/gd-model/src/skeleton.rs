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
