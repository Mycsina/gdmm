use std::collections::HashMap;

use crate::clear::ClearMeta;
use crate::store::Store;
use crate::vocab::{SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Numeric metadata fields that are NOT character stats (skill system fields).
const NON_STAT_FIELDS: &[&str] = &[
    "skillTier",
    "skillMasteryLevelRequired",
    "skillMaxLevel",
    "skillUltimateLevel",
    "exclusiveSkill",
    "unarmedOnly",
    "dualWieldOnly",
    "isPetDisplayable",
    "excludeRacialDamage",
    "skillChargeTime",
    "skillChargeTimeRanged",
    "skillChargeLevel",
    "skillChargeDuration",
    "skillChargeMultipliers",
    "skillComboChargeMultipliers",
    "skillComboChargeSpendReduction",
    "skillDamagePercentage",
    "ProjectileSpeedFactor",
    "skillConnectionOff",
];

#[derive(Debug, Clone)]
pub struct Skill {
    pub path: String,
    pub type_name: String,
    pub name: String,
    pub tier: u8,
    pub mastery_req: u8,
    pub max_level: u8,
    pub ultimate: u8,
    /// Named string references to other records (skill graph links).
    pub links: Vec<(String, String)>,
    /// Modifier skills attached to this skill in the class tree (e.g. the
    /// Grenado transmuter/modifiers). Their stats fold into this skill's hit.
    pub modifiers: Vec<String>,
    /// Skill damage conversions (transmuters): (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
    /// [level-1] sparse stat vector for each level 1..=ultimate.
    pub level_stats: Vec<Vec<SparseStat>>,
    /// Rank-indexed pet-pool stats from direct `petBonusName` record(s).
    /// Unsupported or unresolved links remain visible in `links` without an
    /// entry here, so callers can report the missing route explicitly.
    pub pet_bonuses: Vec<PetBonus>,
    /// Rank-indexed evidence from the parsed buff/implementation chain for
    /// authored damage fields, including `skillDamagePercentage` metadata
    /// excluded from the character-stat vectors.
    pub damage_payload_levels: Vec<bool>,
    /// For pet-spawn skills (Skill_TargetedSpawnPet): the debuff stats of the
    /// pet's attack (e.g. Thermite Mines' defensiveElementalResistance),
    /// as [level-1] sparse vectors mirroring `level_stats`.
    pub pet_debuff: Option<Vec<Vec<SparseStat>>>,
    /// Whether the skill is an Exclusive Skill (`exclusiveSkill = 1`). Only
    /// one exclusive may be active at a time in-game; the evaluator folds
    /// the stats of at most one (the one with the most points).
    pub exclusive: bool,
    /// Whether the skill's debuff RR only applies to frozen targets (its
    /// terminal buff record is `SkillBuff_DebufFreeze`, e.g. Olexra's Flash
    /// Freeze). Ordinary bosses resist freeze, so their fire-resist debuff
    /// must not count against them unless the target is freeze-eligible.
    pub rr_freezebound: bool,
    /// Charge-building hits before the charged finale (`skillChargeLevel`,
    /// e.g. Cadence's 2: the finale hits every 3rd attack).
    pub charge_level: u8,
    /// Base cast/animation time in seconds (before cast speed scaling): the
    /// authored `skillChargeTime` when present, otherwise the duration of the
    /// skill's named cast animation (`skillSpecialAnimationName`) resolved
    /// through the player animation table, otherwise the default spell-cast
    /// animation. Zero for instant-cast skills and when no animation data is
    /// available.
    pub cast_time_seconds: f32,
    /// The default spell-cast animation duration in seconds, for skills with
    /// a named special animation. The engine's cast-rate math (verified:
    /// `Player::CalculateSkillDps` computes
    /// `GetSpellCastSpeed x anim_fps/anim_frames` from the DEFAULT cast
    /// animation) drives the cooldown-charge cycle interval, so the
    /// charge-cycle `a` term uses this instead of the special-animation
    /// duration. Zero when the skill charges up (`skillChargeTime`) or is
    /// instant-cast.
    pub cast_time_default: f32,
    /// For pet-spawn skills of pet-scaling pets (`Pet` monster records): the
    /// pet's attack and innate growth skills, level-indexed like any other
    /// skill. Player-scaling pets (`PetPlayerScaling`, e.g. Thermite Mines)
    /// have no separate scaling and resolve to `None`.
    pub pet_spawn: Option<PetSpawn>,
    /// Shapeshift form: the first granted attack skill (`grantedSkills`).
    pub granted_attack: Option<String>,
    /// Modifier's `subSkillName`: the granted skill it modifies (e.g.
    /// werewolf2's bleed/crit stats target the form's claw attack).
    pub sub_skill: Option<String>,
    /// Strings that identify the skill (for search + display).
    pub name_tag: Option<String>,
    /// Clear/AoE metadata: radius, projectile count, chain, pierce,
    /// placement behavior, parsed from the skill's data fields.
    pub clear_meta: ClearMeta,
    /// Button-burden metadata, read from the skill chain records:
    /// top-level (level-1) values of the numeric metadata fields. These are
    /// classification inputs, distinct from the level-indexed stat vectors.
    /// Cooldown in seconds (`skillCooldownTime`).
    pub cooldown_seconds: f32,
    /// Mana cost per use (`skillManaCost`).
    pub mana_cost: f32,
    /// Active window in seconds (`skillActiveDuration`; DoT uptime, buff
    /// duration, shapeshift form duration).
    pub duration_seconds: f32,
    /// Whether the skill is aimed at the ground (`targetingMode = "Point"`),
    /// the placement-cost marker alongside `clear_meta.ground_targeted`.
    pub targeting_mode_point: bool,
    /// Whether any chain record carries enemy-debuff fields (`debufSkill`,
    /// a `SkillBuff_Debuf*` class, RR/damage-reduction/taunt fields, negative
    /// `defensive*` resist values, or DoT damage).
    pub has_debuff_fields: bool,
    /// Whether any chain record carries player-defensive stat fields with
    /// nonzero values (absorption, protection, max resists, life/regen,
    /// block recovery).
    pub has_defensive_fields: bool,
    /// Whether the skill is a cooldown-charge skill (Grenado, Canister
    /// Bomb, Stun Jacks): its own `cooldownCharges` exceeds one, or a
    /// cooldown-charge passive declares it via `skillDependancy` (Ulzuin's
    /// Chosen). Set by `class_trees` once every parsed tree skill is known.
    /// The engine normalizes such skills' per-use energy cost to
    /// base cost / base cooldown at profile load (the 40 = 100 / 2.5
    /// identity of the reference Grenado tooltip).
    pub is_charge_skill: bool,
}

/// A supported direct `petBonusName` payload, indexed by source-skill rank.
/// Its stats remain separate from the source skill's player-side stats.
#[derive(Debug, Clone)]
pub struct PetBonus {
    pub path: String,
    pub level_stats: Vec<Vec<SparseStat>>,
}

/// The button-burden class of a skill: how the player interacts with it.
///
/// This replaces the coarse `is_active_skill` classification. Every class
/// carries a different player cost (setup once vs. re-pressed in a rotation
/// vs. auto-cast). See the `button_class` doc for the exact mapping rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ButtonClass {
    /// Activated once per session and left on (aura, stance, exclusive).
    Toggle,
    /// Held or channeled main attack (default-attack replacer, beam/drain).
    HeldMain,
    /// Regular press-to-cast rotation button (short or no cooldown).
    Rotation,
    /// Infrequent press-to-cast debuff (cooldown >= 6 s, debuff fields).
    Debuff,
    /// Movement skill (leap, charge, blink, spin, wave).
    Movement,
    /// Defensive emergency button (long-cooldown press with defensive stats).
    Reactive,
    /// Temporary transformation with a bounded duration/cooldown window.
    Transformation,
    /// Potion/consumable.
    Potion,
    /// Auto-cast, never pressed (on-hit procs, weapon-pool attacks, WPS).
    Proc,
    /// Never a button: passives, modifier/transmuter nodes, mastery bars.
    NotButton,
}

/// How one typed skill may serve as a configured main action. This describes
/// the action's evaluated path, not mechanic coverage or result confidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainActionRole {
    /// A player-activated skill with a parsed damage payload.
    DirectDamage,
    /// The default attack/replacer path whose damage comes from the weapon.
    DefaultWeaponStream,
    /// A modeled summon. Its contribution remains the separate pet stream.
    Summon,
    /// This record cannot serve as a configured direct-action anchor.
    NonAnchor(MainActionRejection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainActionRejection {
    PassiveOrModifier,
    AutomaticProc,
    CommandOnly,
    NoDamagePayload,
    UnmodeledSummon,
    UninvestedSummon,
}

impl MainActionRejection {
    pub fn message(self) -> &'static str {
        match self {
            Self::PassiveOrModifier => {
                "passives, modifiers, toggles, and forms cannot be selected as main actions"
            }
            Self::AutomaticProc => "automatic procs cannot be selected as main actions",
            Self::CommandOnly => "this command has no modeled player damage action",
            Self::NoDamagePayload => "the loaded skill data has no damage payload for this action",
            Self::UnmodeledSummon => "this summon has no modeled pet contribution",
            Self::UninvestedSummon => "a summon must have at least one effective skill rank",
        }
    }
}

fn is_damage_payload_field(name: &str) -> bool {
    if matches!(name, "weaponDamagePct" | "skillDamagePercentage") {
        return true;
    }
    if matches!(
        name,
        "offensiveElemental" | "offensiveElementalMin" | "offensiveElementalMax"
    ) {
        return true;
    }
    let damage_type = |field: &str| {
        (0..crate::damage::N_TYPES).any(|index| {
            let kind = crate::damage::field_name(index as u8);
            field == kind
                || field.strip_suffix("Min") == Some(kind)
                || field.strip_suffix("Max") == Some(kind)
        })
    };
    name.strip_prefix("offensive").is_some_and(damage_type)
        || name.strip_prefix("offensiveSlow").is_some_and(|field| {
            field
                .strip_suffix("Min")
                .or_else(|| field.strip_suffix("Max"))
                .is_some_and(|kind| {
                    (0..crate::damage::N_TYPES)
                        .any(|index| kind == crate::damage::field_name(index as u8))
                })
        })
}

/// Classify a parsed skill for main-action selection. Keep this independent
/// from [`button_class`] alone: some movement-button skills deal damage, and
/// weapon streams have no flat skill damage to inspect.
pub fn main_action_role(skill: &Skill, vocab: &StatVocab, rank: u8) -> MainActionRole {
    let t = skill.type_name.as_str();
    if t == "Skill_TargetedSpawnPet" || t == "Skill_SpawnPet" {
        return if skill.pet_spawn.is_some() && rank > 0 {
            MainActionRole::Summon
        } else if skill.pet_spawn.is_some() {
            MainActionRole::NonAnchor(MainActionRejection::UninvestedSummon)
        } else {
            MainActionRole::NonAnchor(MainActionRejection::UnmodeledSummon)
        };
    }
    if matches!(
        t,
        "Skill_WeaponPool_BasicAttack"
            | "Skill_WeaponPool_Default"
            | "Skill_WeaponPool_ChargedFinale"
            | "Skill_WeaponPool_ChargedScaling"
    ) {
        return MainActionRole::DefaultWeaponStream;
    }
    if t == "Skill_Move" || t == "Skill_Evade" || t == "Skill_PetAttack" {
        return MainActionRole::NonAnchor(MainActionRejection::CommandOnly);
    }
    match button_class(skill) {
        ButtonClass::NotButton => {
            return MainActionRole::NonAnchor(MainActionRejection::PassiveOrModifier);
        }
        ButtonClass::Toggle | ButtonClass::Transformation => {
            return MainActionRole::NonAnchor(MainActionRejection::PassiveOrModifier);
        }
        ButtonClass::Proc | ButtonClass::Potion => {
            return MainActionRole::NonAnchor(MainActionRejection::AutomaticProc);
        }
        _ => {}
    }
    let has_damage = rank > 0
        && (skill
            .damage_payload_levels
            .get(usize::from(rank - 1).min(skill.damage_payload_levels.len().saturating_sub(1)))
            .copied()
            .unwrap_or(false)
            || skill
                .level_stats
                .get(usize::from(rank - 1).min(skill.level_stats.len().saturating_sub(1)))
                .into_iter()
                .flatten()
                .any(|&(id, value)| {
                    if value == 0.0 {
                        return false;
                    }
                    is_damage_payload_field(vocab.name(id))
                }));
    if has_damage {
        MainActionRole::DirectDamage
    } else {
        MainActionRole::NonAnchor(MainActionRejection::NoDamagePayload)
    }
}

/// Classes the deprecated `--actives` limiter counts. These include toggles,
/// held main skills, rotation, debuff, movement, reactive, and transformation
/// buttons. [`button_class`] assigns each skill to exactly one class.
/// All families recognized by `is_active_skill` contribute to this count,
/// along with timed buffs, charged default-attack replacers, and summons.
pub const LEGACY_ACTIVE_CLASSES: &[ButtonClass] = &[
    ButtonClass::Toggle,
    ButtonClass::HeldMain,
    ButtonClass::Rotation,
    ButtonClass::Debuff,
    ButtonClass::Movement,
    ButtonClass::Reactive,
    ButtonClass::Transformation,
];

impl ButtonClass {
    /// Whether the class is one the deprecated `--actives` range counts.
    pub fn is_legacy_active(self) -> bool {
        LEGACY_ACTIVE_CLASSES.contains(&self)
    }

    /// Whether the skill is a button at all (the player does something with
    /// it beyond setup-free passivity).
    pub fn is_button(self) -> bool {
        !matches!(self, ButtonClass::Proc | ButtonClass::NotButton)
    }

    /// Stable display label for the metrics block.
    pub fn label(self) -> &'static str {
        match self {
            ButtonClass::Toggle => "toggle",
            ButtonClass::HeldMain => "held_main",
            ButtonClass::Rotation => "rotation",
            ButtonClass::Debuff => "debuff",
            ButtonClass::Movement => "movement",
            ButtonClass::Reactive => "reactive",
            ButtonClass::Transformation => "transformation",
            ButtonClass::Potion => "potion",
            ButtonClass::Proc => "proc",
            ButtonClass::NotButton => "not_button",
        }
    }
}

/// A pet-scaling pet's attack chain, parsed from the spawn skill's
/// `spawnObjects` monster record.
#[derive(Debug, Clone)]
pub struct PetSpawn {
    /// The pet's basic attack (its `Skill_AttackWeapon` weapon-pool hit).
    pub attack: Box<Skill>,
    /// The pet's innate growth passive (its per-level % stats).
    pub innate: Option<Box<Skill>>,
    /// The attack's `characterBaseAttackSpeedTag` (governs pet APS).
    pub attack_speed_tag: Option<String>,
    /// The pet monster record's type name (`Pet` = pet-scaling).
    pub pet_type: String,
    /// Tree `SkillSecondary_PetModifier` nodes belonging to THIS pet: their
    /// `petSkillName` target appears on the summon's monster record. An
    /// allocated node's resolved arrays scale the pet's own pool.
    pub modifier_nodes: Vec<String>,
    /// The summon skill's authored pet lifespan
    /// (`spawnObjectsTimeToLive`, seconds). `None` when the field is absent
    /// or zero: every player summon without the field is a permanent pet
    /// (briarthorn, hellhound, raven, skeletons, ...), while every summon
    /// that expires in-game authors the field (thermitemines 18 s,
    /// stormtotem 14 s, mortartrap 24 s, manticore 20 s, ...). No Pet
    /// monster record uses `lifeTime`.
    pub ttl_seconds: Option<f32>,
    /// The pet's base offensive ability growth from its
    /// `characterAttributeEquations` bio record:
    /// `characterOffensiveAbility = "(charLevel*A)+B"` parses to
    /// `(A, B)`, so a pet at level L has base OA `A*L + B`. Every
    /// Pet/PetPlayerScaling bio in the data uses this one linear shape;
    /// any other equation shape resolves to `None` (fail-closed: no crit
    /// term instead of an invented OA).
    pub base_oa: Option<(f32, f32)>,
}

/// How a pet's summon-uptime factor was derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UptimeSource {
    /// No authored lifespan: the summon is permanent and always up.
    Permanent,
    /// Authored lifespan divided by the resummon cadence observed in the
    /// rotation ledger (the stream's achieved cast rate of the summon).
    RotationLedger,
    /// Authored lifespan divided by the documented static default cadence
    /// `max(effective cooldown, cast time)` — used outside rotation mode.
    StaticCadence,
}

impl UptimeSource {
    pub fn label(self) -> &'static str {
        match self {
            UptimeSource::Permanent => "permanent",
            UptimeSource::RotationLedger => "rotation cadence",
            UptimeSource::StaticCadence => "static default cadence",
        }
    }
}

/// Whether a skill is an "active" skill under the DEPRECATED classifier:
/// one the player presses (attack/cast skills, default-attack replacers) or
/// toggles on (buffs/exclusives). Superseded by [`button_class`];
/// kept byte-for-byte so the mapping-table test can pin the deprecated
/// `--actives` semantics to the new classes.
///
/// Passives (`Skill_Passive*`, `Skill_OnHit*`) and modifier nodes
/// (`Skill_*Modifier`, `Skill_*Transmuter`, `SkillSecondary_*`) are not
/// actives. The classifier is type-name based, with one known data quirk:
/// `Skill_BuffRadiusToggled` covers both genuine toggles (Iskandra's
/// Elemental Exchange) and always-on auras (Flame Touched), which the data
/// does not distinguish — such auras count as one active.
pub fn is_active_skill(type_name: &str) -> bool {
    let t = type_name;
    if t.starts_with("Skill_Attack")
        || t == "Skill_TargetedSpawnPet"
        || t == "Skill_DispelMagic"
        || t == "Skill_BuffAttackRadiusDrop"
        || t == "Skill_BuffAttackRadiusToggled"
        || t == "Skill_BuffSelfToggled"
        || t == "Skill_BuffRadiusToggled"
        || t == "Skill_WeaponPool_BasicAttack"
        || t == "Skill_Shapeshift"
    {
        // Inherent weapon passives (e.g. skill_weaponpool entries that are
        // not the basic-attack replacer) are not pressed skills.
        !t.starts_with("Skill_AttackInherent")
    } else {
        false
    }
}

/// Whether a skill is a toggled buff (always-on aura/stance/exclusive).
///
/// The reserve-eligible types are the toggled buff wrappers plus shapeshifts.
/// Note that the data carries the actual reservation on `characterManaLimit-
/// Reserve` regardless of type: e.g. Vindictive Flame and Counterstrike are
/// `Skill_OnHitAttackRadius` yet reserve energy while toggled. The energy
/// model sums reserves from the skill records directly, so this classifier is
/// for actives-style counting and reporting only.
pub fn is_toggle_skill(type_name: &str) -> bool {
    matches!(
        type_name,
        "Skill_BuffSelfToggled"
            | "Skill_BuffRadiusToggled"
            | "Skill_BuffAttackRadiusToggled"
            | "Skill_Shapeshift"
    )
}

/// Button-burden classification of one skill: the player-facing cost
/// class derived from the skill template plus its record fields. The
/// template families decide first; record fields refine within the pressable
/// families (cooldown + debuff/defensive fields). Each skill maps to exactly
/// one class.
///
/// Mapping table (type family -> class -> deciding source):
///
/// | Type family | Class | Deciding source |
/// |---|---|---|
/// | `Skill_Modifier*`, `Skill_Transmuter*`, `SkillSecondary*`, `Skill_Passive` (exact), `Skill_Mastery`, `SkillTree`, `SkillBuff*`, `Skill_Disguise` | NotButton | never pressed (nodes, bars, buff implementations) |
/// | `Skill_OnHit*`, `Skill_PassiveOn*`, `Skill_OnDeath*`, `Skill_WPAttack*`, `Skill_AttackInherent*`, `Skill_RefreshCooldown` | Proc | auto-cast, no button (on-hit procs, weapon-pool attacks, WPS, reset passives) |
/// | `Skill_Potion*`, `Skill_ChargePotion` | Potion | consumable; no class-tree records in the installed data |
/// | `Skill_AttackRadiusLeap`, `Skill_AttackRadiusSpin`, `Skill_AttackWave`, `Skill_AttackPathCharge`, `Skill_AttackWeaponBlink`, `Skill_AttackWeaponCharge`, `Skill_Evade`, `Skill_Move`, `Skill_Kick` | Movement | the game's movement templates (leap/charge/blink/spin/wave; matches melee-movement set) |
/// | `Skill_Shapeshift` + duration & cooldown | Transformation | bounded form: temporary transformation re-pressed when it expires |
/// | `Skill_Shapeshift` without both | Toggle | unbounded form (werewolf/wereraven: toggled once, held indefinitely) |
/// | `Skill_BuffSelfToggled`, `Skill_BuffRadiusToggled`, `Skill_BuffAttackRadiusToggled` | Toggle | set-and-forget auras/stances/exclusives (reserve-eligible wrappers) |
/// | `Skill_DispelMagic`, `Skill_BuffSelfImmobilize` | Reactive | emergency cleanse / Blade Barrier |
/// | `Skill_WeaponPool_BasicAttack`, `Skill_WeaponPool_Default`, `Skill_WeaponPool_ChargedFinale`, `Skill_WeaponPool_ChargedScaling`, `Skill_AttackSpellBeam`, `Skill_AttackSpellDrain`, `SkillChanneled*`, `Skill_Channeler` | HeldMain | default-attack replacers (including Cadence, Savagery, and Righteous Fervor) and held channels |
/// | pressable families + cooldown >= 15 s + defensive fields | Reactive | emergency cadence with defensive stats (Overguard, Arcaneshield, Mark of Torment, Ascension) |
/// | pressable families + cooldown >= 6 s + debuff fields | Debuff | infrequent debuff (War Cry, Chilling Surge, Bone Chilling Cry) |
/// | `Skill_Attack*` (rest), `Skill_TargetedSpawnPet`, `Skill_SpawnPet`, `Skill_BuffAttackRadiusDrop`, `Skill_BuffSelfDuration`, `Skill_BuffRadius`, `Skill_AttackSpell*` rest, `Skill_AttackWeapon` rest | Rotation | regular press-to-cast buttons, including timed self-buffs and pet summons |
///
/// Cooldown and payload fields refine the pressable families into Reactive,
/// Debuff, and Rotation. The deprecated `--actives` limiter sums
/// `LEGACY_ACTIVE_CLASSES`, including all families recognized by
/// `is_active_skill` and the timed-buff, charged-replacer, and summon families.
pub fn button_class(skill: &Skill) -> ButtonClass {
    let t = skill.type_name.as_str();
    if t.contains("Modifier")
        || t.contains("Transmuter")
        || t.starts_with("SkillSecondary")
        || t.starts_with("Skill_Secondary")
        || t == "Skill_Passive"
        || t == "Skill_Mastery"
        || t == "SkillTree"
        || t.starts_with("SkillBuff")
        || t == "Skill_Disguise"
    {
        return ButtonClass::NotButton;
    }
    if t.starts_with("Skill_OnHit")
        || t.starts_with("Skill_PassiveOn")
        || t.starts_with("Skill_OnDeath")
        || t.starts_with("Skill_WPAttack")
        || t.starts_with("Skill_AttackInherent")
        || t.starts_with("Skill_RefreshCooldown")
    {
        return ButtonClass::Proc;
    }
    if t.starts_with("Skill_Potion") || t.starts_with("Skill_ChargePotion") {
        return ButtonClass::Potion;
    }
    if skill.clear_meta.melee_movement
        || t.starts_with("Skill_AttackPathCharge")
        || t.starts_with("Skill_AttackWeaponBlink")
        || t.starts_with("Skill_AttackWeaponCharge")
        || t.starts_with("Skill_AttackRadiusLeap")
        || t.starts_with("Skill_AttackRadiusSpin")
        || t.starts_with("Skill_AttackWave")
        || t.starts_with("Skill_Evade")
        || t.starts_with("Skill_Move")
        || t.starts_with("Skill_Kick")
    {
        return ButtonClass::Movement;
    }
    if t == "Skill_Shapeshift" {
        if skill.duration_seconds > 0.0 && skill.cooldown_seconds > 0.0 {
            return ButtonClass::Transformation;
        }
        return ButtonClass::Toggle;
    }
    if matches!(
        t,
        "Skill_BuffSelfToggled" | "Skill_BuffRadiusToggled" | "Skill_BuffAttackRadiusToggled"
    ) {
        return ButtonClass::Toggle;
    }
    if t == "Skill_DispelMagic" || t == "Skill_BuffSelfImmobilize" {
        return ButtonClass::Reactive;
    }
    if t == "Skill_WeaponPool_BasicAttack"
        || t == "Skill_WeaponPool_Default"
        || t == "Skill_WeaponPool_ChargedFinale"
        || t == "Skill_WeaponPool_ChargedScaling"
        || t == "Skill_AttackSpellBeam"
        || t == "Skill_AttackSpellDrain"
        || t.starts_with("SkillChanneled")
        || t.starts_with("Skill_Channeler")
    {
        return ButtonClass::HeldMain;
    }
    // Pressable attack, timed-buff, and summon families. Cooldown and payload
    // fields determine whether each button is reactive, a debuff, or rotation.
    if t.starts_with("Skill_Attack")
        || t == "Skill_Targeted"
        || t == "Skill_TargetedSpawnPet"
        || t == "Skill_SpawnPet"
        || t == "Skill_BuffAttackRadiusDrop"
        || t == "Skill_BuffSelfDuration"
        || t == "Skill_BuffRadius"
    {
        if skill.cooldown_seconds >= 15.0 && skill.has_defensive_fields {
            return ButtonClass::Reactive;
        }
        if skill.cooldown_seconds >= 6.0 && skill.has_debuff_fields {
            return ButtonClass::Debuff;
        }
        return ButtonClass::Rotation;
    }
    ButtonClass::NotButton
}

/// The button-burden metrics of a build: per-class counts plus the
/// rate-model-derived estimates. `main` carries the main skill and its
/// evaluator rate (casts per second) when the search/evaluator has computed
/// it; the main button's press interval then uses the model rate instead of
/// the base record cooldown (CDR/cast-speed aware; still approximate until
/// rotation scheduler).
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonMetrics {
    /// Regular press-to-cast rotation buttons (`Rotation` class).
    pub rotation_buttons: u16,
    /// Setup toggles (`Toggle` class; ignored after setup).
    pub setup_toggles: u16,
    /// Reactive defensive buttons (`Reactive` class).
    pub reactive_count: u16,
    /// Movement skills (`Movement` class).
    pub movement_count: u16,
    /// Bounded transformations (`Transformation` class).
    pub transformation_count: u16,
    /// Infrequent debuff buttons (`Debuff` class).
    pub debuff_count: u16,
    /// Ground-targeted buttons (placement cost: `clear_meta.ground_targeted`
    /// or `targetingMode = "Point"`).
    pub ground_targeted_count: u16,
    /// Estimated presses per minute: every allocated button-classed skill at
    /// its press interval. Toggles/HeldMain/Potion/Proc/NotButton contribute
    /// zero (set up once or held, never pressed repeatedly).
    pub estimated_apm: f32,
    /// Minimum duration/cooldown ratio over allocated timed buffs (Rotation,
    /// Reactive, and Transformation buttons with a duration); 1.0 when no
    /// timed buff is allocated. The re-press cadence the player must keep.
    pub buff_uptime_min: f32,
    /// Count over `LEGACY_ACTIVE_CLASSES`: the deprecated `--actives` number.
    pub legacy_active_count: u16,
}

impl Default for ButtonMetrics {
    fn default() -> Self {
        Self {
            rotation_buttons: 0,
            setup_toggles: 0,
            reactive_count: 0,
            movement_count: 0,
            transformation_count: 0,
            debuff_count: 0,
            ground_targeted_count: 0,
            estimated_apm: 0.0,
            buff_uptime_min: 1.0,
            legacy_active_count: 0,
        }
    }
}

impl ButtonMetrics {
    /// Total button-bar entries represented by these metrics.
    pub fn total_buttons(&self) -> u32 {
        u32::from(self.rotation_buttons)
            + u32::from(self.setup_toggles)
            + u32::from(self.reactive_count)
            + u32::from(self.movement_count)
            + u32::from(self.transformation_count)
            + u32::from(self.debuff_count)
    }

    /// Metrics from a legacy `--actives` count alone (constraint tests).
    pub fn from_legacy_count(count: u16) -> Self {
        Self {
            legacy_active_count: count,
            ..Self::default()
        }
    }

    /// Combine this build's tree metrics with a second block (granted
    /// skills): counts and APM add, the buff-uptime floor is the minimum.
    pub fn merged_with(&self, other: &ButtonMetrics) -> ButtonMetrics {
        ButtonMetrics {
            rotation_buttons: self.rotation_buttons + other.rotation_buttons,
            setup_toggles: self.setup_toggles + other.setup_toggles,
            reactive_count: self.reactive_count + other.reactive_count,
            movement_count: self.movement_count + other.movement_count,
            transformation_count: self.transformation_count + other.transformation_count,
            debuff_count: self.debuff_count + other.debuff_count,
            ground_targeted_count: self.ground_targeted_count + other.ground_targeted_count,
            estimated_apm: self.estimated_apm + other.estimated_apm,
            buff_uptime_min: self.buff_uptime_min.min(other.buff_uptime_min),
            legacy_active_count: self.legacy_active_count + other.legacy_active_count,
        }
    }
}

/// Press interval in seconds for one button-classed skill, from its record
/// fields (approximate until base cooldown, not post-CDR; a
/// no-cooldown skill presses at its cast-animation rate). `None` for skills
/// that are never re-pressed.
fn press_interval(skill: &Skill) -> Option<f32> {
    let interval = match button_class(skill) {
        ButtonClass::Rotation | ButtonClass::Debuff | ButtonClass::Reactive => {
            skill.cooldown_seconds.max(skill.cast_time_seconds)
        }
        ButtonClass::Movement => {
            if skill.cooldown_seconds > 0.0 || skill.cast_time_seconds > 0.0 {
                skill.cooldown_seconds.max(skill.cast_time_seconds)
            } else {
                return None; // held movement channel (Eye of Reckoning)
            }
        }
        ButtonClass::Transformation => skill
            .duration_seconds
            .max(skill.cooldown_seconds)
            .max(skill.cast_time_seconds),
        _ => return None,
    };
    Some(if interval > 0.0 { interval } else { 1.0 })
}

/// Whether a skill record is a pressed timed self-buff: the
/// `Skill_BuffSelfDuration` template every existing special case
/// (button classing, grant reports, rotation castables) keys on. Toggled
/// buffs (`Skill_BuffSelfToggled`, ...) are genuinely always-on and are not
/// timed; shapeshift forms (`Skill_Shapeshift`) carry a duration but fold
/// through `fold_form_stats` instead.
pub fn is_timed_self_buff(type_name: &str) -> bool {
    type_name == "Skill_BuffSelfDuration"
}

/// The expected duty cycle of a pressed timed self-buff under perfect play:
/// each cycle is one cast animation plus the buff's
/// cooldown, and the buff stays up for its authored window, so the steady-
/// state uptime is `min(1, duration / (cooldown + cast_time))`.
///
/// Documented default assumption: authored record values, no cooldown- or
/// cast-speed reduction applied. Real builds invest CDR/cast speed, so the
/// formula understates uptime, so it does not overstate the result. An
/// interval of zero (no cooldown, instant recast) means
/// the buff can be re-pressed the moment it expires: always-on, uptime 1.
///
/// The rotation scheduler realizes exactly this duty cycle deterministically
/// (it re-presses when the window expires and the skill becomes ready), so
/// static mode and rotation mode weight with the same factor.
pub fn timed_buff_uptime(skill: &Skill) -> f32 {
    let interval = skill.cooldown_seconds + skill.cast_time_seconds;
    if interval <= 0.0 {
        1.0
    } else {
        (skill.duration_seconds / interval).min(1.0)
    }
}

/// Compute the button-burden metrics of a build over its two class trees.
pub fn count_button_metrics(
    build: &crate::build_spec::Build,
    trees: &[ClassTree],
    main: Option<(&Skill, f32)>,
) -> ButtonMetrics {
    let allocated: Vec<&Skill> = trees
        .iter()
        .flat_map(|t| &t.skills)
        .filter(|s| build.skills.points.get(&s.path).copied().unwrap_or(0) > 0)
        .collect();
    count_button_metrics_for(&allocated, main)
}

/// The button-burden block of a fixed skill list (allocated tree skills or
/// item-granted skills, which have no allocatable points).
pub fn count_button_metrics_for(skills: &[&Skill], main: Option<(&Skill, f32)>) -> ButtonMetrics {
    let mut rotation_buttons = 0u16;
    let mut setup_toggles = 0u16;
    let mut reactive_count = 0u16;
    let mut movement_count = 0u16;
    let mut transformation_count = 0u16;
    let mut debuff_count = 0u16;
    let mut ground_targeted_count = 0u16;
    let mut legacy_active_count = 0u16;
    let mut apm = 0.0f32;
    let mut buff_uptime_min = 1.0f32;
    for skill in skills.iter().copied() {
        let class = button_class(skill);
        let ground = skill.clear_meta.ground_targeted || skill.targeting_mode_point;
        match class {
            ButtonClass::Toggle => setup_toggles += 1,
            ButtonClass::HeldMain => {}
            ButtonClass::Rotation => rotation_buttons += 1,
            ButtonClass::Debuff => debuff_count += 1,
            ButtonClass::Movement => movement_count += 1,
            ButtonClass::Reactive => reactive_count += 1,
            ButtonClass::Transformation => transformation_count += 1,
            ButtonClass::Potion | ButtonClass::Proc | ButtonClass::NotButton => {}
        }
        if class.is_button() && ground {
            ground_targeted_count += 1;
        }
        if class.is_legacy_active() {
            legacy_active_count += 1;
        }
        let base_interval = press_interval(skill);
        let interval = match (base_interval, main) {
            (Some(_), Some((m, rate))) if m.path == skill.path && rate > 0.0 => Some(1.0 / rate),
            (i, _) => i,
        };
        if let Some(interval) = interval {
            apm += 60.0 / interval;
        }
        if skill.duration_seconds > 0.0
            && matches!(
                class,
                ButtonClass::Rotation | ButtonClass::Reactive | ButtonClass::Transformation
            )
        {
            let uptime = (skill.duration_seconds / skill.cooldown_seconds.max(1e-3)).min(1.0);
            buff_uptime_min = buff_uptime_min.min(uptime);
        }
    }
    ButtonMetrics {
        rotation_buttons,
        setup_toggles,
        reactive_count,
        movement_count,
        transformation_count,
        debuff_count,
        ground_targeted_count,
        estimated_apm: apm,
        buff_uptime_min,
        legacy_active_count,
    }
}

/// Number of allocated active skills for a build, under the deprecated
/// `--actives` semantics: the sum over `LEGACY_ACTIVE_CLASSES`.
pub fn count_active_skills(build: &crate::build_spec::Build, trees: &[ClassTree]) -> u16 {
    count_button_metrics(build, trees, None).legacy_active_count
}

#[derive(Debug, Clone)]
pub struct ClassTree {
    pub id: u8,
    pub name: String,
    pub mastery: Skill,
    pub skills: Vec<Skill>,
}

fn float_of(rec: &Record, name: &str) -> f32 {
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

/// True when the record carries flat offensive stats: a field named
/// `offensive*Min/Max` or `retaliation*Min/Max` with a non-zero value.
/// Displayable passives with flats are the pet's innate attack; displayable
/// passives without them are the pet's innate growth (percent) passive.
fn record_has_offensive_flats(rec: &Record) -> bool {
    rec.fields.iter().any(|f| {
        (f.name.starts_with("offensive") || f.name.starts_with("retaliation"))
            && (f.name.ends_with("Min") || f.name.ends_with("Max"))
            && f.values.iter().any(|v| match v {
                FieldValue::Float(x) => *x != 0.0,
                FieldValue::UInt(u) => *u != 0,
                FieldValue::Str(_) => false,
            })
    })
}

pub fn string_values<'a>(rec: &'a Record, name: &'a str) -> Vec<&'a str> {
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

/// Every numeric value of a field (Float or UInt), e.g. the
/// `spawnObjectsTimeToLive` lifespan array.
fn float_values(rec: &Record, name: &str) -> Vec<f32> {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| {
            f.values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a `characterAttributeEquations` growth equation of the exact linear
/// shape the data authors for every pet: `(charLevel*A)+B` (whitespace and a
/// leading `+` on B tolerated). Anything else is `None` so callers fail
/// closed instead of inventing an OA.
fn parse_char_level_equation(eq: &str) -> Option<(f32, f32)> {
    let eq = eq.replace(' ', "");
    let rest = eq.strip_prefix("(charLevel*")?;
    let close = rest.find(')')?;
    let slope: f32 = rest[..close].parse().ok()?;
    let tail = &rest[close + 1..];
    let intercept: f32 = tail.strip_prefix('+').unwrap_or(tail).parse().ok()?;
    Some((slope, intercept))
}

/// Damage-type names used by the defensive/debuff field scans (the same
/// type names `damage::field_name` produces, without a dependency on the
/// damage module).
const TYPE_SUFFIXES: &[&str] = &[
    "Physical",
    "Pierce",
    "Fire",
    "Cold",
    "Lightning",
    "Poison",
    "Life",
    "Bleeding",
    "Aether",
    "Chaos",
];

/// Button-burden classification metadata, scanned from the skill's
/// record chain. All numeric checks require a nonzero value: the data pads
/// skill records with dummy zero arrays, so field presence alone is
/// meaningless. The scanned fields are listed in `gd-data::coverage`
/// `CONSUMED_METADATA`/prefixes so the field audit tracks them.
struct ButtonMetadata {
    cooldown_seconds: f32,
    mana_cost: f32,
    duration_seconds: f32,
    targeting_mode_point: bool,
    has_debuff_fields: bool,
    has_defensive_fields: bool,
}

fn button_metadata(chain: &[&Record]) -> ButtonMetadata {
    let max_field = |name: &str| {
        chain
            .iter()
            .filter_map(|r| {
                r.fields.iter().find(|f| f.name == name).and_then(|f| {
                    f.values
                        .iter()
                        .filter_map(|v| match v {
                            FieldValue::Float(x) => Some(*x),
                            FieldValue::UInt(u) => Some(*u as f32),
                            _ => None,
                        })
                        .max_by(|a, b| a.total_cmp(b))
                })
            })
            .fold(0.0, f32::max)
    };
    let any_field_nonzero = |pred: &dyn Fn(&str) -> bool| {
        chain.iter().any(|r| {
            r.fields.iter().any(|f| {
                pred(&f.name)
                    && f.values.iter().any(|v| match v {
                        FieldValue::Float(x) => *x != 0.0,
                        FieldValue::UInt(u) => *u != 0,
                        FieldValue::Str(_) => false,
                    })
            })
        })
    };
    let defensive_max_resist = |name: &str| {
        name == "defensiveAllMaxResist"
            || TYPE_SUFFIXES
                .iter()
                .any(|t| name == format!("defensive{t}MaxResist"))
    };
    let defensive_flat = |name: &str| {
        TYPE_SUFFIXES
            .iter()
            .any(|t| name == format!("defensive{t}"))
    };
    let debuff_field = |name: &str| {
        name == "debufSkill"
            || name == "offensiveTauntMin"
            || name == "offensiveTauntMax"
            || name.starts_with("offensiveSlow")
            || name.contains("ReductionPercent")
            || name.contains("ResistanceReduction")
            || (defensive_flat(name) && negative_in_chain(chain, name))
    };
    let defensive_field = |name: &str| {
        name == "damageAbsorption"
            || name == "damageAbsorptionPercent"
            || name == "defensiveAbsorption"
            || name == "defensiveAbsorptionModifier"
            || name == "defensiveProtection"
            || name == "defensiveProtectionModifier"
            || name == "characterLife"
            || name == "characterLifeModifier"
            || name == "characterLifeRegen"
            || name == "characterLifeRegenModifier"
            || name == "defensiveBlockAmountModifier"
            || name == "characterDefensiveBlockRecoveryReduction"
            || defensive_max_resist(name)
    };
    ButtonMetadata {
        cooldown_seconds: max_field("skillCooldownTime"),
        mana_cost: max_field("skillManaCost"),
        duration_seconds: max_field("skillActiveDuration"),
        targeting_mode_point: chain.iter().any(|r| {
            r.fields.iter().any(|f| {
                f.name == "targetingMode"
                    && f.values
                        .iter()
                        .any(|v| matches!(v, FieldValue::Str(s) if s == "Point"))
            })
        }),
        has_debuff_fields: any_field_nonzero(&debuff_field)
            || chain.iter().any(|r| {
                r.fields.iter().any(|f| {
                    f.name == "Class"
                        && f.values.iter().any(|v| match v {
                            FieldValue::Str(s) => s.starts_with("SkillBuff_Debuf"),
                            _ => false,
                        })
                })
            }),
        has_defensive_fields: any_field_nonzero(&defensive_field),
    }
}

/// Whether any record in the chain carries a negative value for the named
/// numeric field (a negative `defensive*` value is an enemy debuff, e.g.
/// Olexra's -fire-resist; positive values are player resists).
fn negative_in_chain(chain: &[&Record], name: &str) -> bool {
    chain.iter().any(|r| {
        r.fields.iter().any(|f| {
            f.name == name
                && f.values.iter().any(|v| match v {
                    FieldValue::Float(x) => *x < 0.0,
                    FieldValue::UInt(_) => false,
                    FieldValue::Str(_) => false,
                })
        })
    })
}

fn numeric_arrays(rec: &Record) -> Vec<(&str, Vec<f32>)> {
    rec.fields
        .iter()
        .filter_map(|f| {
            if NON_STAT_FIELDS.contains(&f.name.as_str()) {
                return None;
            }
            let values: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            (!values.is_empty()).then_some((f.name.as_str(), values))
        })
        .collect()
}

fn pet_bonus_payloads(
    chain: &[&Record],
    ultimate: u8,
    store: &Store,
    vocab: &mut StatVocab,
) -> Vec<PetBonus> {
    const PET_BONUS_TEMPLATE: &str = "database/templates/petbonus.tpl";
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for path in chain
        .iter()
        .flat_map(|record| string_values(record, "petBonusName"))
    {
        if !seen.insert(path) {
            continue;
        }
        let Some(record) = store.get(path) else {
            continue;
        };
        if !string_values(record, "templateName").contains(&PET_BONUS_TEMPLATE) {
            continue;
        }
        let arrays = numeric_arrays(record);
        let buckets = arrays
            .iter()
            .map(|(_, values)| values.len())
            .max()
            .unwrap_or(0)
            .max(usize::from(ultimate))
            .max(1);
        let mut by_level: Vec<HashMap<u16, f32>> = vec![HashMap::new(); buckets];
        for (name, values) in arrays {
            let index = vocab.intern(name);
            if values.len() == 1 {
                if values[0] != 0.0 {
                    for level in &mut by_level {
                        *level.entry(index).or_default() += values[0];
                    }
                }
            } else {
                for (rank, value) in values.into_iter().enumerate() {
                    if value != 0.0 {
                        *by_level[rank].entry(index).or_default() += value;
                    }
                }
            }
        }
        out.push(PetBonus {
            path: path.to_string(),
            level_stats: by_level
                .into_iter()
                .map(|level| {
                    let mut stats: Vec<SparseStat> = level.into_iter().collect();
                    stats.sort_unstable_by_key(|&(index, _)| index);
                    stats
                })
                .collect(),
        });
    }
    out
}

/// Parse one skill record into a level-indexed stat vector table.
pub fn parse_skill(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Skill {
    let type_name = rec.type_name.clone();
    // Several class-tree entries are only activation/toggle wrappers. Their
    // allocatable metadata and level arrays live on the record reached through
    // `buffSkillName` (Blast Shield and Iskandra's Elemental Exchange are
    // representative examples). Keep the tree record as the public identity,
    // but parse the terminal buff record as its implementation.
    let mut implementation = rec;
    let mut chain = vec![rec];
    let mut seen = std::collections::HashSet::from([rec.path.as_str()]);
    while let Some(target) = string_values(implementation, "buffSkillName").first()
        && seen.insert(target)
        && let Some(next) = store.get(target)
    {
        implementation = next;
        chain.push(next);
    }
    // `SkillSecondary_PetModifier` tree nodes are pure link records: the
    // allocatable stat arrays live on the pet-side skill the node modifies
    // (`petSkillName`, e.g. summon_hellhound2_petmodifier ->
    // petskill_hellhound_fireclaw). Resolve that
    // record as the implementation exactly like the buff wrappers above;
    // the node's own type name stays the public identity so audit
    // classification is unchanged. The petSkillName link itself is kept in
    // `links`: the pet model matches nodes to summons through it.
    if implementation.type_name == "SkillSecondary_PetModifier"
        && let Some(target) = string_values(implementation, "petSkillName").first()
        && seen.insert(target)
        && let Some(next) = store.get(target)
    {
        implementation = next;
        chain.push(next);
    }

    let metadata = |name| {
        chain
            .iter()
            .map(|record| float_of(record, name))
            .find(|value| *value != 0.0)
            .unwrap_or(0.0)
    };
    let string_metadata = |name| {
        chain
            .iter()
            .find_map(|record| {
                string_values(record, name)
                    .into_iter()
                    .find(|value| !value.is_empty())
            })
            .map(str::to_string)
    };
    // Minimum time between consecutive casts: the authored charge time when
    // the skill charges (Cadence/Savagery/Righteous Fervor), otherwise the
    // named cast animation's duration, otherwise the default spell-cast
    // animation. Instant-cast skills have no cast time.
    let default_anim_duration = store
        .anim_durations
        .get(crate::animations::DEFAULT_CAST_ANIM)
        .copied()
        .unwrap_or(0.0);
    let cast_time_seconds = if metadata("instantCast") != 0.0 {
        0.0
    } else if metadata("skillChargeTime") > 0.0 {
        metadata("skillChargeTime")
    } else {
        let named = string_metadata("skillSpecialAnimationName")
            .and_then(|name| store.anim_durations.get(&name).copied());
        named
            .or_else(|| {
                store
                    .anim_durations
                    .get(crate::animations::DEFAULT_CAST_ANIM)
                    .copied()
            })
            .unwrap_or(0.0)
    };
    let cast_time_default = if metadata("instantCast") != 0.0 || metadata("skillChargeTime") > 0.0 {
        0.0
    } else {
        default_anim_duration
    };
    let tier = metadata("skillTier") as u8;
    let mastery_req = metadata("skillMasteryLevelRequired") as u8;
    let max_level = metadata("skillMaxLevel") as u8;
    let ultimate = metadata("skillUltimateLevel") as u8;
    let name_tag = chain.iter().find_map(|record| {
        string_values(record, "skillDisplayName")
            .into_iter()
            .next()
            .map(str::to_string)
    });
    let name = name_tag
        .as_ref()
        .and_then(|t| store.display_name(t))
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            rec.path
                .rsplit('/')
                .next()
                .unwrap_or(&rec.path)
                .trim_end_matches(".dbr")
                .to_string()
        });

    let mut links = Vec::new();
    for record in &chain {
        for f in &record.fields {
            // This link has been incorporated into the parsed skill. Retaining
            // it would make the evaluator fold the same buff a second time.
            if f.name == "buffSkillName" {
                continue;
            }
            for v in &f.values {
                if let FieldValue::Str(s) = v
                    && s.ends_with(".dbr")
                    && !s.starts_with("records/fx/")
                    && !s.starts_with("records/sounds/")
                    && !s.starts_with("ui/")
                    && !links.contains(&(f.name.clone(), s.clone()))
                {
                    links.push((f.name.clone(), s.clone()));
                }
            }
        }
    }

    // Skill damage conversions (transmuter-style, like item conversions).
    let mut conversions = Vec::new();
    for suffix in ["", "2"] {
        let in_field = format!("conversionInType{suffix}");
        let out_field = format!("conversionOutType{suffix}");
        let pct_field = format!("conversionPercentage{suffix}");
        if let Some(in_type) = string_values(implementation, &in_field).first()
            && let Some(out_type) = string_values(implementation, &out_field).first()
            && let Some((i, o)) =
                crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
        {
            let pct = implementation
                .fields
                .iter()
                .find(|f| f.name == pct_field)
                .and_then(|f| {
                    f.values.iter().find_map(|v| match v {
                        FieldValue::Float(x) => Some(*x),
                        FieldValue::UInt(u) => Some(*u as f32),
                        _ => None,
                    })
                })
                .unwrap_or(0.0);
            if pct > 0.0 {
                conversions.push((i, o, pct));
            }
        }
    }

    // Build per-level sparse vectors. Array length is the level axis
    // (arrays are indexed by level); bucket count = longest array.
    let arrays = numeric_arrays(implementation);
    let buckets = arrays
        .iter()
        .map(|(_, v)| v.len())
        .max()
        .unwrap_or(ultimate as usize)
        .max(1);
    let mut by_level: Vec<HashMap<u16, f32>> = vec![HashMap::new(); buckets];
    for (name, values) in &arrays {
        let idx = vocab.intern(name);
        // Single-entry arrays are level-independent constants (e.g.
        // skillCooldownTime = [2.5] applies at every level).
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    *slot.entry(idx).or_default() += v;
                }
            } else {
                *by_level[i].entry(idx).or_default() += v;
            }
        }
    }
    let level_stats: Vec<Vec<SparseStat>> = by_level
        .into_iter()
        .map(|m| {
            let mut v: Vec<SparseStat> = m.into_iter().collect();
            v.sort_unstable_by_key(|&(i, _)| i);
            v
        })
        .collect();
    let pet_bonuses = pet_bonus_payloads(&chain, ultimate, store, vocab);
    let mut damage_payload_levels = vec![
        false;
        buckets.max(
            chain
                .iter()
                .flat_map(|record| &record.fields)
                .filter(|field| { is_damage_payload_field(&field.name) })
                .map(|field| {
                    field
                        .values
                        .iter()
                        .filter(|value| !matches!(value, FieldValue::Str(_)))
                        .count()
                })
                .max()
                .unwrap_or(0),
        )
    ];
    for record in &chain {
        for field in &record.fields {
            let name = field.name.as_str();
            if !is_damage_payload_field(name) {
                continue;
            }
            let values: Vec<f32> = field
                .values
                .iter()
                .filter_map(|value| match value {
                    FieldValue::Float(value) => Some(*value),
                    FieldValue::UInt(value) => Some(*value as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            if values.len() == 1 {
                if values[0] != 0.0 {
                    damage_payload_levels.fill(true);
                }
            } else {
                for (rank, value) in values
                    .into_iter()
                    .enumerate()
                    .take(damage_payload_levels.len())
                {
                    if value != 0.0 {
                        damage_payload_levels[rank] = true;
                    }
                }
            }
        }
    }
    let btn = button_metadata(&chain);

    Skill {
        path: rec.path.clone(),
        type_name,
        name,
        tier,
        mastery_req,
        max_level,
        ultimate,
        links,
        modifiers: vec![],
        conversions,
        level_stats,
        pet_bonuses,
        damage_payload_levels,
        pet_debuff: pet_debuff_stats(rec, store, vocab),
        exclusive: metadata("exclusiveSkill") != 0.0,
        rr_freezebound: string_values(implementation, "Class")
            .iter()
            .any(|c| c == &"SkillBuff_DebufFreeze"),
        cast_time_seconds,
        cast_time_default,
        charge_level: metadata("skillChargeLevel") as u8,
        pet_spawn: pet_spawn_chain(rec, store, vocab),
        granted_attack: string_values(implementation, "grantedSkills")
            .into_iter()
            .find(|s| s.ends_with(".dbr"))
            .map(str::to_string),
        sub_skill: string_values(implementation, "subSkillName")
            .into_iter()
            .next()
            .map(str::to_string),
        name_tag,
        clear_meta: clear_metadata(&chain),
        cooldown_seconds: btn.cooldown_seconds,
        mana_cost: btn.mana_cost,
        duration_seconds: btn.duration_seconds,
        targeting_mode_point: btn.targeting_mode_point,
        has_debuff_fields: btn.has_debuff_fields,
        has_defensive_fields: btn.has_defensive_fields,
        is_charge_skill: false,
    }
}

/// Clear/AoE metadata from the skill chain: per field, the maximum
/// over the chain records of the top-level (highest-level) array value.
///
/// Field semantics (all data-defined):
/// - `projectileExplosionRadius` / `explosionRadius` / `skillTargetRadius`:
///   the effect radius in meters (sky shard's `dropRadius` is the drop
///   *spread*, not the blast, and is deliberately excluded).
/// - `skillProjectileNumber` / `numProjectiles`: projectiles per cast;
///   `projectileFragmentsLaunchNumberMax`: fragment launches (Panetti's).
/// - `sparkMaxNumber` (chain skills), scaled by `sparkChance`.
/// - `offensivePierceRatioMin`/`Max`: the fraction of the hit that pierces
///   through to the next target.
/// - `skillProjectileTargetGroundOnly`: ground-aimed projectile (placement
///   cost); the `Skill_AttackRadiusLeap`/`Spin`/`Skill_AttackWave` classes
///   are the melee-movement archetypes.
fn clear_metadata(chain: &[&Record]) -> ClearMeta {
    // Max over the chain records of the top-level value of a numeric field.
    let max_field = |name: &str| {
        chain
            .iter()
            .filter_map(|r| {
                r.fields.iter().find(|f| f.name == name).and_then(|f| {
                    let top = f
                        .values
                        .iter()
                        .filter_map(|v| match v {
                            FieldValue::Float(x) => Some(*x),
                            FieldValue::UInt(u) => Some(*u as f32),
                            _ => None,
                        })
                        .fold(f32::NEG_INFINITY, f32::max);
                    top.is_finite().then_some(top)
                })
            })
            .fold(0.0, f32::max)
    };
    let has_class = |wanted: &[&str]| {
        chain.iter().any(|r| {
            r.fields.iter().any(|f| {
                f.name == "Class"
                    && f.values.iter().any(|v| match v {
                        FieldValue::Str(s) => wanted.contains(&s.as_str()),
                        _ => false,
                    })
            })
        })
    };
    let radius = max_field("projectileExplosionRadius")
        .max(max_field("explosionRadius"))
        .max(max_field("skillTargetRadius"));
    let projectiles = max_field("skillProjectileNumber")
        .max(max_field("numProjectiles"))
        .max(max_field("projectileFragmentsLaunchNumberMax"));
    let chain_targets = max_field("sparkMaxNumber") * (max_field("sparkChance") / 100.0);
    let pierce_min = max_field("offensivePierceRatioMin");
    let pierce_max = max_field("offensivePierceRatioMax");
    let pierce_ratio = if pierce_max > 0.0 {
        (pierce_min + pierce_max) / 2.0
    } else {
        0.0
    };
    ClearMeta {
        radius,
        projectiles,
        chain_targets,
        pierce_ratio: pierce_ratio.clamp(0.0, 1.0),
        ground_targeted: max_field("skillProjectileTargetGroundOnly") > 0.0,
        melee_movement: has_class(&[
            "Skill_AttackRadiusLeap",
            "Skill_AttackRadiusSpin",
            "Skill_AttackWave",
        ]),
    }
}

/// For `Skill_SpawnPet` and `Skill_TargetedSpawnPet`: resolve the pet-scaling
/// pet's attack chain from the per-level `spawnObjects` monster records
/// (level 1's record is the canonical chain). The pet's basic attack is its
/// innate attack: the `Skill_Passive` with `isPetDisplayable` that carries
/// the flat offensive stats (`offensive*Min/Max`, `retaliation*Min/Max`), as
/// the in-game summon tooltip shows (Briarthorn's "Thorned Claws" =
/// petskill_thornedhorror_innate1, not its weapon-pool
/// petskill_thornedhorror_slash01, which is the "Ground Slam" special). The
/// weapon-pool `Skill_AttackWeapon` is used only as a fallback for pets
/// without an innate attack (e.g. item pets). The `Skill_Passive` with
/// `isPetDisplayable` and no flat offensive stats is the innate growth
/// passive, level-indexed by pet level. Player-scaling pets
/// (`PetPlayerScaling`, e.g. Thermite Mines) scale with the player's own
/// stats and resolve to `None` here.
///
/// Player summons (Briarthorn, Raven, Manticore, totems) use
/// `Skill_TargetedSpawnPet` as well as `Skill_SpawnPet`; both types
/// carry one `spawnObjects` entry per pet level. The per-level Pet records of
/// every Pet-type spawn are link-identical in the current data (verified
/// across all 15 Pet-type targeted spawns; only nonplayer Monster-type
/// spawns, which resolve to `None` here, diverge), so the level-1 record is
/// canonical exactly as for `Skill_SpawnPet`.
fn pet_spawn_chain(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Option<PetSpawn> {
    // The SpawnPet families share the same spawnObjects mechanics: one
    // monster record per pet rank. `Skill_SpawnPet`/`Skill_TargetedSpawnPet`
    // summon a pet as the skill's whole effect; the `Skill_Attack*SpawnPet`
    // templates (e.g. Reap Spirit) deal their own attack AND spawn a pet
    // with the identical monster-record shape.
    let is_spawn = rec.type_name == "Skill_SpawnPet"
        || rec.type_name == "Skill_TargetedSpawnPet"
        || (rec.type_name.starts_with("Skill_Attack") && rec.type_name.ends_with("SpawnPet"));
    if !is_spawn {
        return None;
    }
    let monster_path = string_values(rec, "spawnObjects").into_iter().next()?;
    let monster = store.get(monster_path)?;
    let pet_type = monster.type_name.clone();
    if pet_type != "Pet" {
        return None;
    }
    // Authored lifespan: constant across ranks in every player summon
    // (single-value field); read the largest authored value.
    let ttl_seconds = float_values(rec, "spawnObjectsTimeToLive")
        .into_iter()
        .fold(None::<f32>, |acc, v| Some(acc.map_or(v, |acc| acc.max(v))))
        .filter(|&ttl| ttl > 0.0);
    // Pet base OA growth from the bio equation record (fail-closed).
    let base_oa = string_values(monster, "characterAttributeEquations")
        .into_iter()
        .next()
        .and_then(|bio_path| store.get(bio_path))
        .and_then(|bio| {
            string_values(bio, "characterOffensiveAbility")
                .into_iter()
                .next()
        })
        .and_then(parse_char_level_equation);
    let mut attack = None;
    let mut innate = None;
    let mut attack_rec_tag = None;
    for (_, path) in monster
        .fields
        .iter()
        .filter_map(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) if s.ends_with(".dbr") => Some((f.name.as_str(), s)),
                _ => None,
            })
        })
        .filter(|(field, _)| field.starts_with("skillName"))
    {
        let Some(skill_rec) = store.get(path) else {
            continue;
        };
        let is_displayable_passive = skill_rec.type_name == "Skill_Passive"
            && float_of(skill_rec, "isPetDisplayable") != 0.0;
        if is_displayable_passive && record_has_offensive_flats(skill_rec) {
            if attack.is_none() {
                attack_rec_tag = string_values(skill_rec, "characterBaseAttackSpeedTag")
                    .into_iter()
                    .next()
                    .map(str::to_string);
                attack = Some(Box::new(parse_skill(skill_rec, store, vocab)));
            }
        } else if is_displayable_passive && innate.is_none() {
            innate = Some(Box::new(parse_skill(skill_rec, store, vocab)));
        } else if skill_rec.type_name == "Skill_AttackWeapon" && attack.is_none() {
            attack_rec_tag = string_values(skill_rec, "characterBaseAttackSpeedTag")
                .into_iter()
                .next()
                .map(str::to_string);
            attack = Some(Box::new(parse_skill(skill_rec, store, vocab)));
        }
    }
    let attack = attack?;
    let attack_speed_tag = attack_rec_tag;
    Some(PetSpawn {
        attack,
        innate,
        attack_speed_tag,
        pet_type,
        modifier_nodes: Vec::new(),
        ttl_seconds,
        base_oa,
    })
}

/// For Skill_TargetedSpawnPet: resolve the pet's attack debuff chain
/// (spawnObjects[0] -> Monster.buffSelfSkillName -> buffSkillName) and
/// extract its defensive*Resistance arrays, indexed by pet-skill level.
fn pet_debuff_stats(
    rec: &Record,
    store: &Store,
    vocab: &mut StatVocab,
) -> Option<Vec<Vec<SparseStat>>> {
    if rec.type_name != "Skill_TargetedSpawnPet" {
        return None;
    }
    let chain: [&[&str]; 2] = [
        &["spawnObjects"],
        &["initialSkillName", "buffSelfSkillName", "attackSkillName"],
    ];
    let mut cur = rec.path.clone();
    for fields in chain {
        let node = store.get(&cur)?;
        let mut found = None;
        for field in fields {
            if let Some(v) = node.fields.iter().find(|f| f.name == *field).and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            }) {
                found = Some(v);
                break;
            }
        }
        cur = found?;
    }
    // Walk buffSkillName links until the final buff/debuff record.
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(cur.clone()) {
            return None;
        }
        let node = store.get(&cur)?;
        let Some(next_path) = node
            .fields
            .iter()
            .find(|f| f.name == "buffSkillName")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            })
        else {
            break;
        };
        cur = next_path;
    }
    let debuff = store.get(&cur)?;
    // Dedicated synthetic slots so the (positive) player resists on the same
    // fields never mask the (negative) enemy debuff in the shared base.
    let mut arrays: Vec<(u16, Vec<f32>)> = Vec::new();
    for (field, slot) in [
        ("defensiveElementalResistance", "__petRrElemental"),
        ("defensiveAllResistance", "__petRrAll"),
    ] {
        if let Some(f) = debuff.fields.iter().find(|f| f.name == field) {
            let vals: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    _ => None,
                })
                .collect();
            if !vals.is_empty() {
                arrays.push((vocab.intern(slot), vals));
            }
        }
    }
    if arrays.is_empty() {
        return None;
    }
    let buckets = arrays.iter().map(|(_, v)| v.len()).max().unwrap_or(1);
    let mut by_level: Vec<Vec<SparseStat>> = vec![Vec::new(); buckets];
    for (idx, values) in &arrays {
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    slot.push((*idx, *v));
                }
            } else {
                by_level[i].push((*idx, *v));
            }
        }
    }
    Some(by_level)
}

/// Parse all 10 class trees.
/// Secondary attack-rider templates that deal their own payload once per
/// parent activation. These attach to their main skill like tree modifiers
/// and evaluate inside the parent's per-activation hit. Matched by exact type
/// name: `SkillSecondary_AttackRadius`
/// must not prefix-shadow `SkillSecondary_AttackRadiusLightning`, which is
/// nonplayer-only. The `SkillSecondary_*` templates with a different engine
/// cadence — projectile drops/orbits/tethers on authored repeat timers,
/// fork-lightning and on-kill radius triggers, buff-carrying secondaries —
/// deliberately do not attach: folding them once per activation would
/// misstate their damage, so they stay parsed-but-unevaluated.
pub const SECONDARY_RIDERS: &[&str] = &[
    "SkillSecondary_AttackRadius",
    "SkillSecondary_ChainLightning",
    "SkillSecondary_AttackProjectileAreaEffect",
    "SkillSecondary_AttackProjectileRing",
];

/// Whether a parsed skill's template is a secondary attack rider.
pub fn is_secondary_rider(type_name: &str) -> bool {
    SECONDARY_RIDERS.contains(&type_name)
}

/// Candidate parent stems for a secondary rider file path: the plain stem,
/// then the stem with a trailing `_mod<digits>` segment stripped
/// (`shadowstrike_mod2` -> `shadowstrike_mod`, `shadowstrike`).
fn secondary_stems(path: &str, stem: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut stems = vec![stem(path)];
    let file = path.rsplit('/').next().unwrap_or(path);
    let file = file.strip_suffix(".dbr").unwrap_or(file);
    if let Some(pos) = file.rfind("_mod")
        && pos > 0
        && file[pos + "_mod".len()..]
            .chars()
            .all(|c| c.is_ascii_digit())
    {
        stems.push(stem(&file[..pos]));
    }
    stems
}

pub fn class_trees(store: &Store, vocab: &mut StatVocab) -> Vec<ClassTree> {
    let mut trees = Vec::new();
    for id in 1..=10 {
        let tree_path = format!("records/skills/playerclass{id:02}/_classtree_class{id:02}.dbr");
        let training_path =
            format!("records/skills/playerclass{id:02}/_classtraining_class{id:02}.dbr");
        let Some(tree) = store.get(&tree_path) else {
            continue;
        };
        let name = store
            .display_name(&format!("tagSkillClassName{id:02}"))
            .map(|s| s.to_string())
            .or_else(|| {
                store.get(&training_path).and_then(|r| {
                    string_values(r, "FileDescription")
                        .first()
                        .map(|s| s.to_string())
                })
            })
            .unwrap_or_else(|| format!("class{id:02}"));

        let mut skills = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for f in &tree.fields {
            let Some(slot) = f.name.strip_prefix("skillName") else {
                continue;
            };
            if slot.parse::<u32>().is_err() {
                continue;
            }
            let Some(path) = f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            }) else {
                continue;
            };
            if path == tree_path || path == training_path {
                continue;
            }
            // The tree record can list the same record multiple times (the
            // shared passives); fold it once.
            if !seen.insert(path.to_string()) {
                continue;
            }
            let Some(rec) = store.get(path) else { continue };
            skills.push(parse_skill(rec, store, vocab));
        }
        // Modifier/transmuter skills attach to the main skill they share a
        // base name with (e.g. blastshield2 -> blastshield1, grenado2 ->
        // grenado1, blackwater1b -> blackwater1). The tree record's field
        // order is not stable, so the game's own naming convention is the
        // reliable parent link.
        let stem = |path: &str| {
            let file = path.rsplit('/').next().unwrap_or(path);
            let file = file.strip_suffix(".dbr").unwrap_or(file);
            let i = file.rfind(|c: char| c.is_ascii_digit());
            let base = match i {
                Some(i) => &file[..i],
                None => file,
            };
            base.to_string()
        };
        let mut mains: std::collections::HashMap<String, usize> = Default::default();
        for (i, skill) in skills.iter().enumerate() {
            let is_mod =
                skill.type_name.contains("Modifier") || skill.type_name.contains("Transmuter");
            // Secondary riders never parent anything: they are leaves whose
            // own stem must not hijack a main slot from the real skill
            // (flamestrike2 must not become flamestrike1's rival).
            let is_rider = is_secondary_rider(&skill.type_name);
            if !is_mod && !is_rider {
                mains.entry(stem(&skill.path)).or_insert(i);
            }
        }
        for i in 0..skills.len() {
            let is_mod = skills[i].type_name.contains("Modifier")
                || skills[i].type_name.contains("Transmuter");
            if is_mod && let Some(&m) = mains.get(&stem(&skills[i].path)) {
                let path = skills[i].path.clone();
                skills[m].modifiers.push(path);
            }
        }
        // Secondary attack riders:
        // `SkillSecondary_*` templates that deal the node's own payload once
        // per parent activation attach to their main exactly like tree
        // modifiers (Explosive Strike on Fire Strike hits, Torrent on
        // Primal Strike, Nightfall on Shadow Strike, Volcanic Stride along
        // Vire's Might, Fault Line on Leap). Parent resolution prefers the
        // authored `skillDependancy` link (savagestrike2 -> savagestrike1)
        // and falls back to the shared file-stem convention with a trailing
        // `_mod<digits>` segment stripped (shadowstrike_mod2 ->
        // shadowstrike). The evaluator folds an attached rider's pools into
        // the parent's per-activation hit. Templates whose engine cadence
        // is not a per-activation rider (drop/orbiting/tether repeats,
        // fork/on-kill triggers, buff uptimes) deliberately stay unattached.
        for i in 0..skills.len() {
            if !is_secondary_rider(&skills[i].type_name) {
                continue;
            }
            let explicit = skills[i]
                .links
                .iter()
                .find(|(f, _)| f == "skillDependancy")
                .map(|(_, t)| t.clone());
            let parent = explicit
                .and_then(|t| skills.iter().position(|s| s.path == t))
                .or_else(|| {
                    secondary_stems(&skills[i].path, &stem)
                        .iter()
                        .find_map(|st| mains.get(st).copied())
                });
            if let Some(m) = parent {
                let path = skills[i].path.clone();
                if !skills[m].modifiers.contains(&path) {
                    skills[m].modifiers.push(path);
                }
            }
        }
        // Pet-modifier nodes: a
        // SkillSecondary_PetModifier node whose resolved pet-side skill
        // (`petSkillName`) appears on the summon's monster record belongs
        // to that pet. The evaluator folds the allocated node's arrays
        // into the pet's own stat pool.
        for i in 0..skills.len() {
            if skills[i].pet_spawn.is_none() {
                continue;
            }
            let Some(monster) = store
                .get(&skills[i].path)
                .and_then(|rec| string_values(rec, "spawnObjects").into_iter().next())
                .and_then(|path| store.get(path))
            else {
                continue;
            };
            let mut pet_targets: Vec<&str> = Vec::new();
            for f in &monster.fields {
                if !f.name.starts_with("skillName") {
                    continue;
                }
                for v in &f.values {
                    if let FieldValue::Str(s) = v
                        && s.ends_with(".dbr")
                        && !pet_targets.contains(&s.as_str())
                    {
                        pet_targets.push(s.as_str());
                    }
                }
            }
            let mut assigns: Vec<String> = Vec::new();
            for node in &skills {
                let Some(target) = node
                    .links
                    .iter()
                    .find(|(f, _)| f == "petSkillName")
                    .map(|(_, t)| t.as_str())
                else {
                    continue;
                };
                if pet_targets.contains(&target) {
                    assigns.push(node.path.clone());
                }
            }
            if let Some(pet) = skills[i].pet_spawn.as_mut() {
                pet.modifier_nodes = assigns;
            }
        }
        // The mastery bar itself is a skill: it has per-8-level stats and is
        // gated by the class's training record.
        let mastery = store
            .get(&training_path)
            .map(|rec| parse_skill(rec, store, vocab))
            .unwrap_or_else(|| Skill {
                path: training_path,
                type_name: "Skill_Mastery".into(),
                name: name.to_string(),
                tier: 0,
                mastery_req: 0,
                max_level: 50,
                ultimate: 50,
                links: vec![],
                modifiers: vec![],
                conversions: vec![],
                level_stats: vec![vec![]],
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
                clear_meta: ClearMeta::default(),
                cooldown_seconds: 0.0,
                mana_cost: 0.0,
                duration_seconds: 0.0,
                targeting_mode_point: false,
                has_debuff_fields: false,
                has_defensive_fields: false,
                pet_bonuses: vec![],
                damage_payload_levels: vec![],
                is_charge_skill: false,
            });
        trees.push(ClassTree {
            id,
            name,
            mastery,
            skills,
        });
    }
    // Cooldown-charge classification (after every tree is parsed): a skill
    // with its own multi-charge pool, with a charge grant on one of its
    // tree modifiers (Reprisal on Aegis of Menhir), or one a cooldown-charge
    // passive declares via `skillDependancy`, is a charge skill. The engine
    // normalizes such skills' per-use energy cost at profile load.
    let charges_idx = vocab.get("cooldownCharges");
    for tree in &mut trees {
        let carries_charges: Vec<bool> = tree
            .skills
            .iter()
            .map(|s| {
                s.level_stats.iter().any(|lv| {
                    lv.iter()
                        .any(|&(i, v)| v > 0.0 && charges_idx.is_some_and(|idx| i == idx))
                })
            })
            .collect();
        let targets: Vec<Vec<String>> = tree
            .skills
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if carries_charges[i] {
                    s.links
                        .iter()
                        .filter(|(f, _)| f == "skillDependancy")
                        .map(|(_, t)| t.clone())
                        .collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        let own_multi_charge: Vec<bool> = tree
            .skills
            .iter()
            .map(|s| {
                s.level_stats.iter().any(|lv| {
                    lv.iter()
                        .any(|&(i, v)| v > 0.0 && charges_idx.is_some_and(|idx| i == idx))
                })
            })
            .collect();
        // A tree modifier carrying its own charge grant (Reprisal's
        // `cooldownCharges` on Aegis of Menhir) makes the skill a charge
        // skill: every skill has 1 base charge and authored values add,
        // so a skill with any own/modifier charge value stores > 1.
        let modifier_carries: Vec<bool> = tree
            .skills
            .iter()
            .map(|s| {
                s.modifiers.iter().any(|m| {
                    tree.skills
                        .iter()
                        .enumerate()
                        .any(|(j, ms)| ms.path == *m && own_multi_charge[j])
                })
            })
            .collect();
        for (i, s) in tree.skills.iter_mut().enumerate() {
            let declared = targets.iter().any(|list| list.iter().any(|t| t == &s.path));
            s.is_charge_skill = own_multi_charge[i] || declared || modifier_carries[i];
        }
    }
    trees
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::Field;

    fn field(name: &str, values: Vec<FieldValue>) -> Field {
        Field {
            name: name.to_string(),
            values,
        }
    }

    fn record(path: &str, type_name: &str, fields: Vec<Field>) -> Record {
        Record {
            path: path.to_string(),
            type_name: type_name.to_string(),
            fields,
        }
    }

    #[test]
    fn pet_modifier_nodes_resolve_their_pet_skill_implementation() {
        // `SkillSecondary_PetModifier` tree nodes are pure link records;
        // the allocatable stat arrays and tree metadata live on the
        // pet-side skill the node modifies,
        // summon_hellhound2_petmodifier -> petskill_hellhound_fireclaw).
        // The node's own type name stays the public identity.
        let node = record(
            "records/skills/playerclass03/summon_hellhound2_petmodifier.dbr",
            "SkillSecondary_PetModifier",
            vec![field(
                "petSkillName",
                vec![FieldValue::Str(
                    "records/skills/playerclass03/pets/petskill_fireclaw.dbr".to_string(),
                )],
            )],
        );
        let petskill = record(
            "records/skills/playerclass03/pets/petskill_fireclaw.dbr",
            "Skill_AttackWeapon",
            vec![
                field("skillMaxLevel", vec![FieldValue::Float(12.0)]),
                field("skillTier", vec![FieldValue::Float(5.0)]),
                field(
                    "offensiveFireMin",
                    vec![FieldValue::Float(36.0), FieldValue::Float(57.0)],
                ),
            ],
        );
        let store = Store {
            records: HashMap::from([
                (node.path.clone(), node.clone()),
                (petskill.path.clone(), petskill),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let skill = parse_skill(&node, &store, &mut vocab);
        assert_eq!(skill.type_name, "SkillSecondary_PetModifier");
        assert_eq!(skill.max_level, 12);
        assert_eq!(skill.tier, 5);
        let fire = vocab.get("offensiveFireMin").unwrap();
        assert!(
            skill.level_stats[0]
                .iter()
                .any(|&(i, v)| i == fire && v == 36.0)
                && skill.level_stats[1]
                    .iter()
                    .any(|&(i, v)| i == fire && v == 57.0),
            "the pet-side arrays must become the node's level stats: {:?}",
            skill.level_stats
        );
        // The link stays in `links`: the pet model matches modifier nodes
        // to their summon through it.
        assert!(skill.links.iter().any(|(f, _)| f == "petSkillName"));
    }

    #[test]
    fn secondary_riders_attach_to_their_main_skill() {
        // Attachment rules: explicit skillDependancy first
        // (Torrent -> Primal Strike), then the shared file stem (Fault Line
        // -> Leap, Explosive Strike -> Fire Strike), with a trailing
        // `_mod<digits>` segment stripped (Nightfall -> Shadow Strike).
        // Riders never take a main slot themselves: the Fire Strike
        // transmuter must keep attaching to flamestrike1, not to
        // flamestrike2.
        let rec = |path: &str, type_name: &str, fields: Vec<Field>| record(path, type_name, fields);
        let dep =
            |target: &str| field("skillDependancy", vec![FieldValue::Str(target.to_string())]);
        let strf =
            |name: &str, target: &str| field(name, vec![FieldValue::Str(target.to_string())]);
        let tree_rec = record(
            "records/skills/playerclass01/_classtree_class01.dbr",
            "SkillTree",
            vec![
                strf("skillName1", "records/skills/playerclass01/attack1.dbr"),
                strf(
                    "skillName2",
                    "records/skills/playerclass01/savagestrike2.dbr",
                ),
                strf("skillName3", "records/skills/playerclass01/leap1.dbr"),
                strf("skillName4", "records/skills/playerclass01/leap2.dbr"),
                strf(
                    "skillName5",
                    "records/skills/playerclass01/shadowstrike.dbr",
                ),
                strf(
                    "skillName6",
                    "records/skills/playerclass01/shadowstrike_mod2.dbr",
                ),
                strf(
                    "skillName7",
                    "records/skills/playerclass01/flamestrike1.dbr",
                ),
                strf(
                    "skillName8",
                    "records/skills/playerclass01/flamestrike2.dbr",
                ),
                strf(
                    "skillName9",
                    "records/skills/playerclass01/flamestrike2b.dbr",
                ),
            ],
        );
        let mk = |path: &str, type_name: &str| rec(path, type_name, vec![]);
        let mut savage2 = mk(
            "records/skills/playerclass01/savagestrike2.dbr",
            "SkillSecondary_ChainLightning",
        );
        savage2
            .fields
            .push(dep("records/skills/playerclass01/attack1.dbr"));
        let store = Store {
            records: HashMap::from([
                (tree_rec.path.clone(), tree_rec),
                (
                    "records/skills/playerclass01/attack1.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/attack1.dbr",
                        "Skill_AttackProjectile",
                    ),
                ),
                (
                    "records/skills/playerclass01/savagestrike2.dbr".to_string(),
                    savage2,
                ),
                (
                    "records/skills/playerclass01/leap1.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/leap1.dbr",
                        "Skill_AttackRadiusLeap",
                    ),
                ),
                (
                    "records/skills/playerclass01/leap2.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/leap2.dbr",
                        "SkillSecondary_AttackProjectileRing",
                    ),
                ),
                (
                    "records/skills/playerclass01/shadowstrike.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/shadowstrike.dbr",
                        "Skill_AttackWeapon",
                    ),
                ),
                (
                    "records/skills/playerclass01/shadowstrike_mod2.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/shadowstrike_mod2.dbr",
                        "SkillSecondary_AttackRadius",
                    ),
                ),
                (
                    "records/skills/playerclass01/flamestrike1.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/flamestrike1.dbr",
                        "Skill_WeaponPool_BasicAttack",
                    ),
                ),
                (
                    "records/skills/playerclass01/flamestrike2.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/flamestrike2.dbr",
                        "SkillSecondary_AttackRadius",
                    ),
                ),
                (
                    "records/skills/playerclass01/flamestrike2b.dbr".to_string(),
                    mk(
                        "records/skills/playerclass01/flamestrike2b.dbr",
                        "Skill_Transmuter",
                    ),
                ),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let trees = class_trees(&store, &mut vocab);
        assert_eq!(trees.len(), 1);
        let find = |path: &str| -> &Skill {
            trees[0]
                .skills
                .iter()
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path} not parsed"))
        };
        let mods_of = |path: &str| -> Vec<String> { find(path).modifiers.clone() };
        // Explicit dependency wins over the stem.
        assert_eq!(
            mods_of("records/skills/playerclass01/attack1.dbr"),
            vec!["records/skills/playerclass01/savagestrike2.dbr".to_string()]
        );
        // Stem matches.
        assert!(
            mods_of("records/skills/playerclass01/leap1.dbr")
                .contains(&"records/skills/playerclass01/leap2.dbr".to_string())
        );
        // `_mod<digits>` strip.
        assert!(
            mods_of("records/skills/playerclass01/shadowstrike.dbr")
                .contains(&"records/skills/playerclass01/shadowstrike_mod2.dbr".to_string())
        );
        assert!(
            mods_of("records/skills/playerclass01/flamestrike1.dbr")
                .contains(&"records/skills/playerclass01/flamestrike2.dbr".to_string())
        );
        // A rider never parents anything: the transmuter follows the real
        // main even though flamestrike2 shares its stem prefix.
        assert!(
            !mods_of("records/skills/playerclass01/flamestrike2.dbr")
                .contains(&"records/skills/playerclass01/flamestrike2b.dbr".to_string())
        );
        assert_eq!(
            mods_of("records/skills/playerclass01/leap2.dbr"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn toggle_classifier_covers_toggled_buff_and_shapeshift_types() {
        for t in [
            "Skill_BuffSelfToggled",
            "Skill_BuffRadiusToggled",
            "Skill_BuffAttackRadiusToggled",
            "Skill_Shapeshift",
        ] {
            assert!(is_toggle_skill(t), "{t} must classify as a toggle");
        }
        for t in [
            "Skill_Attack",
            "Skill_AttackProjectile",
            "Skill_OnHitAttackRadius",
            "Skill_Passive",
            "Skill_PassiveOnLifeBuffSelf",
            "Skill_Modifier",
            "Skill_Transmuter",
            "SkillSecondary_PetModifier",
            "Skill_BuffAttackRadiusDrop",
            "Skill_BuffSelfDuration",
            "Skill_TargetedSpawnPet",
        ] {
            assert!(!is_toggle_skill(t), "{t} must not classify as a toggle");
        }
    }

    #[test]
    fn cast_time_resolves_from_charge_time_then_special_animation_then_default() {
        let anim_def = record(
            "records/creatures/pc/anm_malepc.dbr",
            "CharAnimationTable",
            vec![
                field(
                    "unarmedSpecialAnimRef4",
                    vec![FieldValue::Str("FastThrow".to_string())],
                ),
                field(
                    "unarmedSpecialAnim4",
                    vec![FieldValue::Str(
                        "creatures/pc/anm/hero01_unarmed_throwfast_a01.anm".to_string(),
                    )],
                ),
                field("unarmedSpecialAnimSpeed4", vec![FieldValue::Float(1.1)]),
                field(
                    "unarmedSpellAttackAnim",
                    vec![FieldValue::Str(
                        "creatures/pc/anm/hero01_cast_slow.anm".to_string(),
                    )],
                ),
                field("unarmedSpellAttackAnimSpeed", vec![FieldValue::Float(1.2)]),
            ],
        );
        let store = Store {
            records: HashMap::from([(anim_def.path.clone(), anim_def)]),
            tags: HashMap::new(),
            // 19 frames / 30 fps, pre-normalized by the play speed.
            anim_durations: HashMap::from([
                ("FastThrow".to_string(), 19.0 / 30.0 / 1.1),
                (
                    crate::animations::DEFAULT_CAST_ANIM.to_string(),
                    19.0 / 30.0 / 1.2,
                ),
            ]),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();

        let charge = parse_skill(
            &record(
                "records/skills/playerclass01/cadence1.dbr",
                "Skill_Attack",
                vec![field("skillChargeTime", vec![FieldValue::Float(0.35)])],
            ),
            &store,
            &mut vocab,
        );
        assert!((charge.cast_time_seconds - 0.35).abs() < 1e-6);

        let special = parse_skill(
            &record(
                "records/skills/playerclass02/grenado1.dbr",
                "Skill_AttackProjectile",
                vec![field(
                    "skillSpecialAnimationName",
                    vec![FieldValue::Str("FastThrow".to_string())],
                )],
            ),
            &store,
            &mut vocab,
        );
        assert!((special.cast_time_seconds - 19.0 / 30.0 / 1.1).abs() < 1e-6);

        let plain = parse_skill(
            &record(
                "records/skills/playerclass02/flashbang1.dbr",
                "Skill_AttackProjectile",
                vec![],
            ),
            &store,
            &mut vocab,
        );
        assert!((plain.cast_time_seconds - 19.0 / 30.0 / 1.2).abs() < 1e-6);

        let instant = parse_skill(
            &record(
                "records/skills/playerclass01/fieldcommand1.dbr",
                "Skill_BuffSelfToggled",
                vec![field("instantCast", vec![FieldValue::UInt(1)])],
            ),
            &store,
            &mut vocab,
        );
        assert_eq!(instant.cast_time_seconds, 0.0);

        // Unknown animation reference falls back to the default; no animation
        // data at all yields zero.
        let unknown = parse_skill(
            &record(
                "records/skills/playerclass03/pox1.dbr",
                "Skill_AttackProjectile",
                vec![field(
                    "skillSpecialAnimationName",
                    vec![FieldValue::Str("NoSuchAnimation".to_string())],
                )],
            ),
            &store,
            &mut vocab,
        );
        assert!((unknown.cast_time_seconds - 19.0 / 30.0 / 1.2).abs() < 1e-6);

        let bare_store = Store {
            records: HashMap::new(),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let no_data = parse_skill(
            &record(
                "records/skills/playerclass02/grenado1.dbr",
                "Skill_AttackProjectile",
                vec![],
            ),
            &bare_store,
            &mut vocab,
        );
        assert_eq!(no_data.cast_time_seconds, 0.0);
    }

    #[test]
    fn pet_spawn_chain_resolves_both_spawn_styles_identically() {
        // Player summons can use Skill_SpawnPet or Skill_TargetedSpawnPet;
        // both carry one spawnObjects entry per pet
        // level and must resolve to the same PetSpawn chain.
        let attack = record(
            "records/skills/playerclass06/pets/petskill_pet_attack.dbr",
            "Skill_AttackWeapon",
            vec![
                field(
                    "characterBaseAttackSpeedTag",
                    vec![FieldValue::Str("CharacterAttackSpeedAverage".to_string())],
                ),
                field(
                    "offensivePhysicalMin",
                    vec![FieldValue::Float(14.0), FieldValue::Float(29.0)],
                ),
                field(
                    "offensivePhysicalMax",
                    vec![FieldValue::Float(20.0), FieldValue::Float(39.0)],
                ),
            ],
        );
        let innate = record(
            "records/skills/playerclass06/pets/petskill_pet_innate.dbr",
            "Skill_Passive",
            vec![
                field("isPetDisplayable", vec![FieldValue::Float(1.0)]),
                field(
                    "offensiveTotalDamageModifier",
                    vec![FieldValue::Float(0.0), FieldValue::Float(12.0)],
                ),
            ],
        );
        let monster = record(
            "records/skills/playerclass06/pets/pet_01.dbr",
            "Pet",
            vec![
                field(
                    "skillName1",
                    vec![FieldValue::Str(
                        "records/skills/playerclass06/pets/petskill_pet_attack.dbr".to_string(),
                    )],
                ),
                field(
                    "skillName2",
                    vec![FieldValue::Str(
                        "records/skills/playerclass06/pets/petskill_pet_innate.dbr".to_string(),
                    )],
                ),
                field(
                    "skillName3",
                    vec![FieldValue::Str(
                        "records/skills/playerclass03/pets/petskill_shared_passive.dbr".to_string(),
                    )],
                ),
            ],
        );
        let non_displayable = record(
            "records/skills/playerclass03/pets/petskill_shared_passive.dbr",
            "Skill_Passive",
            vec![field("isPetDisplayable", vec![FieldValue::Float(0.0)])],
        );
        let spawn = |path: &str, type_name: &str| {
            record(
                path,
                type_name,
                vec![field(
                    "spawnObjects",
                    vec![
                        FieldValue::Str("records/skills/playerclass06/pets/pet_01.dbr".to_string()),
                        FieldValue::Str("records/skills/playerclass06/pets/pet_02.dbr".to_string()),
                    ],
                )],
            )
        };
        let store = Store {
            records: HashMap::from([
                (attack.path.clone(), attack),
                (innate.path.clone(), innate),
                (monster.path.clone(), monster),
                (non_displayable.path.clone(), non_displayable),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let old_style = pet_spawn_chain(
            &spawn(
                "records/skills/playerclass06/summon_pet1.dbr",
                "Skill_SpawnPet",
            ),
            &store,
            &mut vocab,
        )
        .expect("Skill_SpawnPet resolves a pet chain");
        let new_style = pet_spawn_chain(
            &spawn(
                "records/skills/playerclass06/summon_pet1.dbr",
                "Skill_TargetedSpawnPet",
            ),
            &store,
            &mut vocab,
        )
        .expect("Skill_TargetedSpawnPet resolves a pet chain");
        assert_eq!(old_style.pet_type, "Pet");
        assert_eq!(
            old_style.attack_speed_tag.as_deref(),
            Some("CharacterAttackSpeedAverage")
        );
        assert_eq!(old_style.attack.path, new_style.attack.path);
        assert_eq!(
            old_style.attack.level_stats[1],
            vec![
                (vocab.intern("offensivePhysicalMin"), 29.0),
                (vocab.intern("offensivePhysicalMax"), 39.0)
            ]
        );
        let innate = new_style.innate.expect("innate present");
        assert_eq!(
            innate.path,
            "records/skills/playerclass06/pets/petskill_pet_innate.dbr"
        );
        assert_eq!(
            innate.level_stats[1],
            vec![(vocab.intern("offensiveTotalDamageModifier"), 12.0)]
        );
        // Non-pet spawn types stay unresolved.
        let player_scaling = record(
            "records/skills/playerclass02/traps1.dbr",
            "Skill_TargetedSpawnPet",
            vec![field(
                "spawnObjects",
                vec![FieldValue::Str(
                    "records/skills/playerclass02/pets/trap_01.dbr".to_string(),
                )],
            )],
        );
        let mut store2 = store;
        store2.records.insert(
            "records/skills/playerclass02/pets/trap_01.dbr".to_string(),
            record(
                "records/skills/playerclass02/pets/trap_01.dbr",
                "PetPlayerScaling",
                vec![],
            ),
        );
        assert!(pet_spawn_chain(&player_scaling, &store2, &mut vocab).is_none());
    }

    #[test]
    fn pet_spawn_chain_distinguishes_basic_attack_from_growth_and_weapon_skills() {
        let growth_passive = record(
            "synthetic/pet/growth.dbr",
            "Skill_Passive",
            vec![
                field("isPetDisplayable", vec![FieldValue::Float(1.0)]),
                field("offensiveTotalDamageModifier", vec![FieldValue::Float(2.0)]),
            ],
        );
        let basic_attack = record(
            "synthetic/pet/basic_attack.dbr",
            "Skill_Passive",
            vec![
                field("isPetDisplayable", vec![FieldValue::Float(1.0)]),
                field("offensivePhysicalMin", vec![FieldValue::Float(1.0)]),
            ],
        );
        let special_attack = record(
            "synthetic/pet/special_attack.dbr",
            "Skill_AttackWeapon",
            vec![field("offensivePhysicalMin", vec![FieldValue::Float(2.0)])],
        );
        let monster = record(
            "synthetic/pet/monster.dbr",
            "Pet",
            vec![
                field(
                    "skillName1",
                    vec![FieldValue::Str(growth_passive.path.clone())],
                ),
                field(
                    "skillName2",
                    vec![FieldValue::Str(basic_attack.path.clone())],
                ),
                field(
                    "skillName3",
                    vec![FieldValue::Str(special_attack.path.clone())],
                ),
            ],
        );
        let summon = record(
            "synthetic/pet/summon.dbr",
            "Skill_TargetedSpawnPet",
            vec![field(
                "spawnObjects",
                vec![FieldValue::Str(monster.path.clone())],
            )],
        );
        let store = Store {
            records: HashMap::from([
                (growth_passive.path.clone(), growth_passive),
                (basic_attack.path.clone(), basic_attack),
                (special_attack.path.clone(), special_attack),
                (monster.path.clone(), monster),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let pet = pet_spawn_chain(&summon, &store, &mut vocab).expect("synthetic chain resolves");
        assert_eq!(pet.attack.path, "synthetic/pet/basic_attack.dbr");
        assert_eq!(
            pet.innate.expect("growth passive is retained").path,
            "synthetic/pet/growth.dbr"
        );
    }

    #[test]
    fn pet_spawn_chain_parses_lifespan_and_base_oa() {
        // The summon skill's `spawnObjectsTimeToLive` is the pet's authored
        // lifespan (Reap
        // Spirit 18 s, Thermite Mines 18 s; permanent pets omit it), and
        // every pet bio equation authors OA as `(charLevel*A)+B`
        // (wraith: (charLevel*6.5)+50).
        let attack = record(
            "records/skills/playerclass08/pets/petskill_wraith_attack.dbr",
            "Skill_AttackWeapon",
            vec![field(
                "characterBaseAttackSpeedTag",
                vec![FieldValue::Str("CharacterAttackSpeedAverage".to_string())],
            )],
        );
        let monster = record(
            "records/skills/playerclass08/pets/wraith_01.dbr",
            "Pet",
            vec![
                field(
                    "skillName1",
                    vec![FieldValue::Str(
                        "records/skills/playerclass08/pets/petskill_wraith_attack.dbr".to_string(),
                    )],
                ),
                field(
                    "characterAttributeEquations",
                    vec![FieldValue::Str(
                        "records/skills/playerclass08/pets/bio_wraith_01.dbr".to_string(),
                    )],
                ),
            ],
        );
        let bio = record(
            "records/skills/playerclass08/pets/bio_wraith_01.dbr",
            "",
            vec![field(
                "characterOffensiveAbility",
                vec![FieldValue::Str("(charLevel*6.5)+50".to_string())],
            )],
        );
        let summon = record(
            "records/skills/playerclass08/reapspirit1.dbr",
            "Skill_AttackSpellChaosSpawnPet",
            vec![
                field("spawnObjects", vec![FieldValue::Str(monster.path.clone())]),
                field("spawnObjectsTimeToLive", vec![FieldValue::UInt(18)]),
            ],
        );
        let store = Store {
            records: HashMap::from([
                (attack.path.clone(), attack),
                (monster.path.clone(), monster),
                (bio.path.clone(), bio),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let pet = pet_spawn_chain(&summon, &store, &mut vocab)
            .expect("AttackSpellChaosSpawnPet resolves like the other SpawnPet families");
        assert_eq!(pet.pet_type, "Pet");
        assert_eq!(pet.ttl_seconds, Some(18.0));
        assert_eq!(pet.base_oa, Some((6.5, 50.0)));

        // A permanent pet (no TTL field) and a non-linear OA equation both
        // fail closed to None instead of inventing data.
        let mut permanent_store = store;
        if let Some(monster) = permanent_store
            .records
            .get_mut("records/skills/playerclass08/pets/wraith_01.dbr")
        {
            monster
                .fields
                .retain(|f| f.name != "characterAttributeEquations");
        }
        let permanent = record(
            "records/skills/playerclass06/summon_briarthorn1.dbr",
            "Skill_TargetedSpawnPet",
            vec![field(
                "spawnObjects",
                vec![FieldValue::Str(
                    "records/skills/playerclass08/pets/wraith_01.dbr".to_string(),
                )],
            )],
        );
        let pet = pet_spawn_chain(&permanent, &permanent_store, &mut vocab)
            .expect("permanent chain still resolves");
        assert_eq!(pet.ttl_seconds, None);
        assert_eq!(pet.base_oa, None);

        assert_eq!(
            parse_char_level_equation("(charLevel*6.5)+50"),
            Some((6.5, 50.0))
        );
        assert_eq!(
            parse_char_level_equation("(charLevel * 4)+20"),
            Some((4.0, 20.0))
        );
        assert_eq!(
            parse_char_level_equation("(charLevel*2)-10"),
            Some((2.0, -10.0))
        );
        assert_eq!(parse_char_level_equation("charLevel*6.5+50"), None);
        assert_eq!(parse_char_level_equation("(charLevel*X)+50"), None);
    }

    #[test]
    fn buff_wrapper_keeps_tree_identity_and_uses_linked_metadata_and_stats_once() {
        let wrapper_path = "records/skills/playerclass05/elementalinfusion1.dbr";
        let buff_path = "records/skills/playerclass05/elementalinfusion1_buff.dbr";
        let wrapper = record(
            wrapper_path,
            "Skill_BuffRadiusToggled",
            vec![
                field(
                    "buffSkillName",
                    vec![FieldValue::Str(buff_path.to_string())],
                ),
                // Wrapper numerics are activation mechanics, not a second
                // copy of the granted buff stats.
                field("characterLife", vec![FieldValue::Float(999.0)]),
            ],
        );
        let buff = record(
            buff_path,
            "SkillBuff_BuffRadius",
            vec![
                field(
                    "skillDisplayName",
                    vec![FieldValue::Str("skill_name".into())],
                ),
                field("skillTier", vec![FieldValue::UInt(1)]),
                field("skillMasteryLevelRequired", vec![FieldValue::UInt(0)]),
                field("skillMaxLevel", vec![FieldValue::UInt(12)]),
                field("skillUltimateLevel", vec![FieldValue::UInt(22)]),
                field(
                    "characterLife",
                    vec![FieldValue::Float(100.0), FieldValue::Float(200.0)],
                ),
            ],
        );
        let store = Store {
            records: HashMap::from([
                (wrapper_path.to_string(), wrapper.clone()),
                (buff_path.to_string(), buff),
            ]),
            tags: HashMap::from([("skill_name".to_string(), "Elemental Exchange".to_string())]),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let skill = parse_skill(&wrapper, &store, &mut vocab);

        assert_eq!(skill.path, wrapper_path);
        assert_eq!(skill.type_name, "Skill_BuffRadiusToggled");
        assert_eq!(skill.name, "Elemental Exchange");
        assert_eq!(skill.tier, 1);
        assert_eq!(skill.max_level, 12);
        assert_eq!(skill.ultimate, 22);
        assert!(
            skill
                .links
                .iter()
                .all(|(field, _)| field != "buffSkillName"),
            "the consumed implementation link must not be folded again"
        );
        let life = vocab.get("characterLife").unwrap();
        assert_eq!(skill.level_stats.len(), 2);
        assert_eq!(skill.level_stats[0], vec![(life, 100.0)]);
        assert_eq!(skill.level_stats[1], vec![(life, 200.0)]);
    }

    #[test]
    fn pet_bonus_name_parses_only_direct_petbonus_template_rank_stats() {
        let source_path = "records/skills/playerclass08/masterofdeath1.dbr";
        let bonus_path = "records/skills/playerclass08/masterofdeath1_petbonus.dbr";
        let unresolved_path = "records/skills/playerclass08/missing_petbonus.dbr";
        let unsupported_path = "records/skills/playerclass08/wrapped_petbonus.dbr";
        let source = record(
            source_path,
            "Skill_BuffSelfToggled",
            vec![
                field("skillUltimateLevel", vec![FieldValue::UInt(12)]),
                field(
                    "buffSkillName",
                    vec![FieldValue::Str(
                        "records/skills/playerclass08/masterofdeath1_buff.dbr".into(),
                    )],
                ),
                field("petBonusName", vec![FieldValue::Str(bonus_path.into())]),
                field(
                    "petBonusName",
                    vec![FieldValue::Str(unresolved_path.into())],
                ),
                field(
                    "petBonusName",
                    vec![FieldValue::Str(unsupported_path.into())],
                ),
            ],
        );
        let bonus = record(
            bonus_path,
            "TemplateRecord",
            vec![
                field(
                    "templateName",
                    vec![FieldValue::Str("database/templates/petbonus.tpl".into())],
                ),
                field(
                    "offensiveTotalDamageModifier",
                    [
                        8.0, 15.0, 22.0, 29.0, 36.0, 43.0, 50.0, 57.0, 64.0, 71.0, 78.0, 85.0,
                    ]
                    .into_iter()
                    .map(FieldValue::Float)
                    .collect(),
                ),
                field(
                    "characterOffensiveAbilityModifier",
                    (1..=12)
                        .map(|rank| FieldValue::Float(rank as f32))
                        .collect(),
                ),
                field("characterAttackSpeedModifier", vec![FieldValue::Float(5.0)]),
            ],
        );
        let unsupported = record(
            unsupported_path,
            "TemplateRecord",
            vec![field(
                "templateName",
                vec![FieldValue::Str("database/templates/other.tpl".into())],
            )],
        );
        let buff = record(
            "records/skills/playerclass08/masterofdeath1_buff.dbr",
            "SkillBuff_BuffSelfToggled",
            vec![field(
                "petBonusName",
                vec![FieldValue::Str(bonus_path.into())],
            )],
        );
        let store = Store {
            records: HashMap::from([
                (source_path.into(), source.clone()),
                (bonus_path.into(), bonus),
                (unsupported.path.clone(), unsupported),
                (buff.path.clone(), buff),
            ]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let skill = parse_skill(&source, &store, &mut vocab);

        assert_eq!(skill.pet_bonuses.len(), 1);
        let parsed = &skill.pet_bonuses[0];
        assert_eq!(parsed.path, bonus_path);
        let total = vocab.get("offensiveTotalDamageModifier").unwrap();
        let oa_pct = vocab.get("characterOffensiveAbilityModifier").unwrap();
        let attack_speed = vocab.get("characterAttackSpeedModifier").unwrap();
        assert_eq!(
            parsed.level_stats[0],
            vec![(total, 8.0), (oa_pct, 1.0), (attack_speed, 5.0)]
        );
        assert_eq!(
            parsed.level_stats[11],
            vec![(total, 85.0), (oa_pct, 12.0), (attack_speed, 5.0)]
        );
        assert!(
            skill
                .links
                .iter()
                .any(|(field, path)| { field == "petBonusName" && path == unresolved_path })
        );
        assert!(
            skill
                .links
                .iter()
                .any(|(field, path)| { field == "petBonusName" && path == unsupported_path })
        );
    }

    #[test]
    fn block_recovery_reduction_remains_a_level_indexed_character_stat() {
        let path = "records/skills/playerclass01/passiveshield.dbr";
        let rec = record(
            path,
            "Skill_Passive",
            vec![
                field("skillMaxLevel", vec![FieldValue::UInt(3)]),
                field("skillUltimateLevel", vec![FieldValue::UInt(3)]),
                field(
                    "characterDefensiveBlockRecoveryReduction",
                    vec![
                        FieldValue::Float(2.0),
                        FieldValue::Float(4.0),
                        FieldValue::Float(5.0),
                    ],
                ),
            ],
        );
        let store = Store {
            records: HashMap::from([(path.to_string(), rec.clone())]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let parsed = parse_skill(&rec, &store, &mut vocab);
        let recovery = vocab
            .get("characterDefensiveBlockRecoveryReduction")
            .unwrap();

        assert_eq!(parsed.level_stats.len(), 3);
        assert_eq!(parsed.level_stats[0], vec![(recovery, 2.0)]);
        assert_eq!(parsed.level_stats[1], vec![(recovery, 4.0)]);
        assert_eq!(parsed.level_stats[2], vec![(recovery, 5.0)]);
    }

    fn skill_of(type_name: &str) -> Skill {
        Skill {
            path: "records/skills/playerclass01/x1.dbr".to_string(),
            type_name: type_name.to_string(),
            name: type_name.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 12,
            ultimate: 22,
            links: vec![],
            modifiers: vec![],
            conversions: vec![],
            level_stats: vec![],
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
            clear_meta: ClearMeta::default(),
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

    #[test]
    fn combo_active_predicate_accepts_weapon_pool_and_modifier_fixture() {
        let active = skill_of("Skill_WeaponPool_BasicAttack");
        assert_eq!(button_class(&active), ButtonClass::HeldMain);
        assert!(button_class(&active).is_button());

        let modifier = skill_of("Skill_Modifier");
        assert!(!button_class(&modifier).is_button());
    }

    #[test]
    fn main_action_roles_use_typed_payload_and_keep_weapon_streams_distinct() {
        let mut vocab = StatVocab::new();
        let min = vocab.intern("offensivePhysicalMin");
        let damage_pct = vocab.intern("skillDamagePercentage");
        let life = vocab.intern("offensiveLife");
        let life_dot = vocab.intern("offensiveSlowLifeMin");

        let mut movement = skill_of("Skill_AttackRadiusLeap");
        movement.level_stats = vec![vec![(min, 1.0)]];
        assert_eq!(
            main_action_role(&movement, &vocab, 1),
            MainActionRole::DirectDamage
        );
        assert_eq!(
            crate::audit::skill_template_support(&movement.type_name),
            crate::audit::SkillSupport::Supported
        );

        let mut wrapper_payload = skill_of("Skill_AttackWeapon");
        wrapper_payload.damage_payload_levels = vec![true];
        assert_eq!(
            main_action_role(&wrapper_payload, &vocab, 1),
            MainActionRole::DirectDamage
        );
        let mut unsupported_attack = skill_of("Skill_AttackPathCharge");
        unsupported_attack.damage_payload_levels = vec![true];
        assert_eq!(
            main_action_role(&unsupported_attack, &vocab, 1),
            MainActionRole::DirectDamage
        );
        assert_eq!(
            crate::audit::skill_template_support(&unsupported_attack.type_name),
            crate::audit::SkillSupport::ParsedEvalUnsupported
        );

        let move_command = skill_of("Skill_Move");
        assert_eq!(
            main_action_role(&move_command, &vocab, 1),
            MainActionRole::NonAnchor(MainActionRejection::CommandOnly)
        );
        let mut pet_command = skill_of("Skill_PetAttack");
        pet_command.damage_payload_levels = vec![true];
        assert_eq!(
            main_action_role(&pet_command, &vocab, 1),
            MainActionRole::NonAnchor(MainActionRejection::CommandOnly)
        );
        let passive = skill_of("Skill_Passive");
        assert_eq!(
            main_action_role(&passive, &vocab, 1),
            MainActionRole::NonAnchor(MainActionRejection::PassiveOrModifier)
        );
        let mut defensive_attack = skill_of("Skill_AttackWeapon");
        defensive_attack.cooldown_seconds = 15.0;
        defensive_attack.has_defensive_fields = true;
        defensive_attack.level_stats = vec![vec![(min, 1.0)]];
        assert_eq!(button_class(&defensive_attack), ButtonClass::Reactive);
        assert_eq!(
            main_action_role(&defensive_attack, &vocab, 1),
            MainActionRole::DirectDamage
        );
        assert_eq!(
            main_action_role(&skill_of("Skill_WeaponPool_ChargedScaling"), &vocab, 1),
            MainActionRole::DefaultWeaponStream
        );

        for (field, value) in [(life, 1.0), (life_dot, 1.0)] {
            let mut life_attack = skill_of("Skill_AttackWeapon");
            life_attack.level_stats = vec![vec![(field, value)]];
            assert_eq!(
                main_action_role(&life_attack, &vocab, 1),
                MainActionRole::DirectDamage,
                "authored Life damage field {} is damage payload",
                vocab.name(field)
            );
        }
        for field in [
            "offensiveFearMin",
            "offensiveConfusionMin",
            "offensiveSlowRunSpeedMin",
        ] {
            let id = vocab.intern(field);
            let mut control_only = skill_of("Skill_AttackWeapon");
            control_only.level_stats = vec![vec![(id, 1.0)]];
            assert_eq!(
                main_action_role(&control_only, &vocab, 1),
                MainActionRole::NonAnchor(MainActionRejection::NoDamagePayload),
                "non-damage field {field} cannot prove a damaging action"
            );
        }
        assert_eq!(vocab.name(damage_pct), "skillDamagePercentage");
    }

    #[test]
    fn main_action_damage_metadata_is_rank_specific() {
        let rec = record(
            "records/skills/test/ranked_weapon_attack.dbr",
            "Skill_AttackWeapon",
            vec![
                field("skillMaxLevel", vec![FieldValue::Float(3.0)]),
                field("skillUltimateLevel", vec![FieldValue::Float(3.0)]),
                field(
                    "skillDamagePercentage",
                    vec![
                        FieldValue::Float(0.0),
                        FieldValue::Float(75.0),
                        FieldValue::Float(0.0),
                    ],
                ),
            ],
        );
        let store = Store {
            records: HashMap::from([(rec.path.clone(), rec.clone())]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let parsed = parse_skill(&rec, &store, &mut vocab);
        assert_eq!(
            main_action_role(&parsed, &vocab, 1),
            MainActionRole::NonAnchor(MainActionRejection::NoDamagePayload)
        );
        assert_eq!(
            main_action_role(&parsed, &vocab, 2),
            MainActionRole::DirectDamage
        );
        assert_eq!(
            main_action_role(&parsed, &vocab, 3),
            MainActionRole::NonAnchor(MainActionRejection::NoDamagePayload)
        );
    }

    /// Every type family the deprecated `is_active_skill` classifier counts
    /// must map onto exactly one legacy ButtonClass (the mapping-table
    /// guarantee: nothing previously counted stops being counted).
    #[test]
    fn every_old_active_family_maps_onto_exactly_one_legacy_class() {
        let old_active_types = [
            "Skill_Attack",
            "Skill_AttackProjectile",
            "Skill_AttackProjectileBurst",
            "Skill_AttackProjectileDebuf",
            "Skill_AttackRadius",
            "Skill_AttackRadiusLightning",
            "Skill_AttackRadiusLeap",
            "Skill_AttackRadiusSpin",
            "Skill_AttackWave",
            "Skill_AttackWeapon",
            "Skill_AttackWeaponRadius",
            "Skill_AttackWeaponCharge",
            "Skill_AttackWeaponBlink",
            "Skill_AttackPathCharge",
            "Skill_AttackSpellBeam",
            "Skill_AttackSpellDrain",
            "Skill_AttackSpellCone",
            "Skill_AttackSpellReflectLink",
            "Skill_AttackSpellChaosSpawnPet",
            "Skill_AttackBuff",
            "Skill_AttackBuffRadius",
            "Skill_AttackLine",
            "Skill_AttackChain",
            "Skill_AttackPattern",
            "Skill_AttackProjectileAreaEffect",
            "Skill_AttackProjectileDrop",
            "Skill_AttackProjectileRing",
            "Skill_AttackProjectileChain",
            "Skill_AttackRadiusGrow",
            "Skill_TargetedSpawnPet",
            "Skill_DispelMagic",
            "Skill_BuffAttackRadiusDrop",
            "Skill_BuffAttackRadiusToggled",
            "Skill_BuffSelfToggled",
            "Skill_BuffRadiusToggled",
            "Skill_WeaponPool_BasicAttack",
            "Skill_Shapeshift",
        ];
        for t in old_active_types {
            assert!(is_active_skill(t), "fixture type {t} must be old-active");
            let class = button_class(&skill_of(t));
            assert!(
                class.is_legacy_active(),
                "{t} must map onto a legacy class, got {class:?}"
            );
        }
        // The exact-one mapping for representative families.
        assert_eq!(
            button_class(&skill_of("Skill_AttackProjectile")),
            ButtonClass::Rotation
        );
        assert_eq!(
            button_class(&skill_of("Skill_BuffSelfToggled")),
            ButtonClass::Toggle
        );
        assert_eq!(
            button_class(&skill_of("Skill_WeaponPool_BasicAttack")),
            ButtonClass::HeldMain
        );
        assert_eq!(
            button_class(&skill_of("Skill_AttackRadiusLeap")),
            ButtonClass::Movement
        );
        assert_eq!(
            button_class(&skill_of("Skill_DispelMagic")),
            ButtonClass::Reactive
        );
        assert_eq!(
            button_class(&skill_of("Skill_Shapeshift")),
            ButtonClass::Toggle,
            "unbounded form is a toggle"
        );
    }

    /// The old-inactive families classify as Proc/NotButton except the
    /// documented new-button families (timed buffs, charged DARs, summons),
    /// which the old type list missed and adds.
    #[test]
    fn old_inactive_families_are_proc_not_button_or_documented_new_buttons() {
        for t in [
            "Skill_Modifier",
            "Skill_ProjectileModifier",
            "Skill_MeleeModifierRadius",
            "Skill_Transmuter",
            "Skill_ProjectileTransmuter",
            "Skill_SpawnPetTransmuter",
            "SkillSecondary_BuffSelfDuration",
            "SkillSecondary_PetModifier",
            "SkillSecondary_OnHitBuffRadius",
            "Skill_Passive",
            "Skill_Mastery",
            "SkillTree",
            "SkillBuff_Passive",
            "SkillBuff_Debuf",
            "SkillBuff_DebufFreeze",
            "Skill_Disguise",
        ] {
            assert_eq!(button_class(&skill_of(t)), ButtonClass::NotButton, "{t}");
        }
        for t in [
            "Skill_OnHitAttackRadius",
            "Skill_PassiveOnHitBuffSelf",
            "Skill_PassiveOnLifeBuffSelf",
            "Skill_PassiveOnCritBuffSelf",
            "Skill_OnDeath",
            "Skill_WPAttack",
            "Skill_WPAttack_BasicAttack",
            "Skill_WPAttack_Radius",
            "Skill_WPAttack_AttackWave",
            "Skill_AttackInherent",
            "Skill_RefreshCooldown",
        ] {
            assert_eq!(button_class(&skill_of(t)), ButtonClass::Proc, "{t}");
        }
        for t in ["Skill_PotionContainer", "Skill_ChargePotion"] {
            assert_eq!(button_class(&skill_of(t)), ButtonClass::Potion, "{t}");
        }
        assert_eq!(
            button_class(&skill_of("Skill_PotionModifier")),
            ButtonClass::NotButton,
            "potion modifier nodes are never buttons"
        );
        // The documented new-button families (old list missed them; adds
        // them, which is why the deprecated --actives count can exceed the
        // old count on builds using them).
        for t in [
            "Skill_WeaponPool_ChargedFinale",
            "Skill_WeaponPool_ChargedScaling",
            "Skill_WeaponPool_Default",
            "Skill_BuffSelfDuration",
            "Skill_BuffRadius",
            "Skill_BuffSelfImmobilize",
            "Skill_SpawnPet",
            "Skill_AttackSpellDrain",
            "SkillChanneled",
            "Skill_Channeler",
        ] {
            let class = button_class(&skill_of(t));
            assert!(
                class.is_button(),
                "{t} must be a button class, got {class:?}"
            );
        }
        assert_eq!(
            button_class(&skill_of("Skill_WeaponPool_ChargedFinale")),
            ButtonClass::HeldMain
        );
        assert_eq!(
            button_class(&skill_of("Skill_BuffSelfImmobilize")),
            ButtonClass::Reactive
        );
        assert_eq!(
            button_class(&skill_of("Skill_SpawnPet")),
            ButtonClass::Rotation
        );
    }

    /// Field-driven refinement: cooldown + debuff/defensive fields split the
    /// press-to-cast families into Debuff/Reactive/Rotation.
    #[test]
    fn field_driven_debuff_reactive_rotation_refinement() {
        let mut warcry = skill_of("Skill_AttackRadius");
        warcry.cooldown_seconds = 7.5;
        warcry.has_debuff_fields = true;
        assert_eq!(button_class(&warcry), ButtonClass::Debuff);

        let mut short_debuff = skill_of("Skill_AttackRadius");
        short_debuff.cooldown_seconds = 3.0;
        short_debuff.has_debuff_fields = true;
        assert_eq!(button_class(&short_debuff), ButtonClass::Rotation);

        let mut overguard = skill_of("Skill_BuffSelfDuration");
        overguard.cooldown_seconds = 24.0;
        overguard.has_defensive_fields = true;
        assert_eq!(button_class(&overguard), ButtonClass::Reactive);

        let mut ascension = skill_of("Skill_BuffSelfDuration");
        ascension.cooldown_seconds = 24.0;
        ascension.has_defensive_fields = true;
        assert_eq!(button_class(&ascension), ButtonClass::Reactive);

        let mut call_of_the_grave = skill_of("Skill_BuffSelfDuration");
        call_of_the_grave.cooldown_seconds = 24.0;
        assert_eq!(button_class(&call_of_the_grave), ButtonClass::Rotation);

        let mut bounded_form = skill_of("Skill_Shapeshift");
        bounded_form.duration_seconds = 20.0;
        bounded_form.cooldown_seconds = 30.0;
        assert_eq!(button_class(&bounded_form), ButtonClass::Transformation);
    }

    /// `button_metadata` scans the record chain for the classification
    /// inputs, requiring nonzero values (dummy zero arrays are everywhere).
    #[test]
    fn button_metadata_reads_chain_fields_and_ignores_dummy_zeros() {
        let mut rec = record(
            "records/skills/playerclass01/overguard1.dbr",
            "Skill_BuffSelfDuration",
            vec![
                field(
                    "skillCooldownTime",
                    vec![FieldValue::Float(24.0), FieldValue::Float(20.0)],
                ),
                field("skillManaCost", vec![FieldValue::Float(30.0)]),
                field(
                    "damageAbsorption",
                    vec![
                        FieldValue::Float(6.0),
                        FieldValue::Float(14.0),
                        FieldValue::Float(21.0),
                    ],
                ),
                field("defensiveStun", vec![FieldValue::Float(0.0)]),
                field("debufSkill", vec![FieldValue::Float(0.0)]),
                field("targetingMode", vec![FieldValue::Str("Target".to_string())]),
            ],
        );
        // The max over the chain must be level-1 (top-level) values: the
        // first array entries, not the maxima of the arrays.
        let store = Store {
            records: HashMap::from([(rec.path.clone(), rec.clone())]),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let skill = parse_skill(&rec, &store, &mut vocab);
        assert_eq!(skill.cooldown_seconds, 24.0);
        assert_eq!(skill.mana_cost, 30.0);
        assert_eq!(skill.duration_seconds, 0.0);
        assert!(skill.has_defensive_fields, "damageAbsorption nonzero");
        assert!(!skill.has_debuff_fields, "dummy zero debufSkill ignored");
        assert!(!skill.targeting_mode_point);

        rec.fields.push(field(
            "targetingMode",
            vec![FieldValue::Str("Point".to_string())],
        ));
        rec.fields
            .push(field("debufSkill", vec![FieldValue::Float(1.0)]));
        let skill = parse_skill(&rec, &store, &mut vocab);
        assert!(skill.targeting_mode_point);
        assert!(skill.has_debuff_fields);
    }

    /// The deprecated --actives count equals the sum over the legacy classes
    /// (the definitional mapping-table identity), and the per-class metrics
    /// count the right buttons.
    #[test]
    fn button_metrics_count_per_class_and_legacy_equals_the_sum() {
        let mut tree = ClassTree {
            id: 1,
            name: "T".to_string(),
            mastery: skill_of("Skill_Mastery"),
            skills: vec![],
        };
        let new_skill = |path: &str, type_name: &str| {
            let mut s = skill_of(type_name);
            s.path = path.to_string();
            s
        };
        tree.skills = vec![
            new_skill("a", "Skill_AttackProjectile"),
            new_skill("b", "Skill_AttackProjectile"),
            new_skill("c", "Skill_BuffSelfToggled"),
            new_skill("d", "Skill_OnHitAttackRadius"),
            new_skill("e", "Skill_Passive"),
            new_skill("f", "Skill_AttackRadiusLeap"),
            new_skill("g", "Skill_DispelMagic"),
        ];
        let mut build = crate::build_spec::Build {
            classes: [1, 2],
            ..Default::default()
        };
        for p in ["a", "b", "c", "f", "g"] {
            build.skills.points.insert(p.to_string(), 1);
        }
        let metrics = count_button_metrics(&build, &[tree.clone()], None);
        assert_eq!(metrics.rotation_buttons, 2);
        assert_eq!(metrics.setup_toggles, 1);
        assert_eq!(metrics.movement_count, 1);
        assert_eq!(metrics.reactive_count, 1);
        assert_eq!(metrics.debuff_count, 0);
        assert_eq!(metrics.legacy_active_count, 5);
        assert_eq!(count_active_skills(&build, &[tree.clone()]), 5);
        // Held-main and timed-buff allocations count toward legacy as well.
        tree.skills
            .push(new_skill("h", "Skill_WeaponPool_ChargedFinale"));
        build.skills.points.insert("h".to_string(), 1);
        let metrics = count_button_metrics(&build, &[tree], None);
        assert_eq!(metrics.legacy_active_count, 6);
    }

    /// APM: rotation/debuff/movement/reactive buttons press at their record
    /// interval; toggles, held mains, procs, and passives contribute zero;
    /// the main skill's model rate replaces its base interval.
    #[test]
    fn button_metrics_apm_uses_press_intervals_and_the_main_skill_rate() {
        let mut tree = ClassTree {
            id: 1,
            name: "T".to_string(),
            mastery: skill_of("Skill_Mastery"),
            skills: vec![],
        };
        let new_skill = |path: &str, type_name: &str| {
            let mut s = skill_of(type_name);
            s.path = path.to_string();
            s
        };
        let mut grenado = new_skill("grenado", "Skill_AttackProjectile");
        grenado.cooldown_seconds = 2.5;
        grenado.cast_time_seconds = 0.44;
        let mut leap = new_skill("leap", "Skill_AttackRadiusLeap");
        leap.cooldown_seconds = 3.0;
        let mut toggle = new_skill("toggle", "Skill_BuffSelfToggled");
        let _ = &mut toggle;
        let mut spam = new_skill("spam", "Skill_AttackProjectile");
        spam.cast_time_seconds = 0.25;
        let mut fire_strike = new_skill("fs", "Skill_WeaponPool_BasicAttack");
        let _ = &mut fire_strike;
        tree.skills = vec![grenado, leap, toggle, spam, fire_strike];
        let mut build = crate::build_spec::Build {
            classes: [1, 2],
            ..Default::default()
        };
        for p in ["grenado", "leap", "toggle", "spam", "fs"] {
            build.skills.points.insert(p.to_string(), 1);
        }
        // Base intervals: grenado 1/2.5, leap 1/3, spam 1/0.25.
        let metrics = count_button_metrics(&build, &[tree.clone()], None);
        let expected = 60.0 / 2.5 + 60.0 / 3.0 + 60.0 / 0.25;
        assert!(
            (metrics.estimated_apm - expected).abs() < 1e-4,
            "{metrics:?}"
        );
        // The main skill's model rate (post-CDR) replaces its base interval:
        // grenado at 0.5346 casts/s instead of 1/2.5.
        let trees = vec![tree];
        let grenado = &trees[0].skills[0];
        let metrics = count_button_metrics(&build, &trees, Some((grenado, 0.5346)));
        let expected = 60.0 / (1.0 / 0.5346) + 60.0 / 3.0 + 60.0 / 0.25;
        assert!(
            (metrics.estimated_apm - expected).abs() < 1e-4,
            "{metrics:?}"
        );
    }

    /// Buff maintenance: timed buffs report their duration/cooldown ratio
    /// (minimum over the allocated timed buttons); nothing allocated = 1.0.
    #[test]
    fn button_metrics_buff_uptime_is_the_minimum_duration_cooldown_ratio() {
        let mut tree = ClassTree {
            id: 1,
            name: "T".to_string(),
            mastery: skill_of("Skill_Mastery"),
            skills: vec![],
        };
        let mut overguard = skill_of("Skill_BuffSelfDuration");
        overguard.path = "overguard".to_string();
        overguard.cooldown_seconds = 24.0;
        overguard.duration_seconds = 10.0;
        overguard.has_defensive_fields = true;
        let mut always = skill_of("Skill_BuffSelfDuration");
        always.path = "always".to_string();
        always.cooldown_seconds = 8.0;
        always.duration_seconds = 60.0;
        tree.skills = vec![overguard, always];
        let mut build = crate::build_spec::Build {
            classes: [1, 2],
            ..Default::default()
        };
        build.skills.points.insert("overguard".to_string(), 1);
        let metrics = count_button_metrics(&build, &[tree.clone()], None);
        assert!((metrics.buff_uptime_min - 10.0 / 24.0).abs() < 1e-4);
        build.skills.points.insert("always".to_string(), 1);
        let metrics = count_button_metrics(&build, &[tree], None);
        assert!((metrics.buff_uptime_min - 10.0 / 24.0).abs() < 1e-4);
    }

    /// The timed-self-buff predicate keys on the
    /// `Skill_BuffSelfDuration` template only — toggles and shapeshift forms
    /// carry durations through other machinery and stay always-on.
    #[test]
    fn timed_self_buff_predicate_matches_only_the_duration_template() {
        assert!(is_timed_self_buff("Skill_BuffSelfDuration"));
        for t in [
            "Skill_BuffSelfToggled",
            "Skill_BuffRadius",
            "Skill_BuffAttackRadiusDrop",
            "Skill_Shapeshift",
            "Skill_Passive",
            "Skill_Buff_Pet25",
        ] {
            assert!(!is_timed_self_buff(t), "{t} must not classify as timed");
        }
    }

    /// The uptime formula is
    /// `min(1, duration / (cooldown + cast_time))`; a zero interval means
    /// instant recast (always-on); the result never exceeds 1.
    #[test]
    fn timed_buff_uptime_is_duration_over_cooldown_plus_cast() {
        let mut s = skill_of("Skill_BuffSelfDuration");
        // Partial window: 10s up out of a 15s cooldown + 5s animation cycle.
        s.duration_seconds = 10.0;
        s.cooldown_seconds = 15.0;
        s.cast_time_seconds = 5.0;
        assert!((timed_buff_uptime(&s) - 0.5).abs() < 1e-6);
        // Full window: duration covers the whole cycle; clamped at 1.
        s.duration_seconds = 30.0;
        assert!((timed_buff_uptime(&s) - 1.0).abs() < 1e-6);
        // Cooldown-only (instant-cast buff): interval is the cooldown alone.
        s.cast_time_seconds = 0.0;
        s.cooldown_seconds = 20.0;
        s.duration_seconds = 5.0;
        assert!((timed_buff_uptime(&s) - 0.25).abs() < 1e-6);
        // No cooldown, no animation: recast is free, the buff is always-on.
        s.cooldown_seconds = 0.0;
        assert!((timed_buff_uptime(&s) - 1.0).abs() < 1e-6);
    }

    /// Ground-targeted buttons: the placement marker plus the
    /// `targetingMode = "Point"` ground-aim marker.
    #[test]
    fn button_metrics_count_ground_targeted_buttons() {
        let mut tree = ClassTree {
            id: 1,
            name: "T".to_string(),
            mastery: skill_of("Skill_Mastery"),
            skills: vec![],
        };
        let mut grenado = skill_of("Skill_AttackProjectile");
        grenado.path = "grenado".to_string();
        grenado.targeting_mode_point = true;
        let mut curse = skill_of("Skill_AttackBuffRadius");
        curse.path = "curse".to_string();
        curse.targeting_mode_point = true;
        let mut plain = skill_of("Skill_AttackProjectile");
        plain.path = "plain".to_string();
        tree.skills = vec![grenado, curse, plain];
        let mut build = crate::build_spec::Build {
            classes: [1, 2],
            ..Default::default()
        };
        for p in ["grenado", "curse", "plain"] {
            build.skills.points.insert(p.to_string(), 1);
        }
        let metrics = count_button_metrics(&build, &[tree], None);
        assert_eq!(metrics.ground_targeted_count, 2);
    }

    /// The mapping-table test on the installed game data: every class-tree
    /// skill maps to exactly one ButtonClass; every previously-classified
    /// active skill maps into the legacy classes (the deprecation guarantee
    /// — nothing old `--actives` counted stops being counted); and the only
    /// old-inactive skills that classify into a legacy class are the
    /// documented new-button families the old type list missed.
    #[test]
    fn real_data_mapping_table_preserves_the_deprecated_actives_contract_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = crate::store::load_store(&game_dir).expect("model store loads");
        let mut vocab = StatVocab::new();
        let trees = class_trees(&store, &mut vocab);
        let new_button_types = [
            // Charged default-attack replacers (Cadence/Savagery/Righteous
            // Fervor) and the generic default replacer.
            "Skill_WeaponPool_ChargedFinale",
            "Skill_WeaponPool_ChargedScaling",
            "Skill_WeaponPool_Default",
            // Timed press-to-cast buffs.
            "Skill_BuffSelfDuration",
            "Skill_BuffRadius",
            "Skill_BuffSelfImmobilize",
            // Pet summons (pressed to deploy).
            "Skill_SpawnPet",
            // Melee attack family (does not start with Skill_Attack).
            "Skill_MeleeAttack",
            // Monster/pet movement templates (never appear in class trees).
            "Skill_Evade",
            "Skill_Move",
            "Skill_Kick",
        ];
        let mut checked = 0usize;
        for tree in &trees {
            for skill in &tree.skills {
                let class = button_class(skill);
                checked += 1;
                if is_active_skill(&skill.type_name) {
                    assert!(
                        class.is_legacy_active(),
                        "{} ({}) is old-active but maps to {:?}",
                        skill.path,
                        skill.type_name,
                        class
                    );
                } else if class.is_legacy_active() {
                    assert!(
                        new_button_types
                            .iter()
                            .any(|t| skill.type_name.starts_with(t)),
                        "{} ({}) classifies into a legacy class without a documented mapping",
                        skill.path,
                        skill.type_name
                    );
                }
            }
        }
        assert!(
            checked > 300,
            "expected the full class trees, got {checked}"
        );
    }

    /// Data-pinned spot checks on the installed class trees: the classifier
    /// must agree with the game's known button behavior for representative
    /// skills.
    #[test]
    fn real_data_classifies_representative_skills_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = crate::store::load_store(&game_dir).expect("model store loads");
        let mut vocab = StatVocab::new();
        let trees = class_trees(&store, &mut vocab);
        let expect = |path: &str, class: ButtonClass| {
            let skill = trees
                .iter()
                .flat_map(|t| &t.skills)
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path} not in the class trees"));
            assert_eq!(button_class(skill), class, "{path}");
        };
        expect(
            "records/skills/playerclass02/grenado1.dbr",
            ButtonClass::Rotation,
        );
        expect(
            "records/skills/playerclass01/cadence1.dbr",
            ButtonClass::HeldMain,
        );
        expect(
            "records/skills/playerclass06/savagery1.dbr",
            ButtonClass::HeldMain,
        );
        expect(
            "records/skills/playerclass02/flamestrike1.dbr",
            ButtonClass::HeldMain,
        );
        expect(
            "records/skills/playerclass10/werewolf1.dbr",
            ButtonClass::Toggle,
        );
        expect(
            "records/skills/playerclass10/leap1.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass04/shadowstrike.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass01/blitz1.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass09/viremight1.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass04/bladebarrier1.dbr",
            ButtonClass::Reactive,
        );
        expect(
            "records/skills/playerclass05/arcaneshield.dbr",
            ButtonClass::Reactive,
        );
        expect(
            "records/skills/playerclass01/overguard1.dbr",
            ButtonClass::Reactive,
        );
        expect(
            "records/skills/playerclass05/nullification.dbr",
            ButtonClass::Reactive,
        );
        expect(
            "records/skills/playerclass08/soultransfer.dbr",
            ButtonClass::Reactive,
        );
        expect(
            "records/skills/playerclass01/warcry1.dbr",
            ButtonClass::Debuff,
        );
        expect(
            "records/skills/playerclass05/chillingsurge.dbr",
            ButtonClass::Debuff,
        );
        expect(
            "records/skills/playerclass10/bonechillingcry1.dbr",
            ButtonClass::Debuff,
        );
        expect(
            "records/skills/playerclass02/vindictiveflame1.dbr",
            ButtonClass::Proc,
        );
        expect(
            "records/skills/playerclass01/counterstrike1.dbr",
            ButtonClass::Proc,
        );
        expect(
            "records/skills/playerclass03/summon_raven1.dbr",
            ButtonClass::Rotation,
        );
        expect(
            "records/skills/playerclass08/soulscythe1.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass09/eyeofreckoning1.dbr",
            ButtonClass::Movement,
        );
        expect(
            "records/skills/playerclass05/aetherray1.dbr",
            ButtonClass::HeldMain,
        );
        expect(
            "records/skills/playerclass03/curse1.dbr",
            ButtonClass::Rotation,
        );
        expect(
            "records/skills/playerclass02/blastshield1.dbr",
            ButtonClass::Toggle,
        );
        expect(
            "records/skills/playerclass05/devastation.dbr",
            ButtonClass::Rotation,
        );
    }

    /// Charge-skill classification on installed data. A skill is a
    /// charge skill when it carries its own `cooldownCharges`, when a
    /// charge-carrying skill declares it via `skillDependancy` (Ulzuin's
    /// Chosen declares Grenado/Canister Bomb/Stun Jacks), or when one of
    /// its tree modifiers carries a charge grant (Reprisal on Aegis of
    /// Menhir).
    /// On installed data, the per-activation rider templates
    /// attach to their mains; every other SkillSecondary template stays
    /// unattached.
    #[test]
    fn secondary_riders_attach_on_installed_data_live_data() {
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
        let trees = class_trees(&store, &mut vocab);
        let modifiers_of = |path: &str| -> Vec<String> {
            trees
                .iter()
                .flat_map(|t| &t.skills)
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path} not in the class trees"))
                .modifiers
                .clone()
        };
        // Explicit skillDependancy (Torrent -> Primal Strike).
        assert!(
            modifiers_of("records/skills/playerclass06/savagestrike1.dbr")
                .contains(&"records/skills/playerclass06/savagestrike2.dbr".to_string())
        );
        // Stem matches.
        assert!(
            modifiers_of("records/skills/playerclass02/flamestrike1.dbr")
                .contains(&"records/skills/playerclass02/flamestrike2.dbr".to_string())
        );
        assert!(
            modifiers_of("records/skills/playerclass09/viremight1.dbr")
                .contains(&"records/skills/playerclass09/viremight2.dbr".to_string())
        );
        assert!(
            modifiers_of("records/skills/playerclass10/leap1.dbr")
                .contains(&"records/skills/playerclass10/leap2.dbr".to_string())
        );
        // `_mod<digits>` strip (Nightfall -> Shadow Strike).
        assert!(
            modifiers_of("records/skills/playerclass04/shadowstrike.dbr")
                .contains(&"records/skills/playerclass04/shadowstrike_mod2.dbr".to_string())
        );
        // Non-rider secondaries stay unattached: Ulzuin's Wrath forks off
        // the default-attack stream, Heart of Wrath is an aura payload,
        // Amarasta's Armlet is a trigger buff - none is a per-activation
        // rider.
        for rider in [
            "records/skills/playerclass02/vindictiveflame2.dbr",
            "records/skills/playerclass09/judgment3.dbr",
            "records/skills/playerclass04/eviscerate2.dbr",
            "records/skills/playerclass08/ravenousearth3.dbr",
            "records/skills/playerclass10/windsofasterkarn2.dbr",
        ] {
            assert!(
                !trees
                    .iter()
                    .flat_map(|t| &t.skills)
                    .any(|s| s.modifiers.iter().any(|m| m == rider)),
                "{rider} must stay unattached"
            );
        }
    }

    /// On installed data, tree PetModifier nodes resolve their
    /// pet-skill target and land on exactly the summon whose monster
    /// carries that skill.
    #[test]
    fn pet_modifier_nodes_assign_to_their_summon_live_data() {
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
        let trees = class_trees(&store, &mut vocab);
        let summon_nodes = |path: &str| -> Vec<String> {
            trees
                .iter()
                .flat_map(|t| &t.skills)
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path} not in the class trees"))
                .pet_spawn
                .as_ref()
                .map(|p| p.modifier_nodes.clone())
                .unwrap_or_else(|| panic!("{path} has no parsed pet spawn"))
        };
        // The hellhound's three tree nodes all modify skills its monster
        // record lists.
        let hound = summon_nodes("records/skills/playerclass03/summon_hellhound1.dbr");
        for node in [
            "records/skills/playerclass03/summon_hellhound2_petmodifier.dbr",
            "records/skills/playerclass03/summon_hellhound3_petmodifier.dbr",
            "records/skills/playerclass03/summon_hellhound4_petmodifier.dbr",
        ] {
            assert!(hound.iter().any(|p| p == node), "{node} missing: {hound:?}");
        }
        // A node of ANOTHER summon's line must not leak into the hellhound
        // (briarthorn's nodes target briarthorn skills; the raven nodes
        // target raven skills).
        for node in [
            "records/skills/playerclass06/summon_briarthorn2_petmodifier.dbr",
            "records/skills/playerclass03/summon_raven2_petmodifier.dbr",
            "records/skills/playerclass03/summon_raven3_petmodifier.dbr",
        ] {
            assert!(
                !hound.iter().any(|p| p == node),
                "{node} must not belong to the hellhound"
            );
        }
        // Briarthorn owns its own line.
        let briar = summon_nodes("records/skills/playerclass06/summon_briarthorn1.dbr");
        for node in [
            "records/skills/playerclass06/summon_briarthorn2_petmodifier.dbr",
            "records/skills/playerclass06/summon_briarthorn3_petmodifier.dbr",
        ] {
            assert!(briar.iter().any(|p| p == node), "{node} missing: {briar:?}");
        }
        // The resolved arrays are the pet-side skill's, not the bare link
        // node's: the fireclaw node carries weapon-damage scaling stats.
        let fireclaw = trees
            .iter()
            .flat_map(|t| &t.skills)
            .find(|s| s.path == "records/skills/playerclass03/summon_hellhound2_petmodifier.dbr")
            .expect("fireclaw node parsed");
        assert!(
            fireclaw.level_stats.iter().any(|lv| !lv.is_empty()),
            "petSkillName implementation must provide level arrays"
        );
    }

    #[test]
    fn charge_skill_classification_covers_dependencies_and_modifiers_live_data() {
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
        let trees = class_trees(&store, &mut vocab);
        let is_charge = |path: &str| -> bool {
            trees
                .iter()
                .flat_map(|t| &t.skills)
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path} not in the class trees"))
                .is_charge_skill
        };
        // Declared by Ulzuin's Chosen's skillDependancy.
        assert!(is_charge("records/skills/playerclass02/grenado1.dbr"));
        assert!(is_charge("records/skills/playerclass02/canisterbomb1.dbr"));
        assert!(is_charge("records/skills/playerclass02/stunjacks1.dbr"));
        // Aegis of Menhir: no own charges, no dependency — the charge grant
        // lives on its tree modifier Reprisal (aegis3.dbr).
        assert!(is_charge("records/skills/playerclass09/aegis1.dbr"));
        // A non-charge main skill stays unclassified (Fire Strike's charge
        // grant is its own skillChargeLevel mechanic, a different field).
        assert!(!is_charge("records/skills/playerclass02/flamestrike1.dbr"));
    }
}
