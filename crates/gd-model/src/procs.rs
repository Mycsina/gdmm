//! Shared proc machinery for devotion stars and item-granted skills.
//!
//! One representation (`ProcSkill`) and one binding/evaluation path serve
//! both sources: devotion stars (`records/skills/devotion/*_skill.dbr`) and
//! item-granted auto-cast skills (`itemSkillName` + `itemSkillAutoController`
//! on gear, affixes, addons, relic bonuses, and set tiers). The M23-A1 rule:
//! granted skills enter the same skill/proc/event machinery as native skills
//! whenever mechanically equivalent; everything else is explicitly flagged
//! with record, mechanic, expected relevance, and reason.

use std::collections::HashMap;

use crate::skills::{Skill, is_active_skill, is_toggle_skill};
use crate::store::Store;
use crate::vocab::{SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// The data-driven auto-cast trigger set. The controller records
/// (`records/controllers/itemskills/cast_@*.dbr`) carry the authoritative
/// `triggerType` field; the filename is only the fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcTrigger {
    /// `AttackEnemy`: fires when the player attacks an enemy.
    OnAttack,
    /// `AttackEnemyCrit`: fires when the player critically attacks.
    OnCrit,
    /// `HitByEnemy`: fires when the player is hit by an enemy.
    HitTaken,
    /// `HitByMelee`: fires when the player is hit by a melee attack.
    HitTakenMelee,
    /// `HitByProjectile`: fires when the player is hit by a projectile.
    HitTakenProjectile,
    /// `HitByCrit`: fires when the player is critically hit.
    HitTakenCrit,
    /// `Block`: fires when the player blocks.
    OnBlock,
    /// `OnKill`: fires when the player kills an enemy.
    OnKill,
    /// `LowHealth`: fires below a health threshold.
    LowHealth,
    /// `LowMana`: fires below a mana threshold.
    LowMana,
    /// `CastBuff`: fires when the player casts a buff.
    OnCastBuff,
    /// `OnEquip`: fires once on equip.
    OnEquip,
    /// A trigger the parser could not classify (unknown pattern).
    Other,
}

impl ProcTrigger {
    /// Map the controller record's `triggerType` field value.
    pub fn from_trigger_type(s: &str) -> Option<ProcTrigger> {
        Some(match s {
            "AttackEnemy" => ProcTrigger::OnAttack,
            "AttackEnemyCrit" => ProcTrigger::OnCrit,
            "HitByEnemy" => ProcTrigger::HitTaken,
            "HitByMelee" => ProcTrigger::HitTakenMelee,
            "HitByProjectile" => ProcTrigger::HitTakenProjectile,
            "HitByCrit" => ProcTrigger::HitTakenCrit,
            "Block" => ProcTrigger::OnBlock,
            "OnKill" => ProcTrigger::OnKill,
            "LowHealth" => ProcTrigger::LowHealth,
            "LowMana" => ProcTrigger::LowMana,
            "CastBuff" => ProcTrigger::OnCastBuff,
            "OnEquip" => ProcTrigger::OnEquip,
            _ => return None,
        })
    }

    /// Triggers that fire on the rotation's own cast stream (the scheduler
    /// can bind them to the skill maximizing their expected rate).
    pub fn is_bindable(self) -> bool {
        matches!(self, ProcTrigger::OnAttack | ProcTrigger::OnCrit)
    }

    /// The filename-convention fallback: `cast_@<target><trigger>_<chance>%.dbr`.
    fn from_filename(path: &str) -> Option<(ProcTrigger, f32)> {
        let base = path.rsplit('/').next()?.trim_end_matches(".dbr");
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
            // The tooltip convention ("20% Chance when Hit") and the
            // controller records agree: `onanyhit` fires when the PLAYER is
            // hit (HitByEnemy), not on the player's outgoing hits.
            ProcTrigger::HitTaken
        } else if body.contains("onattack") {
            ProcTrigger::OnAttack
        } else if body.contains("onblock") {
            ProcTrigger::OnBlock
        } else if body.contains("onkill") {
            ProcTrigger::OnKill
        } else if body.contains("onmeleehit") {
            ProcTrigger::HitTakenMelee
        } else if body.contains("onprojectilehit") {
            ProcTrigger::HitTakenProjectile
        } else if body.contains("onhitcritical") {
            ProcTrigger::HitTakenCrit
        } else if body.contains("%health") || body.contains("lowhealth") {
            ProcTrigger::LowHealth
        } else if body.contains("lowmana") {
            ProcTrigger::LowMana
        } else if body.contains("oncastbuff") {
            ProcTrigger::OnCastBuff
        } else if body.contains("onequip") {
            ProcTrigger::OnEquip
        } else {
            ProcTrigger::Other
        };
        Some((trigger, chance))
    }

    /// Human label for reports ("on attack", "when hit", ...).
    pub fn label(self) -> &'static str {
        match self {
            ProcTrigger::OnAttack => "on attack",
            ProcTrigger::OnCrit => "on critical attack",
            ProcTrigger::HitTaken => "when hit",
            ProcTrigger::HitTakenMelee => "when melee-hit",
            ProcTrigger::HitTakenProjectile => "when projectile-hit",
            ProcTrigger::HitTakenCrit => "when critically hit",
            ProcTrigger::OnBlock => "on block",
            ProcTrigger::OnKill => "on kill",
            ProcTrigger::LowHealth => "at low health",
            ProcTrigger::LowMana => "at low mana",
            ProcTrigger::OnCastBuff => "on buff cast",
            ProcTrigger::OnEquip => "on equip",
            ProcTrigger::Other => "unparsed trigger",
        }
    }
}

/// Parse an auto-cast controller path. The controller record's own
/// `triggerType` and `chanceToRun` fields are authoritative; the filename
/// convention is the fallback for records the store cannot resolve or that
/// lack the typed fields (mods).
pub fn parse_controller(store: &Store, path: &str) -> Option<(ProcTrigger, f32)> {
    if let Some(rec) = store.get(path) {
        let trigger = rec
            .fields
            .iter()
            .find(|f| f.name == "triggerType")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => ProcTrigger::from_trigger_type(s),
                    _ => None,
                })
            });
        let chance = rec
            .fields
            .iter()
            .find(|f| f.name == "chanceToRun")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
            });
        if let (Some(t), Some(c)) = (trigger, chance) {
            return Some((t, c));
        }
    }
    ProcTrigger::from_filename(path)
}

/// The rotation model of one auto-cast skill (devotion star or item grant):
/// its trigger, activation chance, internal cooldown, and buff window, plus
/// the skill's level-`level` stats (the per-trigger payload the rotation
/// scheduler evaluates on the action stream).
#[derive(Debug, Clone)]
pub struct ProcSkill {
    /// The skill record path (star or item-granted skill).
    pub skill: String,
    pub trigger: ProcTrigger,
    /// Per-trigger activation chance in percent (from the controller).
    pub chance: f32,
    /// Proc internal cooldown in seconds (`skillCooldownTime`), 0 when none.
    pub icd: f32,
    /// Duration in seconds of the proc's buff/debuff window
    /// (`skillActiveDuration` on the skill or its linked buff record at the
    /// granted level), 0 for instantaneous damage procs.
    pub duration: f32,
    /// The linked buff record's stats at the granted level (buff procs),
    /// reported by the rotation ledger but never folded into the character
    /// base.
    pub buff_stats: Vec<SparseStat>,
    /// The skill's own stats at the granted level: the per-trigger damage
    /// payload.
    pub damage_stats: Vec<SparseStat>,
    /// The skill record's template name.
    pub type_name: String,
    /// Whether the skill carries an attack payload (damage/weapon-damage
    /// fields), distinguishing damage procs from pure stat/buff procs.
    pub has_damage: bool,
    /// The skill's granted level (item grants; devotion stars are level 1).
    pub level: u8,
}

/// The granted-skill classes the evaluator routes onto the existing
/// machinery (mirrors the native-skill treatment per class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantClass {
    /// `itemSkillAutoController` present: the skill is an auto-cast proc,
    /// evaluated through the shared proc/binding machinery.
    AutoProc,
    /// Weapon-pool attack (`Skill_WPAttack*` / `Skill_WeaponPool*`): fires
    /// on default weapon attacks; evaluated through the attack-mix machinery
    /// when the main skill is itself a weapon-pool main.
    Wps,
    /// Toggled buff: folds into the character base like a native toggle.
    Toggle,
    /// Pressable active skill: rotation-scheduled and button-counted like a
    /// native active.
    Pressable,
    /// `Skill_PassiveOnLifeBuffSelf`: activates below a life threshold;
    /// native-equivalent treatment (inactive at full health).
    LowHealthBuff,
    /// Permanent passive/buff/on-hit: folds into the character base like a
    /// native permanent skill.
    Passive,
    /// No native-equivalent class.
    Other,
}

impl GrantClass {
    /// Whether the class folds its stats into the character base (the game
    /// sheet) like the equivalent native skills.
    pub fn folds_into_base(self) -> bool {
        matches!(self, GrantClass::Toggle | GrantClass::Passive)
    }

    /// Whether the class is rotation-scheduled like a native pressable.
    pub fn is_pressable(self) -> bool {
        matches!(self, GrantClass::Pressable)
    }

    pub fn label(self) -> &'static str {
        match self {
            GrantClass::AutoProc => "auto-cast proc",
            GrantClass::Wps => "weapon-pool attack",
            GrantClass::Toggle => "toggled buff",
            GrantClass::Pressable => "pressable active skill",
            GrantClass::LowHealthBuff => "low-health trigger buff",
            GrantClass::Passive => "permanent passive/buff",
            GrantClass::Other => "unclassified skill",
        }
    }
}

/// The template-family label of an unclassified granted skill (the residual
/// grant classes the evaluator does not model). Native skills of these
/// families get the same no-fold treatment, so the label names the mechanic
/// for the explicit-unsupported report.
pub fn family_label(type_name: &str) -> &'static str {
    if type_name.starts_with("Skill_PassiveOnHit") {
        "self-triggering on-hit buff proc (no auto-cast controller; the model \
         does not fold or schedule native skills of this template either)"
    } else if type_name == "Skill_PassiveDualWieldWeapon" {
        "dual-wield capability passive (item-side dual-wield flags are modeled; \
         the skill's own stats are not folded)"
    } else {
        "no native-equivalent class; stats not folded"
    }
}

/// Classify a granted skill by its record template, mirroring how the
/// evaluator treats the equivalent native families.
pub fn grant_class(skill: &Skill) -> GrantClass {
    let t = skill.type_name.as_str();
    if t == "Skill_PassiveOnLifeBuffSelf" {
        return GrantClass::LowHealthBuff;
    }
    if is_toggle_skill(t) {
        return GrantClass::Toggle;
    }
    if t.starts_with("Skill_WPAttack") || t.starts_with("Skill_WeaponPool") {
        return GrantClass::Wps;
    }
    // The permanent-sheet families (mirrors the evaluator's
    // `is_permanent_sheet_skill`): always-on passives, buffs, on-hits.
    if t == "Skill_Passive"
        || t.starts_with("Skill_Buff")
        || t.starts_with("Skill_Disguise")
        || t.starts_with("Skill_OnHit")
    {
        return GrantClass::Passive;
    }
    if is_active_skill(t) || t == "Skill_SpawnPet" {
        // `Skill_SpawnPet` matches the button classifier's pressable
        // summon family (`Skill_TargetedSpawnPet` is already an active
        // skill); granted summons are buttons in-game exactly like native
        // summons.
        return GrantClass::Pressable;
    }
    GrantClass::Other
}

/// Whether a skill record carries an attack payload: flat damage
/// (`offensive{Type}Min/Max`, `offensiveElemental{Min/Max}`, single-value
/// `offensive{Type}`), weapon-damage percent, or a DoT
/// (`offensiveSlow{Type}Min/Max`).
pub fn has_damage_payload(rec: &Record) -> bool {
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

fn numeric_values(f: &gd_data::record::Field) -> Vec<f32> {
    f.values
        .iter()
        .filter_map(|v| match v {
            FieldValue::Float(x) => Some(*x),
            FieldValue::UInt(u) => Some(*u as f32),
            FieldValue::Str(_) => None,
        })
        .collect()
}

/// Level-indexed sparse stats of a record, following the class-skill
/// parser's convention: multi-entry arrays are indexed by level (level 1 =
/// first entry), single-entry arrays are constants applied at every level.
pub fn stats_at_level(rec: &Record, vocab: &mut StatVocab, level: u8) -> Vec<SparseStat> {
    let mut buckets: Vec<HashMap<u16, f32>> = Vec::new();
    for f in &rec.fields {
        let values = numeric_values(f);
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
    let idx = (level as usize)
        .saturating_sub(1)
        .min(buckets.len().saturating_sub(1));
    let mut out: Vec<SparseStat> = buckets
        .get(idx)
        .map(|m| m.iter().map(|(&i, &v)| (i, v)).collect())
        .unwrap_or_default();
    out.sort_unstable_by_key(|&(i, _)| i);
    out
}

/// The value of a numeric field at a level: single-entry arrays are
/// constants, multi-entry arrays are indexed by level.
pub fn level_value(rec: &Record, name: &str, level: u8) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| {
            let values = numeric_values(f);
            if values.is_empty() {
                return None;
            }
            let idx = if values.len() == 1 {
                0
            } else {
                (level as usize).saturating_sub(1).min(values.len() - 1)
            };
            values.get(idx).copied()
        })
        .unwrap_or(0.0)
}

/// Build the `ProcSkill` model of an auto-cast granted skill record at its
/// granted level, mirroring the devotion-star parser (controller, linked
/// buff record, duration/cooldown precedence).
pub fn skill_to_proc(
    rec: &Record,
    vocab: &mut StatVocab,
    level: u8,
    trigger: ProcTrigger,
    chance: f32,
    buff_rec: Option<&Record>,
) -> ProcSkill {
    let mut buff_stats = Vec::new();
    let mut duration = level_value(rec, "skillActiveDuration", level);
    let mut icd = level_value(rec, "skillCooldownTime", level);
    let mut type_name = rec.type_name.clone();
    if let Some(buff_rec) = buff_rec {
        buff_stats = stats_at_level(buff_rec, vocab, level);
        type_name = buff_rec.type_name.clone();
        let bdur = level_value(buff_rec, "skillActiveDuration", level);
        if bdur > 0.0 {
            duration = bdur;
        }
        let bicd = level_value(buff_rec, "skillCooldownTime", level);
        if bicd > 0.0 {
            icd = bicd;
        }
    }
    let damage_stats = stats_at_level(rec, vocab, level);
    let has_damage = has_damage_payload(rec)
        || type_name.starts_with("Skill_Attack")
        || type_name.starts_with("Skill_Targeted");
    ProcSkill {
        skill: rec.path.clone(),
        trigger,
        chance,
        icd,
        duration,
        buff_stats,
        damage_stats,
        type_name,
        has_damage,
        level,
    }
}

/// One granted skill of an equipped build, resolved to its effective level
/// and class.
#[derive(Debug, Clone)]
pub struct ResolvedGrant {
    /// The granted skill record path.
    pub skill: String,
    /// Effective level (the grant's level capped at the skill's ultimate).
    pub level: u8,
    /// The granting record path (item, affix, addon, relic bonus, or set).
    pub source: String,
    /// Whether the grant comes from an active set tier (folded by
    /// `fold_sets`; gear-source grants fold with `fold_gear`).
    pub from_set: bool,
    pub class: GrantClass,
    /// The auto-cast trigger (AutoProc grants only).
    pub trigger: Option<ProcTrigger>,
    /// Activation chance in percent (AutoProc grants only).
    pub chance: f32,
}

/// The user-facing grant report entry: what the granted skill is, what it
/// does, and whether the evaluator models it (with the unsupported reason).
#[derive(Debug, Clone)]
pub struct GrantReport {
    pub record: String,
    pub source: String,
    pub level: u8,
    pub mechanic: String,
    /// Expected relevance: which combat streams the skill contributes
    /// (damage / rr-debuff / healing / buff / defensive / utility).
    pub relevance: String,
    /// None = the skill is evaluated through the common machinery.
    pub reason: Option<String>,
    /// Rotation-mode bound proc DPS (AutoProc only).
    pub proc_dps: Option<f32>,
}

/// Expected combat relevance of a granted skill from its level stats and
/// record template. The labels name the streams the payload touches:
/// damage, rr/debuff, healing, defensive, buff, utility.
pub fn grant_relevance(skill: &Skill, level: u8, vocab: &StatVocab) -> String {
    let stats = skill
        .level_stats
        .get(
            (level as usize)
                .saturating_sub(1)
                .min(skill.level_stats.len().saturating_sub(1)),
        )
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut tags: Vec<&str> = Vec::new();
    for &(idx, v) in stats {
        if v == 0.0 {
            continue;
        }
        let n = vocab.name(idx);
        if n.starts_with("offensiveSlowDefensive")
            || n.starts_with("offensiveSlowOffensive")
            || n.starts_with("offensiveSlowRunSpeed")
            || n.starts_with("offensiveSlowAttackSpeed")
            || n.starts_with("offensiveStun")
            || n.starts_with("offensiveKnockdown")
            || n.starts_with("offensiveTaunt")
            || n.starts_with("offensiveTotalDamageReduction")
            || n.starts_with("forceMovement")
            || n.starts_with("contagion")
            || n.starts_with("defensiveSlow")
            || (n.starts_with("defensive") && v < 0.0)
            || n == "debufSkill"
        {
            tags.push("rr/debuff");
        }
        if n.starts_with("offensiveLifeLeech") || n.starts_with("characterLifeRegen") {
            tags.push("healing");
        }
        if n.starts_with("defensiveProtection")
            || n.starts_with("defensiveAbsorption")
            || n.starts_with("defensiveBlock")
            || n.starts_with("defensiveDodge")
            || n.starts_with("defensiveMaxResistance")
            || n == "characterDefensiveAbility"
        {
            tags.push("defensive");
        }
        if n.starts_with("character") {
            tags.push("buff");
        }
        if n.starts_with("offensive")
            || n == "weaponDamagePct"
            || n.starts_with("defensive") && v > 0.0
        {
            tags.push("damage");
        }
    }
    tags.sort_unstable();
    tags.dedup();
    if tags.is_empty() {
        tags.push("stats");
    }
    tags.join(", ")
}

/// The parsed granted-skill database: every skill record reachable through
/// an item/set grant, plus every auto-cast controller the grants reference.
#[derive(Debug, Default)]
pub struct GrantDb {
    /// Granted skill record path -> parsed skill (full level arrays).
    pub skills: HashMap<String, Skill>,
    /// Controller path -> (trigger, chance), parsed from the controller
    /// record fields (memoized).
    pub controllers: HashMap<String, (ProcTrigger, f32)>,
    /// Granted skill path -> whether the skill (or its linked buff payload)
    /// carries an attack payload. Computed from the raw records once.
    pub damage_flags: HashMap<String, bool>,
    /// Granted skill path -> its `buffSkillName` target (the payload record
    /// of attack-buff grants). `parse_skill` strips this link, so the proc
    /// builder resolves the buff through this map.
    pub buff_paths: HashMap<String, String>,
}

impl GrantDb {
    /// The parsed skill of a granted record path.
    pub fn skill(&self, path: &str) -> Option<&Skill> {
        self.skills.get(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::Field;

    fn field(name: &str, values: &[f32]) -> Field {
        Field {
            name: name.to_string(),
            values: values.iter().map(|v| FieldValue::Float(*v)).collect(),
        }
    }

    fn string_field(name: &str, value: &str) -> Field {
        Field {
            name: name.to_string(),
            values: vec![FieldValue::Str(value.to_string())],
        }
    }

    fn record(path: &str, type_name: &str, fields: Vec<Field>) -> gd_data::record::Record {
        gd_data::record::Record {
            path: path.to_string(),
            type_name: type_name.to_string(),
            fields,
        }
    }

    fn store_with(recs: Vec<gd_data::record::Record>) -> Store {
        Store {
            records: recs.into_iter().map(|r| (r.path.clone(), r)).collect(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        }
    }

    #[test]
    fn controller_record_fields_are_authoritative_over_filenames() {
        let store = store_with(vec![record(
            "records/controllers/itemskills/cast_@enemyonanyhit_20%.dbr",
            "",
            vec![
                string_field("triggerType", "HitByEnemy"),
                field("chanceToRun", &[20.0]),
            ],
        )]);
        let (trigger, chance) = parse_controller(
            &store,
            "records/controllers/itemskills/cast_@enemyonanyhit_20%.dbr",
        )
        .expect("controller parses");
        assert_eq!(trigger, ProcTrigger::HitTaken);
        assert_eq!(chance, 20.0);
    }

    #[test]
    fn filename_fallback_keeps_the_tooltip_semantics() {
        let store = store_with(vec![]);
        let (trigger, chance) =
            parse_controller(&store, "cast_@enemyonattackcrit_50%.dbr").expect("filename parses");
        assert_eq!(trigger, ProcTrigger::OnCrit);
        assert_eq!(chance, 50.0);
        let (trigger, _) = parse_controller(&store, "cast_@enemyonanyhit_20%.dbr").unwrap();
        assert_eq!(
            trigger,
            ProcTrigger::HitTaken,
            "onanyhit is HitByEnemy (when the player is hit), per the tooltip and controller records"
        );
    }

    #[test]
    fn stats_at_level_applies_constants_and_indexes_levels() {
        let mut vocab = StatVocab::new();
        let rec = record(
            "test.dbr",
            "",
            vec![
                field("offensiveLightningMin", &[10.0, 20.0, 30.0]),
                field("weaponDamagePct", &[100.0]),
            ],
        );
        let l1 = stats_at_level(&rec, &mut vocab, 1);
        assert!(l1.iter().any(|&(_, v)| v == 10.0));
        assert!(l1.iter().any(|&(_, v)| v == 100.0));
        let l3 = stats_at_level(&rec, &mut vocab, 3);
        assert!(l3.iter().any(|&(_, v)| v == 30.0));
        assert!(l3.iter().any(|&(_, v)| v == 100.0));
    }

    #[test]
    fn level_value_reads_constants_and_level_indexes() {
        let rec = record(
            "test.dbr",
            "",
            vec![
                field("skillCooldownTime", &[2.5]),
                field("skillActiveDuration", &[3.0, 4.0]),
            ],
        );
        assert_eq!(level_value(&rec, "skillCooldownTime", 9), 2.5);
        assert_eq!(level_value(&rec, "skillActiveDuration", 1), 3.0);
        assert_eq!(level_value(&rec, "skillActiveDuration", 2), 4.0);
        assert_eq!(level_value(&rec, "skillActiveDuration", 7), 4.0);
    }
}
