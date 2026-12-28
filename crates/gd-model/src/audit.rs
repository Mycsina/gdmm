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
/// same shape as the release warning. A per-pair listing is misleading
/// because record paths sort by family and can make one DBR family dominate
/// the first entries.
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
    // `Class = PetPlayerScaling` (e.g. Thermite Mines) with supported
    // placement payloads use the player's damage pools. Their authored
    // debuff RR is modeled as well. The template stays partial for other
    // actor behaviors and approximate contact and uptime.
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
