//! Schema coverage: which fields and skill templates the typed model
//! consumes, and the development-mode rejection of unclassified fields.
//!
//! The audit contract:
//!
//! - consumed fields: OK;
//! - deliberately-ignored fields: OK;
//! - explicitly-unsupported fields (listed in
//!   [`gd_data::coverage::KNOWN_UNSUPPORTED`]): known debt — reported by name
//!   and count, but NOT a failure;
//! - unclassified fields (no disposition at all): a warning in release mode
//!   and a test failure in development builds.

use std::collections::BTreeSet;

use crate::damage;
use crate::store::Store;
use gd_data::coverage::FieldAudit;
use gd_data::record::Record;

/// Field names the evaluation consumes directly (sheet + damage pipeline +
/// resistance reduction), mirroring `build_index` and `sheet_refs`.
pub fn eval_read_set() -> BTreeSet<String> {
    let mut read = BTreeSet::new();
    let mut add = |n: &str| {
        read.insert(n.to_string());
    };
    for t in 0..damage::N_TYPES {
        let tn = damage::field_name(t as u8);
        for base in [
            format!("offensive{tn}"),
            format!("offensive{tn}Min"),
            format!("offensive{tn}Max"),
            format!("offensive{tn}Modifier"),
            format!("offensive{tn}ReductionPercent"),
            format!("offensive{tn}ResistanceReductionPercent"),
            format!("offensive{tn}ResistanceReductionAbsolute"),
            format!("defensive{tn}"),
            format!("defensive{tn}Modifier"),
            format!("defensive{tn}MaxResist"),
        ] {
            add(&base);
        }
    }
    // Grouped RR variants (strongest-only and stacking families).
    for suff in [
        "ReductionPercent",
        "ResistanceReductionPercent",
        "ResistanceReductionAbsolute",
    ] {
        for base in [
            "offensiveElemental",
            "offensivePhysical",
            "offensiveTotalResistance",
            "offensiveTotal",
        ] {
            add(&format!("{base}{suff}"));
        }
    }
    // StatRefs scalars.
    for n in [
        "offensiveDamageMultModifier",
        "offensiveTotalDamageModifier",
        "offensiveCritDamageModifier",
        "characterAttackSpeedModifier",
        "characterTotalSpeedModifier",
        "characterSpellCastSpeedModifier",
        "weaponDamagePct",
        "weaponDamageMultiplier",
        "2hWeaponDamageFactor",
        "skillCooldownTime",
        "skillCooldownReduction",
        "skillCooldownReductionModifier",
        "skillManaCost",
        "skillManaCostReduction",
        "skillManaCostReductionModifier",
        "defensiveProtection",
        "defensiveProtectionModifier",
        "defensiveBonusProtection",
        "defensiveAbsorption",
        "defensiveAbsorptionModifier",
        "defensiveAllMaxResist",
        "offensiveElementalModifier",
        "offensiveElemental",
        "offensiveElementalMin",
        "offensiveElementalMax",
        "__petRrElemental",
        "__petRrAll",
        // Per-type proc-debuff slots the uptime-weighted
        // fold translates enemy `-X% defensive{Type}` values onto.
        "__procRrPhysical",
        "__procRrPierce",
        "__procRrFire",
        "__procRrCold",
        "__procRrLightning",
        "__procRrAether",
        "__procRrChaos",
        "__procRrLife",
        "__procRrPoison",
        "__procRrBleeding",
        // DoT, retaliation, weapon-pool, channel, and form fields.
        "skillChanceWeight",
        "duration",
        "timeBetweenAttacks",
        "skillActiveDuration",
        "skillActiveManaCost",
        // The pet TTL field feeds the pet
        // uptime model (skills.rs lifespan array).
        "spawnObjectsTimeToLive",
        // Gear retaliation slow-attack-speed riders
        // feed the survival attacker-CC channel (gd-survival cb_refs and
        // the synthesized gear-retaliation-slow breaker).
        "retaliationSlowAttackSpeedMin",
        "retaliationSlowAttackSpeedDurationMin",
        "retaliationSlowAttackSpeedChance",
        "onHitActivationChance",
        "skillChargeLevel",
        "skillChargeDuration",
        // charge-cycle fields: the maximum stored charge count and the
        // per-charge recharge time of cooldown-charge skills (Grenado,
        // Canister Bomb, Stun Jacks; +charges passives like Ulzuin's Chosen).
        "cooldownCharges",
        "cooldownChargeRechargeTime",
        "retaliationDamagePct",
        "retaliationTotalDamageModifier",
        "retaliationDamageMultModifier",
        "retaliationGlobalChance",
        "isPetDisplayable",
        // Clear/AoE metadata consumed by the skill parser
        // (crates/gd-model/src/skills.rs::clear_metadata).
        "projectileExplosionRadius",
        "explosionRadius",
        "skillTargetRadius",
        "skillProjectileNumber",
        "numProjectiles",
        "projectileFragmentsLaunchNumberMax",
        "sparkMaxNumber",
        "sparkChance",
        "offensivePierceRatioMin",
        "offensivePierceRatioMax",
        "skillProjectileTargetGroundOnly",
    ] {
        add(n);
    }
    // DoT fields per type: `offensiveSlow{Type}` damage per second, % damage,
    // and duration.
    for t in 0..damage::N_TYPES {
        let tn = damage::field_name(t as u8);
        for base in [
            format!("offensiveSlow{tn}Min"),
            format!("offensiveSlow{tn}Max"),
            format!("offensiveSlow{tn}Modifier"),
            format!("offensiveSlow{tn}DurationMin"),
            format!("offensiveSlow{tn}DurationModifier"),
        ] {
            add(&base);
        }
        // Retaliation fields per type.
        for base in [
            format!("retaliation{tn}Min"),
            format!("retaliation{tn}Max"),
            format!("retaliation{tn}Modifier"),
        ] {
            add(&base);
        }
    }
    // Addon slot-applicability flags read by the item db builder.
    for flag in crate::items::SLOT_FLAGS {
        add(flag);
    }
    // Sheet fields (charsheet::sheet_refs).
    for n in [
        "characterStrength",
        "characterStrengthModifier",
        "characterDexterity",
        "characterDexterityModifier",
        "characterIntelligence",
        "characterIntelligenceModifier",
        "characterLife",
        "characterLifeModifier",
        "characterLifeRegen",
        "characterLifeRegenModifier",
        "characterMana",
        "characterManaModifier",
        "characterManaRegen",
        "characterManaRegenModifier",
        "characterOffensiveAbility",
        "characterOffensiveAbilityModifier",
        "characterDefensiveAbility",
        "characterDefensiveAbilityModifier",
        "characterAttackSpeed",
        "characterAttackSpeedMaxModifier",
        "characterSpellCastSpeedMaxModifier",
        "characterRunSpeedModifier",
        "characterRunSpeedMaxModifier",
        "defensiveElementalResistance",
        "defensiveAllResistance",
        // defense inputs (charsheet::sheet_refs): life leech, absorbed
        // damage, dodge, crowd-control resistance, shield block. The
        // per-type CC fields are folded beside the generic value since
        // mech-defense.
        "offensiveLifeLeechMin",
        "offensiveLifeLeechMax",
        "offensiveLifeLeechChance",
        "damageAbsorption",
        "damageAbsorptionPercent",
        // Energy absorption is consumed as a survival defense input
        // (charsheet + PlayerDefense), mirroring damageAbsorptionPercent.
        "characterEnergyAbsorptionPercent",
        "characterDodgePercent",
        // `characterDeflectProjectile` is consumed by the survival model;
        // consumed by the survival model's circuit-breaker refs
        // (gd-survival cb_refs) and folds into the avoidance fraction beside
        // dodge; it was missing from this mirror of the read set.
        "characterDeflectProjectile",
        // The energy-reserve fields are consumed by the evaluator,
        // consumed by the evaluator (build.rs toggle_reserved), the rotation
        // scheduler's mana budget, and charsheet; only these four names were
        // missing from the mirror.
        "characterManaLimitReserve",
        "characterManaLimitReserveModifier",
        "characterManaLimitReserveReduction",
        "characterManaLimitReserveReductionModifier",
        "defensiveCrowdControl",
        "defensiveCrowdControlMaxResist",
        "defensiveStun",
        "defensiveFreeze",
        "defensiveKnockdown",
        "defensiveTrap",
        "defensivePetrify",
        "defensiveSleep",
        "defensiveBlock",
        "defensiveBlockChance",
        "blockRecoveryTime",
        "characterDefensiveBlockRecoveryReduction",
        // circuit breakers: the life-threshold trigger fields of
        // `Skill_PassiveOnLifeBuffSelf` records (Blast Shield, Arcane Will)
        // and the attacker-CC payload of on-hit defensive procs.
        "lifeMonitorPercent",
        "lifeMonitorCooldown",
        "thresholdDuration",
        "offensiveStunMin",
        "offensiveStunMax",
        "offensiveStunChance",
        "offensiveSlowAttackSpeedMin",
        "offensiveSlowAttackSpeedDurationMin",
        "offensiveFumbleMin",
        "offensiveFumbleDurationMin",
    ] {
        add(n);
    }
    read
}

/// Is this record one the typed model's extraction actually visits (the
/// skill, item, and devotion families it parses)? Monster and FX records are
/// excluded: fields on records the model never parses are a template-coverage
/// matter, not a parser-field gap.
fn model_visited(rec: &Record) -> bool {
    let t = rec.type_name.as_str();
    if crate::items::is_gear_type(t)
        || matches!(
            t,
            "ItemEnchantment" | "ItemRelic" | "LootRandomizer" | "LootRandomizerTable" | "ItemSet"
        )
    {
        return true;
    }
    rec.path.starts_with("records/skills/playerclass")
        || rec.path.starts_with("records/skills/itemskills")
        || rec.path.starts_with("records/skills/componentskills")
        || rec.path.starts_with("records/skills/classskills")
        || rec.path.starts_with("records/skills/devotion")
        || rec.path.starts_with("records/ui/skills/devotion")
}

/// Audit the fields of every model-visited record.
pub fn audit_fields(store: &Store) -> FieldAudit {
    let read = eval_read_set();
    gd_data::coverage::audit(
        store.records.values().filter(|r| model_visited(r)),
        |name| read.contains(name),
    )
}

/// Unclassified fields as (record path, field name), sorted: the fields with
/// no disposition that the development gate rejects.
pub fn unknown_fields(store: &Store) -> Vec<(String, String)> {
    audit_fields(store).unknown_records
}

/// Fields with an explicit unsupported disposition: inspected, meaningful,
/// and not consumed by the model (see
/// [`gd_data::coverage::KNOWN_UNSUPPORTED`]). The audit reports these as
/// known debt — field names, record counts, and example paths — instead of
/// failing the development tree.
pub fn unsupported_debt(audit: &FieldAudit) -> Vec<(String, usize, Vec<String>)> {
    audit
        .fields
        .iter()
        .filter(|(_, (support, _, _))| *support == gd_data::coverage::FieldSupport::Unsupported)
        .map(|(name, (_, count, _))| {
            let examples = audit
                .debt_records
                .iter()
                .filter(|(_, f)| f == name)
                .take(3)
                .map(|(path, _)| path.clone())
                .collect();
            (name.clone(), *count, examples)
        })
        .collect()
}

/// Development-mode rejection per the audit contract: consumed and
/// deliberately-ignored fields pass; explicitly-unsupported fields are
/// reported as debt but do not fail; unclassified fields (no disposition)
/// fail, naming every field. Release mode logs a warning per record path +
/// field name instead.
///
/// The error summarizes by field name (record count + example paths), the
/// same shape as the release warning: a sorted per-pair listing was
/// misleading because record paths sort by family, so the first entries all
/// came from one DBR family (the npcgear misdiagnosis).
pub fn reject_unknown(store: &Store) -> Result<(), String> {
    let audit = audit_fields(store);
    let debt = unsupported_debt(&audit);
    if !debt.is_empty() {
        eprintln!(
            "audit debt: {} explicitly unsupported field(s) not modeled (reported, not a failure):",
            debt.len()
        );
        for (name, count, examples) in &debt {
            eprintln!("  {name}: {count} records, e.g. {}", examples.join(", "));
        }
    }
    if audit.unknown_records.is_empty() {
        return Ok(());
    }
    let distinct: Vec<(&str, usize, Vec<&str>)> = audit
        .fields
        .iter()
        .filter(|(_, (support, _, _))| *support == gd_data::coverage::FieldSupport::Unclassified)
        .map(|(name, (_, count, _))| {
            let examples = audit
                .unknown_records
                .iter()
                .filter(|(_, f)| f == name)
                .take(3)
                .map(|(path, _)| path.as_str())
                .collect();
            (name.as_str(), *count, examples)
        })
        .collect();
    let pair_noun = if audit.unknown_records.len() == 1 {
        "pair"
    } else {
        "pairs"
    };
    let field_noun = if distinct.len() == 1 {
        "field"
    } else {
        "fields"
    };
    let mut out = format!(
        "unclassified fields on model-visited records ({} record-field {pair_noun}, {} distinct {field_noun}):\n",
        audit.unknown_records.len(),
        distinct.len()
    );
    for (name, count, examples) in distinct.iter().take(50) {
        out.push_str(&format!(
            "  {name}: {count} records, e.g. {}\n",
            examples.join(", ")
        ));
    }
    if distinct.len() > 50 {
        out.push_str(&format!(
            "  ... and {} more distinct fields\n",
            distinct.len() - 50
        ));
    }
    Err(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSupport {
    /// The template's mechanic is represented in the model's evaluation.
    Supported,
    /// Records of this template are parsed into the typed model when reached,
    /// but their game mechanic is not represented in evaluation.
    ParsedEvalUnsupported,
    /// The mechanic is partially represented (e.g. always-on stats folded,
    /// proc/channel/pet parts not).
    Partial,
    /// Not parsed for evaluation at all.
    Unsupported,
}

impl SkillSupport {
    pub fn label(self) -> &'static str {
        match self {
            SkillSupport::Supported => "supported",
            SkillSupport::ParsedEvalUnsupported => "parsed, evaluation unsupported",
            SkillSupport::Partial => "partial",
            SkillSupport::Unsupported => "unsupported",
        }
    }
}

/// Ordered skill-template classification. The first prefix match wins; a
/// template matching no rule is `unsupported`, so a new template introduced
/// by a game patch surfaces in the coverage report instead of being silently
/// classified.
const SKILL_RULES: &[(SkillSupport, &[&str])] = &[
    // Channeling: per-tick damage, channel rate, and per-second energy are
    // modeled. The v1.3 defensive-while-channeling stats are not
    // consumed (field-level coverage gaps remain listed).
    (
        SkillSupport::Supported,
        &[
            "Skill_AttackSpellBeam",
            "Skill_AttackSpellDrain",
            "SkillChanneled",
            "Skill_Channeler",
        ],
    ),
    (
        SkillSupport::Supported,
        &[
            // The `Skill_Attack*SpawnPet` templates deal their own attack
            // (generic attack path) AND summon a pet through the same
            // spawnObjects chain as `Skill_SpawnPet` (verified on Reap
            // Spirit's wraiths); the spawned pet's
            // damage evaluates in `pet_dps`. Must precede the generic
            // `Skill_Attack` prefix rule.
            "Skill_AttackProjectileSpawnPet",
            "Skill_AttackRadiusLightningSpawnPet",
            "Skill_AttackSpellChaosSpawnPet",
        ],
    ),
    // Pets: `Skill_TargetedSpawnPet` covers two subfamilies. Spawns whose
    // monster record is `Class = Pet` scale with pet bonuses and evaluate
    // end-to-end in `pet_dps` (briarthorn, hellhound, raven, skeletons,
    // manticore, blightbeast). Spawns whose monster record is
    // `Class = PetPlayerScaling` (Thermite Mines, Storm Totem, Blade Spirit,
    //...) inherit player stats by an unmodeled mechanism, so only their
    // debuff RR is extracted - the template stays partial until that
    // inheritance has evidence.
    (
        SkillSupport::ParsedEvalUnsupported,
        &[
            "Skill_SpawnMiniPet",
            "Skill_SpawnQuestPet",
            "Skill_SpawnMegalesiosSpirit",
            "Skill_SpawnPetMonster",
            "Skill_PetAttack",
        ],
    ),
    (SkillSupport::Supported, &["Skill_SpawnPet"]),
    // Must precede the generic `Skill_Targeted` rule.
    (SkillSupport::Partial, &["Skill_TargetedSpawnPet"]),
    (
        SkillSupport::Supported,
        &[
            "Skill_AttackProjectile",
            "Skill_AttackRadius",
            "Skill_AttackWave",
            "Skill_AttackWeapon",
            "Skill_AttackLine",
            "Skill_AttackChain",
            "Skill_AttackPattern",
            "Skill_AttackBuff",
            "Skill_AttackSpell",
            "Skill_MeleeAttack",
            "Skill_Targeted",
            "Skill_DispelMagic",
            "Skill_AttackInherent",
        ],
    ),
    (
        SkillSupport::Supported,
        &["Skill_WeaponPool_BasicAttack", "Skill_WeaponPool_Default"],
    ),
    (SkillSupport::Partial, &["Skill_WeaponPool"]),
    // WPS: the weapon-pool distribution with renormalized chances is
    // modeled.
    (SkillSupport::Supported, &["Skill_WPAttack"]),
    // Secondary skills fire from another skill or a pet. Per-activation
    // attack riders evaluate inside their
    // parent's hit (class_trees attaches them like tree modifiers), and the
    // PetModifier link nodes resolve to real stat arrays consumed by gear
    // pet bonuses and the pet pool. Everything else keeps a documented
    // reason: drop/orbiting/tether templates repeat on authored timers
    // (`projectilePeriod`, `timeBetweenAttacks`), fork-lightning rides the
    // default-attack trigger stream, on-kill radius needs a kill cadence,
    // buff-carrying secondaries need uptime semantics; RadiusLightning,
    // ChainBonus and TargetedSpawnPet are nonplayer-only in the installed
    // data.
    // Prefix shadowing guard: `SkillSecondary_AttackRadius` is a prefix of
    // `SkillSecondary_AttackRadiusLightning`, so the nonplayer-only
    // lightning family must classify before the rider rule below.
    (
        SkillSupport::ParsedEvalUnsupported,
        &["SkillSecondary_AttackRadiusLightning"],
    ),
    (
        SkillSupport::Supported,
        &[
            "SkillSecondary_PetModifier",
            // Per-activation attack riders (see class_trees).
            "SkillSecondary_AttackRadius",
            "SkillSecondary_ChainLightning",
            "SkillSecondary_AttackProjectileAreaEffect",
            "SkillSecondary_AttackProjectileRing",
        ],
    ),
    (
        SkillSupport::ParsedEvalUnsupported,
        &[
            "SkillSecondary_AttackProjectileDrop",
            "SkillSecondary_AttackProjectileOrbiting",
            "SkillSecondary_Tether",
            "SkillSecondary_ForkLightning",
            "SkillSecondary_OnKillAttackRadius",
            "SkillSecondary_BuffSelfDuration",
            "SkillSecondary_OnHitBuffRadius",
            "SkillSecondary_BuffAttackRadiusDuration",
            "SkillSecondary_ChainBonus",
            "SkillSecondary_AttackRadiusLightning",
            "SkillSecondary_TargetedSpawnPet",
            "SkillSecondary_PetSpawn",
            "SkillSecondary_Bonus",
            "SkillSecondary_BuffRadius",
            "SkillSecondary_BuffAttackRadiusDrop",
        ],
    ),
    // Unseen future secondary templates parse generically but have no
    // evaluation path yet; listing them here keeps them out of the
    // not-parsed `unsupported` bucket while staying visible per template in
    // the coverage report.
    (
        SkillSupport::ParsedEvalUnsupported,
        &["Skill_Secondary", "SkillSecondary", "SkillPetAttack"],
    ),
    // Procs: always-on parts fold into the sheet; expected uptime is not
    // modeled.
    (
        SkillSupport::Partial,
        &[
            "Skill_OnHit",
            "Skill_PassiveOnHit",
            "Skill_PassiveOnLife",
            "Skill_PassiveOnCrit",
            "Skill_OnDeath",
        ],
    ),
    // Buffs, toggles, passives, and their implementation records fold into
    // the character sheet.
    (
        SkillSupport::Supported,
        &["Skill_Buff", "Skill_Passive", "SkillBuff", "Skill_Disguise"],
    ),
    (
        SkillSupport::Supported,
        &[
            "Skill_Modifier",
            "Skill_ProjectileModifier",
            "Skill_MeleeModifierRadius",
            "Skill_Transmuter",
            "Skill_ProjectileTransmuter",
            "Skill_Mastery",
            "SkillTree",
        ],
    ),
    // Shapeshift: the form state (form stats, granted attack, uptime) is
    // modeled.
    (SkillSupport::Supported, &["Skill_Shapeshift"]),
    (
        SkillSupport::ParsedEvalUnsupported,
        &[
            "Skill_RefreshCooldown",
            "Skill_ChargePotion",
            "Skill_PotionContainer",
            "Skill_PotionModifier",
            "Skill_AttackPathCharge",
        ],
    ),
];

/// Classify a skill template (type_name) by the ordered rule table.
pub fn skill_template_support(type_name: &str) -> SkillSupport {
    for (support, prefixes) in SKILL_RULES {
        if prefixes.iter().any(|p| type_name.starts_with(p)) {
            return *support;
        }
    }
    SkillSupport::Unsupported
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_templates_classify_by_the_rule_table() {
        for (template, expected) in [
            ("Skill_AttackProjectile", SkillSupport::Supported),
            ("Skill_AttackProjectileBurst", SkillSupport::Supported),
            ("Skill_AttackSpell", SkillSupport::Supported),
            ("Skill_AttackWeapon", SkillSupport::Supported),
            ("Skill_AttackWeaponCharge", SkillSupport::Supported),
            ("Skill_Targeted", SkillSupport::Supported),
            ("Skill_DispelMagic", SkillSupport::Supported),
            ("Skill_BuffRadiusToggled", SkillSupport::Supported),
            ("Skill_BuffSelfDuration", SkillSupport::Supported),
            ("SkillBuff_Passive", SkillSupport::Supported),
            ("SkillBuff_DebufFreeze", SkillSupport::Supported),
            ("Skill_Passive", SkillSupport::Supported),
            ("Skill_Modifier", SkillSupport::Supported),
            ("Skill_Transmuter", SkillSupport::Supported),
            ("Skill_ProjectileTransmuter", SkillSupport::Supported),
            ("Skill_Mastery", SkillSupport::Supported),
            ("SkillTree", SkillSupport::Supported),
            ("Skill_WeaponPool_BasicAttack", SkillSupport::Supported),
            // WPS family, including the v1.3.0.x additions: the weapon-pool
            // distribution with renormalized chances is modeled.
            ("Skill_WPAttack", SkillSupport::Supported),
            ("Skill_WPAttack_Radius", SkillSupport::Supported),
            ("Skill_WPAttack_BasicAttack", SkillSupport::Supported),
            ("Skill_WPAttack_AttackWave", SkillSupport::Supported),
            ("Skill_WPAttack_RadialCrit", SkillSupport::Supported),
            // Channeling: per-tick damage, channel rate, per-second energy.
            ("Skill_Channeler", SkillSupport::Supported),
            ("SkillChanneled", SkillSupport::Supported),
            ("Skill_AttackSpellBeam", SkillSupport::Supported),
            ("Skill_AttackSpellDrain", SkillSupport::Supported),
            // Pets: pet-scaling spawns are modeled; the other spawn families
            // and the default pet attack remain parsed only.
            ("Skill_SpawnPet", SkillSupport::Supported),
            ("Skill_AttackSpellChaosSpawnPet", SkillSupport::Supported),
            ("Skill_AttackProjectileSpawnPet", SkillSupport::Supported),
            (
                "Skill_AttackRadiusLightningSpawnPet",
                SkillSupport::Supported,
            ),
            ("Skill_SpawnPetMonster", SkillSupport::ParsedEvalUnsupported),
            ("Skill_SpawnMiniPet", SkillSupport::ParsedEvalUnsupported),
            // The engine-default pet attack shape stays parsed-only: it is
            // unreferenced in the installed data (pets evaluate through
            // their authored attack chains).
            ("Skill_PetAttack", SkillSupport::ParsedEvalUnsupported),
            ("Skill_TargetedSpawnPet", SkillSupport::Partial),
            // Shapeshift form state is modeled.
            ("Skill_Shapeshift", SkillSupport::Supported),
            // Charge mechanics are evaluated as generic weapon skills.
            ("Skill_WeaponPool_ChargedFinale", SkillSupport::Partial),
            ("Skill_WeaponPool_ChargedScaling", SkillSupport::Partial),
            // Procs.
            ("Skill_OnHitAttackRadius", SkillSupport::Partial),
            ("Skill_PassiveOnLifeBuffSelf", SkillSupport::Partial),
            ("Skill_OnHit", SkillSupport::Partial),
            // Everything else is unsupported.
            ("Skill_MonsterGenerator", SkillSupport::Unsupported),
            ("Skill_TurretFireControl", SkillSupport::Unsupported),
            ("Skill_Evade", SkillSupport::Unsupported),
            ("Skill_Move", SkillSupport::Unsupported),
            ("Skill_Kick", SkillSupport::Unsupported),
            ("Skill_CharonGeysers", SkillSupport::Unsupported),
            ("Skill_DefensiveGround", SkillSupport::Unsupported),
            ("Skill_Activated_Suicide", SkillSupport::Unsupported),
            ("Skill_GiveBonus", SkillSupport::Unsupported),
            ("Skill_AttackTelekinesis", SkillSupport::Unsupported),
            ("Skill_E3FauxAttack", SkillSupport::Unsupported),
        ] {
            assert_eq!(skill_template_support(template), expected, "{template}");
        }
    }

    /// Census: every SkillSecondary_*/Skill_PetAttack template in the loaded
    /// root and expansion databases, with its record count and required
    /// classification. A new game patch adding a template fails this test
    /// loudly, forcing a conscious classification.
    #[test]
    fn secondary_template_census_matches_the_classification() {
        let census: &[(&str, usize, SkillSupport)] = &[
            ("SkillSecondary_PetModifier", 337, SkillSupport::Supported),
            (
                "SkillSecondary_BuffSelfDuration",
                23,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_AttackProjectileAreaEffect",
                18,
                SkillSupport::Supported,
            ),
            (
                "SkillSecondary_Tether",
                14,
                SkillSupport::ParsedEvalUnsupported,
            ),
            ("SkillSecondary_AttackRadius", 13, SkillSupport::Supported),
            (
                "SkillSecondary_AttackProjectileRing",
                12,
                SkillSupport::Supported,
            ),
            (
                "SkillSecondary_AttackRadiusLightning",
                11,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_TargetedSpawnPet",
                20,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_ChainBonus",
                10,
                SkillSupport::ParsedEvalUnsupported,
            ),
            ("SkillSecondary_ChainLightning", 4, SkillSupport::Supported),
            (
                "SkillSecondary_AttackProjectileDrop",
                4,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_AttackProjectileOrbiting",
                3,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_OnHitBuffRadius",
                3,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_OnKillAttackRadius",
                3,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_BuffAttackRadiusDuration",
                3,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_ForkLightning",
                2,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_PetSpawn",
                2,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_Bonus",
                1,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_BuffRadius",
                1,
                SkillSupport::ParsedEvalUnsupported,
            ),
            (
                "SkillSecondary_BuffAttackRadiusDrop",
                1,
                SkillSupport::ParsedEvalUnsupported,
            ),
            ("Skill_PetAttack", 1, SkillSupport::ParsedEvalUnsupported),
        ];
        // The rider families + PetModifier carry the supported label; the
        // rest stay parsed-eval-unsupported with documented reasons.
        let mut supported = (0usize, 0usize);
        let mut unsupported = (0usize, 0usize);
        for (template, count, expected) in census {
            assert_eq!(skill_template_support(template), *expected, "{template}");
            match expected {
                SkillSupport::Supported => {
                    supported.0 += 1;
                    supported.1 += count;
                }
                SkillSupport::ParsedEvalUnsupported => {
                    unsupported.0 += 1;
                    unsupported.1 += count;
                }
                _ => panic!("unexpected classification in census"),
            }
        }
        assert_eq!(supported, (5, 384), "supported templates / records");
        assert_eq!(unsupported, (16, 102), "unsupported templates / records");
    }

    #[test]
    fn eval_read_set_contains_the_damage_families() {
        let read = eval_read_set();
        assert!(read.contains("offensivePhysicalMin"));
        assert!(read.contains("offensiveLightningModifier"));
        assert!(read.contains("defensiveFire"));
        assert!(read.contains("defensiveAetherMaxResist"));
        // Vitality damage fields use the GD name "Life".
        assert!(read.contains("offensiveLifeReductionPercent"));
        assert!(read.contains("offensiveTotalResistanceReductionAbsolute"));
        assert!(read.contains("defensiveAllResistance"));
        assert!(read.contains("characterLife"));
        assert!(read.contains("defensiveAbsorptionModifier"));
        assert!(read.contains("__petRrElemental"));
        // Addon slot-applicability flags are read by the item db builder.
        assert!(read.contains("ranged1h"));
        assert!(read.contains("sword2h"));
    }

    #[test]
    fn eval_read_set_contains_the_survival_and_energy_inputs() {
        // These fields are already consumed by the model but were missing
        // consumes but the audit mirror lacked.
        let read = eval_read_set();
        // Projectile deflect folds into the survival avoidance fraction
        // (gd-survival cb_refs) beside dodge.
        assert!(read.contains("characterDeflectProjectile"));
        // The energy-reserve family is consumed by the evaluator's toggle
        // budget, the rotation mana model, and charsheet.
        assert!(read.contains("characterManaLimitReserve"));
        assert!(read.contains("characterManaLimitReserveModifier"));
        assert!(read.contains("characterManaLimitReserveReduction"));
        assert!(read.contains("characterManaLimitReserveReductionModifier"));
        // Pet TTL feeds the pet uptime model.
        assert!(read.contains("spawnObjectsTimeToLive"));
    }

    #[test]
    fn classify_disposes_the_family_11_truth_fix_fields() {
        use gd_data::coverage::{FieldSupport, classify_field};
        let read = eval_read_set();
        let is_read = |n: &str| read.contains(n);
        fn no_name(_: &str) -> bool {
            false
        }
        assert_eq!(
            classify_field("characterDeflectProjectile", is_read),
            FieldSupport::Supported
        );
        assert_eq!(
            classify_field("instantCast", is_read),
            FieldSupport::Supported
        );
        assert_eq!(
            classify_field("characterManaLimitReserve", is_read),
            FieldSupport::Supported
        );
        assert_eq!(
            classify_field("spawnObjectsTimeToLive", is_read),
            FieldSupport::Supported
        );
        // The bonus-damage pool prefix covers the translated flats and their
        // chance gate.
        assert_eq!(
            classify_field("offensiveBonusPhysicalMin", is_read),
            FieldSupport::Supported
        );
        assert_eq!(
            classify_field("offensiveBonusPhysicalChance", is_read),
            FieldSupport::Supported
        );
        // Dispositioned debt stays visible rather than unclassified.
        assert_eq!(
            classify_field("refreshCooldownTrigger", no_name),
            FieldSupport::Unsupported
        );
        assert_eq!(
            classify_field("offensiveStunXOR", no_name),
            FieldSupport::Unsupported
        );
        assert_eq!(
            classify_field("racialBonusRace", no_name),
            FieldSupport::Unsupported
        );
        assert_eq!(classify_field("minLevel", no_name), FieldSupport::Ignored);
        assert_eq!(
            classify_field("waveDistance", no_name),
            FieldSupport::Ignored
        );
    }

    fn store_with(recs: Vec<Record>) -> crate::store::Store {
        crate::store::Store {
            records: recs.into_iter().map(|r| (r.path.clone(), r)).collect(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        }
    }

    use gd_data::coverage::classify_field;
    use gd_data::record::{Field, FieldValue};

    fn record(path: &str, type_name: &str, fields: Vec<Field>) -> Record {
        Record {
            path: path.to_string(),
            type_name: type_name.to_string(),
            fields,
        }
    }

    fn field(name: &str, values: Vec<FieldValue>) -> Field {
        Field {
            name: name.to_string(),
            values,
        }
    }

    #[test]
    fn unknown_fields_are_rejected_and_consumed_ones_are_not() {
        // A record carrying an unclassified field must be rejected by name.
        let store = store_with(vec![record(
            "records/items/gearhead/test.dbr",
            "ArmorProtective_Head",
            vec![field("defensiveStunMax", vec![FieldValue::Float(3.0)])],
        )]);
        let err = reject_unknown(&store).unwrap_err();
        assert!(err.contains("defensiveStunMax"), "{err}");
        assert!(err.contains("gearhead/test.dbr"), "{err}");

        // Consumed and deliberately-ignored fields pass.
        let ok = store_with(vec![record(
            "records/items/gearhead/test.dbr",
            "ArmorProtective_Head",
            vec![
                field("defensiveFire", vec![FieldValue::Float(30.0)]),
                field("physicsMass", vec![FieldValue::Float(1.0)]),
                field("head", vec![FieldValue::Float(1.0)]),
            ],
        )]);
        assert!(reject_unknown(&ok).is_ok());
    }

    #[test]
    fn field_classification_translates_offensive_base_and_retains_links() {
        let read = eval_read_set();
        // offensiveBase{X} maps onto offensive{X} for the read check.
        assert_eq!(
            classify_field("offensiveBaseFireMin", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        // Life leech/vitality fields map onto "Life"; an unconsumed base
        // (CC damage) has no read counterpart and stays unclassified.
        assert_eq!(
            classify_field("offensiveBaseLifeMax", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        assert_eq!(
            classify_field("offensiveBaseConfusionMax", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Unclassified
        );
        // Fields with no disposition anywhere stay unclassified; noise fields
        // are ignored. defensiveCrowdControl is folded on the sheet and
        // classified Supported; the survival model stopped consuming it
        // but the Supported class stands.
        assert_eq!(
            classify_field("defensiveCrowdControl", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        assert_eq!(
            classify_field("blockRecoveryTime", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        assert_eq!(
            classify_field("characterDefensiveBlockRecoveryReduction", |n| read
                .contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        assert_eq!(
            classify_field("physicsFriction", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Ignored
        );
    }

    #[test]
    fn npcgear_field_dispositions_after_mech_defense() {
        let read = eval_read_set();
        // Armor weight class is display metadata (armor appearance set);
        // deliberately ignored, like the mesh fields around it.
        assert_eq!(
            classify_field("armorClassification", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Ignored
        );
        // Energy absorption appeared on playerclass skills and player gear
        // as explicit unsupported debt until energy absorption was consumed
        // it as a survival defense input mirroring damageAbsorptionPercent;
        // it is supported through the model read set now.
        assert_eq!(
            classify_field("characterEnergyAbsorptionPercent", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
    }

    /// The six per-type crowd-control resists
    /// (`defensiveStun` … `defensiveSleep`) fold beside the generic
    /// `defensiveCrowdControl` value (charsheet::sheet_refs, survival
    /// defense), so they are consumed — previously unclassified audit debt.
    #[test]
    fn per_type_crowd_control_fields_are_consumed() {
        let read = eval_read_set();
        for name in [
            "defensiveStun",
            "defensiveFreeze",
            "defensiveKnockdown",
            "defensiveTrap",
            "defensivePetrify",
            "defensiveSleep",
        ] {
            assert_eq!(
                classify_field(name, |n| read.contains(n)),
                gd_data::coverage::FieldSupport::Supported,
                "{name}"
            );
        }
    }

    /// The audit contract, one state at a time: consumed and deliberately
    /// ignored fields pass; an unclassified field (no disposition) fails by
    /// name. Explicitly unsupported fields remain visible in the debt report
    /// and do not fail the audit.
    #[test]
    fn the_audit_contract_maps_every_disposition_to_its_outcome() {
        // Consumed + deliberately ignored: OK.
        let pass = store_with(vec![record(
            "records/items/gearhead/test.dbr",
            "ArmorProtective_Head",
            vec![
                field("defensiveFire", vec![FieldValue::Float(30.0)]),
                field("physicsMass", vec![FieldValue::Float(1.0)]),
            ],
        )]);
        assert!(reject_unknown(&pass).is_ok());

        // The formerly-debt field is consumed now: no unsupported debt, and
        // the audit passes on a record carrying it.
        let former_debt = store_with(vec![record(
            "records/skills/playerclass04/passive1.dbr",
            "Skill_Passive",
            vec![field(
                "characterEnergyAbsorptionPercent",
                vec![FieldValue::Float(25.0)],
            )],
        )]);
        assert!(unsupported_debt(&audit_fields(&former_debt)).is_empty());
        assert_eq!(
            audit_fields(&former_debt).unknown_records.len(),
            0,
            "consumed, not unclassified"
        );
        assert!(reject_unknown(&former_debt).is_ok());

        // Unclassified: FAILURE, naming the field.
        let unclassified = store_with(vec![record(
            "records/items/gearhead/test.dbr",
            "ArmorProtective_Head",
            vec![field("defensiveStunMax", vec![FieldValue::Float(3.0)])],
        )]);
        let err = reject_unknown(&unclassified).unwrap_err();
        assert!(err.contains("defensiveStunMax"), "{err}");
        assert!(err.contains("1 record-field pair"), "{err}");
        assert!(err.contains("1 distinct field"), "{err}");
        assert!(!err.contains("characterEnergyAbsorptionPercent"), "{err}");
    }

    /// The contract states come straight out of the classifier: consumed,
    /// deliberately ignored, explicitly unsupported (known debt), and
    /// unclassified (fall-through — no disposition exists). Unsupported
    /// fields are listed debt and remain visible without failing the audit.
    #[test]
    fn classify_field_returns_each_contract_state() {
        let read = eval_read_set();
        assert_eq!(
            classify_field("defensiveFire", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        assert_eq!(
            classify_field("physicsMass", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Ignored
        );
        // Consumed by the model.
        assert_eq!(
            classify_field("characterEnergyAbsorptionPercent", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Supported
        );
        // The debt list classifies listed fields as Unsupported even when
        // nothing reads them.
        assert!(!gd_data::coverage::KNOWN_UNSUPPORTED.is_empty());
        assert_eq!(
            classify_field("refreshCooldownTrigger", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Unsupported
        );
        for name in [
            "aetherDamageQualifier",
            "bleedingDamageQualifier",
            "coldDamageQualifier",
            "chaosDamageQualifier",
            "defensiveConvert",
            "elementalDamageQualifier",
            "fireDamageQualifier",
            "lightningDamageQualifier",
            "lifeDamageQualifier",
            "modifierPotency",
            "negativeDamageMult",
            "offensiveConvertMin",
            "physicalDamageQualifier",
            "pierceDamageQualifier",
            "poisonDamageQualifier",
            "purity",
        ] {
            assert_eq!(
                classify_field(name, |n| read.contains(n)),
                gd_data::coverage::FieldSupport::Unsupported,
                "installed-build field must remain explicit audit debt: {name}"
            );
        }
        // Direct offensive modifier chances use a separate route. Their DoT
        // siblings do not use this route and remain unsupported.
        for name in [
            "offensiveSlowBleedingModifierChance",
            "offensiveSlowColdModifierChance",
            "offensiveSlowFireModifierChance",
            "offensiveSlowLightningModifierChance",
            "offensiveSlowPhysicalModifierChance",
            "offensiveSlowPoisonModifierChance",
        ] {
            assert_eq!(
                classify_field(name, |n| read.contains(n)),
                gd_data::coverage::FieldSupport::Unsupported,
                "DoT modifier chance field must remain unsupported: {name}"
            );
        }
        for name in [
            "skillComboChargeLevel",
            "skillComboChargeDuration",
            "skillComboChargeMultipliers",
            "skillComboChargeSpendReduction",
        ] {
            assert_eq!(
                classify_field(name, |n| read.contains(n)),
                gd_data::coverage::FieldSupport::Unsupported,
                "combo-charge metadata must remain unsupported: {name}"
            );
        }
        assert_eq!(
            classify_field("defensiveStunMax", |n| read.contains(n)),
            gd_data::coverage::FieldSupport::Unclassified
        );
    }

    #[test]
    fn installed_build_residual_fields_are_visible_as_unsupported_debt() {
        let names = [
            "aetherDamageQualifier",
            "bleedingDamageQualifier",
            "coldDamageQualifier",
            "chaosDamageQualifier",
            "defensiveConvert",
            "elementalDamageQualifier",
            "fireDamageQualifier",
            "lightningDamageQualifier",
            "lifeDamageQualifier",
            "modifierPotency",
            "negativeDamageMult",
            "offensiveConvertMin",
            "physicalDamageQualifier",
            "pierceDamageQualifier",
            "poisonDamageQualifier",
            "purity",
        ];
        let fields = names
            .iter()
            .map(|name| field(name, vec![FieldValue::Float(0.0)]))
            .collect();
        let audit = audit_fields(&store_with(vec![record(
            "records/skills/playerclass04/residual.dbr",
            "Skill_Passive",
            fields,
        )]));
        assert!(audit.unknown_records.is_empty());
        let debt = unsupported_debt(&audit);
        assert_eq!(debt.len(), names.len());
        for name in names {
            assert!(
                debt.iter()
                    .any(|(field, count, _)| field == name && *count == 1),
                "missing explicit debt for {name}"
            );
        }
        assert!(
            reject_unknown(&store_with(vec![record(
                "records/skills/playerclass04/residual.dbr",
                "Skill_Passive",
                names
                    .iter()
                    .map(|name| field(name, vec![FieldValue::Float(0.0)]))
                    .collect(),
            )]))
            .is_ok()
        );
    }

    /// The audit boundary is per-field classification, not a record-family
    /// carve-out: npcgear records are gear-typed and model-visited, so an
    /// unclassified field on one is rejected, while a record whose fields are
    /// all consumed, deliberately ignored, or explicitly unsupported passes.
    /// This locks the boundary the 2026-08-11 update tripped over: npcgear
    /// must not be excluded from the strict audit as a family, because its
    /// records can reach the item pool.
    #[test]
    fn npcgear_stays_under_the_strict_audit_by_field_classification() {
        let bad = store_with(vec![record(
            "records/creatures/npcs/npcgear/npc_head_test.dbr",
            "ArmorProtective_Head",
            vec![field("defensiveStunMax", vec![FieldValue::Float(3.0)])],
        )]);
        let err = reject_unknown(&bad).unwrap_err();
        assert!(err.contains("defensiveStunMax"), "{err}");
        assert!(err.contains("npc_head_test.dbr"), "{err}");

        let ok = store_with(vec![record(
            "records/creatures/npcs/npcgear/npc_head_test.dbr",
            "ArmorProtective_Head",
            vec![
                field("armorClassification", vec![FieldValue::Str("Light".into())]),
                field("defensiveFire", vec![FieldValue::Float(30.0)]),
                field("physicsMass", vec![FieldValue::Float(1.0)]),
                field(
                    "characterEnergyAbsorptionPercent",
                    vec![FieldValue::Float(25.0)],
                ),
            ],
        )]);
        assert!(reject_unknown(&ok).is_ok());
    }

    /// The development-mode gate: a data load must not leave any unclassified
    /// field on a model-visited record. This test is compiled out of release
    /// builds (where unclassified fields are warnings); in development builds
    /// it fails, listing every field with no disposition, until each gap is
    /// closed by classification or by an explicit unsupported disposition.
    /// Every field pair is dispositioned: the inspected-and-declined
    /// clusters are explicit debt (reported, not failing), and the only
    /// acceptable residual is the documented unknown-semantics set below
    /// (fields needing live/binary evidence before they can be disposed).
    #[cfg(debug_assertions)]
    #[test]
    fn dev_mode_rejects_unknown_fields_on_installed_data_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = crate::store::load_model_store(&game_dir).expect("model store loads");
        let audit = audit_fields(&store);
        assert!(
            !unsupported_debt(&audit).is_empty(),
            "family 11 debt clusters are reported"
        );
        let unexpected: Vec<&str> = audit.unknown_fields().collect();
        assert!(
            unexpected.is_empty(),
            "unclassified fields remain after explicit dispositions: {unexpected:?}"
        );
    }
}
