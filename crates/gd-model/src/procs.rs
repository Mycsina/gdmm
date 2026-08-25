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
    /// can bind them to the skill maximizing their expected rate):
    /// attacks, crits, and the player's own buff casts.
    pub fn is_bindable(self) -> bool {
        matches!(
            self,
            ProcTrigger::OnAttack | ProcTrigger::OnCrit | ProcTrigger::OnCastBuff
        )
    }

    /// Defensive triggers the model schedules as expected-frequency side
    /// streams (M23 mechanics family #1): the event rates come from the
    /// documented encounter assumptions (`EncounterAssumptions`,
    /// `TriggerRates`) combined with the character sheet's DA, dodge, and
    /// shield-block state.
    pub fn is_modeled_defensive(self) -> bool {
        matches!(
            self,
            ProcTrigger::HitTaken
                | ProcTrigger::HitTakenMelee
                | ProcTrigger::HitTakenProjectile
                | ProcTrigger::HitTakenCrit
                | ProcTrigger::OnBlock
                | ProcTrigger::OnKill
        )
    }

    /// Whether the model schedules this trigger at all (action-stream
    /// binding or defensive expected-frequency stream).
    pub fn is_modeled(self) -> bool {
        self.is_bindable() || self.is_modeled_defensive()
    }

    /// Why a trigger is NOT scheduled, precisely (M23-A1 contract: every
    /// unsupported mechanic names its reason). `None` for modeled triggers.
    ///
    /// - LowHealth/LowMana need the fraction of combat time below the
    ///   record's threshold; only the survival health simulation knows a
    ///   health trajectory, and it is not threaded into the DPS paths.
    /// - OnEquip fires once on equip: no combat stream exists to schedule.
    /// - Other is an unclassifiable controller pattern.
    pub fn unsupported_reason(self) -> Option<&'static str> {
        match self {
            ProcTrigger::LowHealth => Some(
                "low-health threshold trigger: the model has no time-below-threshold \
                 grounding (a health-trajectory distribution would be required; the \
                 survival sim is not threaded into the DPS paths)",
            ),
            ProcTrigger::LowMana => Some(
                "low-mana threshold trigger: the model has no mana-threshold-crossing \
                 frequency grounding (energy is modeled as a pool verdict, not a \
                 trajectory)",
            ),
            ProcTrigger::OnEquip => {
                Some("on-equip one-shot trigger: fires once on equip, no combat stream")
            }
            ProcTrigger::Other => Some("unparsed trigger pattern"),
            _ => None,
        }
    }

    /// The raw trigger-event rate this family reads off a [`TriggerRates`]
    /// table: `None` for triggers without a modeled stream.
    pub fn event_rate(self, r: &TriggerRates) -> Option<f64> {
        Some(match self {
            ProcTrigger::OnAttack => r.attacks_per_sec,
            ProcTrigger::OnCrit => r.attacks_per_sec * r.crit_fraction,
            ProcTrigger::HitTaken => r.hits_taken_per_sec,
            ProcTrigger::HitTakenMelee => r.hits_taken_per_sec * r.melee_hit_share,
            ProcTrigger::HitTakenProjectile => r.hits_taken_per_sec * r.projectile_hit_share,
            ProcTrigger::HitTakenCrit => r.hits_taken_per_sec * r.crit_taken_fraction,
            ProcTrigger::OnBlock => r.blocks_per_sec,
            ProcTrigger::OnKill => r.kills_per_sec,
            // Action-bound triggers read per-skill rates off the stream, not
            // the aggregate table; CastBuff uses the aggregate buff-cast
            // rate when no per-skill candidates exist (static mode has no
            // scheduled buff casts, so it stays unsupported there).
            ProcTrigger::OnCastBuff => r.buff_casts_per_sec,
            _ => return None,
        })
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

/// The expected trigger-event rates of one combat instant, in events per
/// second (M23 mechanics family #1). Attack-side rates come from the
/// rotation ledger's achieved stream (rotation mode) or the main skill's
/// isolated rate (static mode); defensive rates come from the documented
/// encounter assumptions combined with the character sheet's DA, dodge,
/// and shield-block state. Every field is an assumption carrier: the
/// report layers name which fields drove a proc's number.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TriggerRates {
    /// The player's attack/cast actions per second.
    pub attacks_per_sec: f64,
    /// Fraction of the player's landed hits that crit (0..1).
    pub crit_fraction: f64,
    /// Incoming landed hits on the player per second.
    pub hits_taken_per_sec: f64,
    /// Share of incoming landed hits in the melee band (non-projectile;
    /// spells are folded here — the encounter model splits projectiles
    /// from the rest, not melee from spells).
    pub melee_hit_share: f64,
    /// Share of incoming landed hits that are projectiles (0..1).
    pub projectile_hit_share: f64,
    /// Fraction of incoming landed hits that critically hit the player.
    pub crit_taken_fraction: f64,
    /// Blocks per second (recovery-limited).
    pub blocks_per_sec: f64,
    /// Kills per second.
    pub kills_per_sec: f64,
    /// The player's buff-skill casts per second (CastBuff triggers).
    pub buff_casts_per_sec: f64,
}

/// The documented default encounter behind the DPS-path defensive trigger
/// streams. This distills the M17 survival ensemble calibration (the
/// `gd-survival` Scenario presets) into the single attacker profile the
/// damage paths schedule against; the survival crate keeps its full six
/// scenarios and remains the owner of that calibration. Evaluator-only
/// numbers, never capture-validated — every proc scheduled on these
/// assumptions is reported APPROXIMATE, never modeled.
///
/// Derivation: the midpoint of the sustained band's endpoints — trash-aoe
/// (attacker OA 1500, 3.0 attacks/s) and sustained-boss (attacker OA 2200,
/// 1.5 attacks/s); both carry projectile share 0.30. Kill cadence is the
/// uniform-clear assumption: `pack_size / engagement_window` with the
/// default 30 s engagement window (the default execution profile).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EncounterAssumptions {
    /// Attacker offensive ability for the pth/crit rolls vs the player's DA.
    pub attacker_oa: f32,
    /// Attacker attacks per second before the OA/DA roll and dodge.
    pub attacker_attacks_per_sec: f32,
    /// Share of incoming attacks that are projectiles.
    pub projectile_hit_share: f32,
    /// Engagement window in seconds for the uniform-clear kill cadence.
    pub engagement_window_seconds: f32,
}

impl Default for EncounterAssumptions {
    fn default() -> Self {
        Self {
            attacker_oa: 1_850.0,
            attacker_attacks_per_sec: 2.25,
            projectile_hit_share: 0.30,
            engagement_window_seconds: 30.0,
        }
    }
}

impl EncounterAssumptions {
    /// Kills per second under the uniform-clear assumption: the pack dies
    /// evenly across the engagement window (`pack_size <= 1` profiles still
    /// clear their single target once per window).
    pub fn kills_per_sec(&self, pack_size: f32) -> f64 {
        pack_size.max(1.0) as f64 / self.engagement_window_seconds.max(1e-6) as f64
    }

    /// Expected landed hits on the player per second: the OA/DA roll enters
    /// as an expectation and dodge as an avoidance fraction — the same
    /// structure as gd-survival's `incoming_process` (which additionally
    /// discounts attacker CC; the DPS paths have no CC timeline).
    pub fn hits_taken_per_sec(&self, da: f32, dodge_pct: f32) -> f64 {
        let hit_chance = (crate::damage::pth(self.attacker_oa, da) as f64 / 100.0).clamp(0.0, 1.0);
        let avoid = (dodge_pct as f64 / 100.0).clamp(0.0, 1.0);
        self.attacker_attacks_per_sec as f64 * hit_chance * (1.0 - avoid)
    }

    /// Expected blocks per second at the given landed-hit rate: the
    /// recovery-limited renewal probability
    /// `p / (1 + p · landed · recovery)` — algebraically identical to
    /// gd-survival's `PlayerDefense::effective_block_probability` (that
    /// crate sits above this one, so the formula is mirrored here and the
    /// identity is pinned by unit tests on both sides).
    pub fn blocks_per_sec(
        &self,
        landed_per_sec: f64,
        block_chance_pct: f32,
        block_recovery_reduction_pct: f32,
        block_recovery_seconds: f32,
    ) -> f64 {
        if block_chance_pct <= 0.0 || block_recovery_seconds <= 0.0 {
            return 0.0;
        }
        let p = (block_chance_pct / 100.0).clamp(0.0, 1.0) as f64;
        let landed = landed_per_sec.max(0.0);
        let recovery = (block_recovery_seconds.max(0.0)
            * (1.0 - block_recovery_reduction_pct.clamp(0.0, 100.0) / 100.0))
            as f64;
        p / (1.0 + p * landed * recovery) * landed
    }
}

/// Expected proc triggers per second under chance `p` (0..1), raw event
/// rate `lambda` (per second), and internal cooldown `c` (seconds): the
/// renewal rate `p·λ / (1 + p·λ·c)` — `p·λ` when there is no cooldown.
/// This is the single shared copy of the §8.1 trigger-rate formula used by
/// both the rotation binder and the static trigger streams.
pub fn renewal_trigger_rate(p: f64, lambda: f64, icd: f64) -> f64 {
    if lambda <= 0.0 || p <= 0.0 {
        return 0.0;
    }
    let pl = p * lambda;
    pl / (1.0 + pl * icd.max(0.0))
}

/// The uptime of a proc's buff window under the same stream: refreshable
/// `1 - e^(-pλd)` without an internal cooldown, cooldown-limited
/// `min(1, d/(c + 1/(pλ)))` with one, and no window at all for
/// instantaneous procs. Returns the formula label and the uptime factor.
pub fn proc_uptime(p: f64, lambda: f64, icd: f64, duration: f64) -> (&'static str, f64) {
    if duration <= 0.0 {
        return ("instant damage proc (no uptime)", 0.0);
    }
    let pl = p * lambda;
    if pl <= 0.0 {
        return ("no trigger events", 0.0);
    }
    if icd > 0.0 {
        (
            "cooldown min(1, d/(c + 1/(p*lambda)))",
            (duration / (icd + 1.0 / pl)).min(1.0),
        )
    } else {
        (
            "refreshable 1 - e^(-p*lambda*d)",
            1.0 - (-pl * duration).exp(),
        )
    }
}

/// The dedicated per-type synthetic base slots for proc-carried enemy
/// resist debuffs (mechanics family #2). Enemy debuffs author NEGATIVE
/// `defensive{Type}` values; folding those into the shared player base would
/// corrupt the player's own resist sheet, so the fold translates them onto
/// these slots (the `__petRr*` precedent) and `compute_rr` consumes them
/// through its existing negative-value branch. Indexed by damage type.
pub const PROC_RR_FIELDS: [&str; crate::damage::N_TYPES] = [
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
];

/// Guarantee the synthetic proc-RR slots exist in the vocabulary. Called by
/// the model builders that parse procs (devotions, item grants) so every
/// evaluator sees the same indices for a given data set.
pub fn ensure_proc_rr_fields(vocab: &mut StatVocab) {
    for field in PROC_RR_FIELDS {
        vocab.intern(field);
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

/// The evaluated state of one granted skill in the report (M23-A1 +
/// mechanics family #1): evaluated outright, evaluated on a documented
/// rate assumption, or unsupported with the precise reason. The tri-state
/// exists so an approximate trigger stream can never print as silently
/// validated (confidence wiring downgrades it) nor as unsupported (its
/// numbers are real).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantStatus {
    /// Evaluated through the common machinery with no extra assumption.
    Evaluated,
    /// Evaluated on an expected-frequency assumption; the text names the
    /// assumed rates and their provenance.
    Approximate(String),
    /// Not modeled; the text says precisely why.
    Unsupported(String),
}

impl GrantStatus {
    /// The reason text of the approximate/unsupported states.
    pub fn note(&self) -> Option<&str> {
        match self {
            GrantStatus::Evaluated => None,
            GrantStatus::Approximate(t) | GrantStatus::Unsupported(t) => Some(t),
        }
    }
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
    /// The evaluated state (evaluated / approximate-with-assumption /
    /// unsupported-and-why).
    pub status: GrantStatus,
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

    // ---- M23 mechanics family #1: trigger streams ----

    fn rate_table() -> TriggerRates {
        TriggerRates {
            attacks_per_sec: 2.0,
            crit_fraction: 0.25,
            hits_taken_per_sec: 1.6,
            melee_hit_share: 0.7,
            projectile_hit_share: 0.3,
            crit_taken_fraction: 0.1,
            blocks_per_sec: 0.4,
            kills_per_sec: 0.27,
            buff_casts_per_sec: 0.1,
        }
    }

    #[test]
    fn every_defensive_family_reads_its_own_rate() {
        let r = rate_table();
        let at = |t: ProcTrigger| t.event_rate(&r).unwrap();
        assert_eq!(at(ProcTrigger::HitTaken), 1.6);
        assert!((at(ProcTrigger::HitTakenMelee) - 1.12).abs() < 1e-9);
        assert!((at(ProcTrigger::HitTakenProjectile) - 0.48).abs() < 1e-9);
        assert!((at(ProcTrigger::HitTakenCrit) - 0.16).abs() < 1e-9);
        assert!((at(ProcTrigger::OnBlock) - 0.4).abs() < 1e-9);
        assert!((at(ProcTrigger::OnKill) - 0.27).abs() < 1e-9);
        // The shares partition the landed-hit stream.
        assert!((r.melee_hit_share + r.projectile_hit_share - 1.0).abs() < 1e-9);
        assert!(
            (at(ProcTrigger::HitTakenMelee) + at(ProcTrigger::HitTakenProjectile)
                - at(ProcTrigger::HitTaken))
            .abs()
                < 1e-9
        );
    }

    #[test]
    fn bindability_covers_action_and_defensive_families() {
        let modeled = [
            ProcTrigger::OnAttack,
            ProcTrigger::OnCrit,
            ProcTrigger::OnCastBuff,
            ProcTrigger::HitTaken,
            ProcTrigger::HitTakenMelee,
            ProcTrigger::HitTakenProjectile,
            ProcTrigger::HitTakenCrit,
            ProcTrigger::OnBlock,
            ProcTrigger::OnKill,
        ];
        for t in modeled {
            assert!(t.is_modeled(), "{} must be modeled", t.label());
            assert!(
                t.unsupported_reason().is_none(),
                "{} is modeled and must carry no unsupported reason",
                t.label()
            );
        }
        // Only action-stream triggers bind to rotation skills.
        for t in [ProcTrigger::OnAttack, ProcTrigger::OnCrit] {
            assert!(t.is_bindable());
        }
        assert!(ProcTrigger::OnCastBuff.is_bindable());
        assert!(!ProcTrigger::HitTaken.is_bindable());
        // Threshold/equip triggers stay unmodeled with precise reasons.
        for t in [
            ProcTrigger::LowHealth,
            ProcTrigger::LowMana,
            ProcTrigger::OnEquip,
            ProcTrigger::Other,
        ] {
            assert!(!t.is_modeled(), "{} must stay unmodeled", t.label());
            assert!(
                t.unsupported_reason()
                    .is_some_and(|r| r.len() > 20 && !r.contains("no modeled stream")),
                "{} needs its own precise reason",
                t.label()
            );
        }
    }

    #[test]
    fn renewal_rate_respects_internal_cooldowns() {
        // No icd: plain p·λ.
        assert!((renewal_trigger_rate(0.2, 3.0, 0.0) - 0.6).abs() < 1e-9);
        // With icd c: pλ/(1 + pλc). p=0.2, λ=3 → pλ=0.6, c=2.5:
        // 0.6/(1+1.5)=0.24.
        assert!((renewal_trigger_rate(0.2, 3.0, 2.5) - 0.24).abs() < 1e-9);
        // A large icd caps the trigger rate near 1/c (the proc can never
        // fire faster than its internal cooldown).
        let capped = renewal_trigger_rate(1.0, 100.0, 10.0);
        assert!((capped - 100.0 / (1.0 + 100.0 * 10.0)).abs() < 1e-9);
        assert!(capped < 0.1);
        // Zero events or zero chance never trigger.
        assert_eq!(renewal_trigger_rate(0.5, 0.0, 1.0), 0.0);
        assert_eq!(renewal_trigger_rate(0.0, 5.0, 1.0), 0.0);
    }

    #[test]
    fn uptime_formulas_match_the_documented_shapes() {
        // Instantaneous damage proc: no window.
        let (label, up) = proc_uptime(0.5, 2.0, 1.0, 0.0);
        assert_eq!(label, "instant damage proc (no uptime)");
        assert_eq!(up, 0.0);
        // Cooldown-limited: min(1, d/(c + 1/(pλ))). d=6, c=3, pλ=0.33..
        let (_, up) = proc_uptime(0.33, 1.0, 3.0, 6.0);
        assert!((up - (6.0 / (3.0 + 1.0 / 0.33))).abs() < 1e-9);
        assert!(up <= 1.0);
        // Refreshable without icd: 1 - e^(-pλd).
        let (_, up) = proc_uptime(0.5, 2.0, 0.0, 6.0);
        assert!((up - (1.0 - (-6.0f64).exp())).abs() < 1e-9);
        // No events: zero uptime either way.
        assert_eq!(proc_uptime(0.5, 0.0, 0.0, 6.0).1, 0.0);
    }

    #[test]
    fn encounter_defaults_match_the_documented_derivation() {
        let e = EncounterAssumptions::default();
        // Midpoint of trash-aoe (1500 OA, 3.0/s) and sustained-boss
        // (2200 OA, 1.5/s); projectile share of both presets.
        assert_eq!(e.attacker_oa, 1850.0);
        assert_eq!(e.attacker_attacks_per_sec, 2.25);
        assert_eq!(e.projectile_hit_share, 0.30);
        // Uniform-clear kill cadence: pack / window; single-target
        // profiles still clear one enemy per window.
        assert!((e.kills_per_sec(8.0) - 8.0 / 30.0).abs() < 1e-9);
        assert!((e.kills_per_sec(1.0) - 1.0 / 30.0).abs() < 1e-9);
        assert!((e.kills_per_sec(0.0) - 1.0 / 30.0).abs() < 1e-9);
    }

    #[test]
    fn hits_taken_mirrors_the_survival_incoming_process_structure() {
        let e = EncounterAssumptions::default();
        // At equal OA/DA the pth table gives 90% hit chance; with no dodge
        // the landed rate is attack_rate × 0.9.
        let landed = e.hits_taken_per_sec(e.attacker_oa, 0.0);
        assert!((landed - 2.25 * 0.9).abs() < 1e-9);
        // Dodge removes its share linearly, like survival's avoidance
        // fraction.
        let dodged = e.hits_taken_per_sec(e.attacker_oa, 50.0);
        assert!((dodged - landed * 0.5).abs() < 1e-9);
        // An unreachable DA floors the hit chance (never negative).
        assert!(e.hits_taken_per_sec(30_000.0, 0.0) >= 0.0);
    }

    #[test]
    fn block_rate_matches_the_survival_renewal_formula() {
        let e = EncounterAssumptions::default();
        // Identity with PlayerDefense::effective_block_probability:
        // p_eff = p/(1 + p·landed·recovery); blocks/s = p_eff × landed.
        let landed = 2.0f64;
        let p = (33.0f32 / 100.0) as f64;
        let recovery = 1.5f32;
        let expected = p / (1.0 + p * landed * recovery as f64) * landed;
        let got = e.blocks_per_sec(landed, 33.0, 0.0, recovery);
        assert!((got - expected).abs() < 1e-9);
        // Recovery reduction shortens the lockout and raises the rate.
        let reduced = e.blocks_per_sec(landed, 33.0, 50.0, recovery);
        assert!(reduced > got);
        // No shield (zero chance or zero authored recovery): no blocks.
        assert_eq!(e.blocks_per_sec(landed, 0.0, 0.0, recovery), 0.0);
        assert_eq!(e.blocks_per_sec(landed, 33.0, 0.0, 0.0), 0.0);
    }
}
