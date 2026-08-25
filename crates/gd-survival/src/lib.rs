//! M17: scenario-based survival + circuit breakers.
//!
//! The old survival scalar (geometric mean of life/DA/armor×absorption) is
//! replaced by an ensemble over six incoming-damage scenarios. Each scenario
//! models an endgame encounter archetype: the attacker's OA/crit against the
//! player's DA (hit chance), the attacker's attack rate, the expected
//! incoming damage per second by type, the hit-size distribution (a
//! normalized mixture), the burst window percentile, and the CC the attacker
//! applies.
//!
//! # Outcome metrics
//!
//! Per scenario the model produces: time to death without healing, time to
//! death with sustain (life regen + the evaluator's target-specific,
//! source-aware ADCTH result at rotation-derived rates), the mitigated
//! burst-window percentile
//! damage, burst survival with and without circuit-breaker coverage, and CC
//! exposure (seconds CC-vulnerable per second after the player's CC
//! resistance).
//!
//! # Determinism
//!
//! Like the M16 rotation scheduler, the survival model is a deterministic
//! event simulation, never Monte Carlo: incoming damage is the expected
//! process (the OA/DA roll and dodge enter as expected values per hit; shield
//! block uses its landed-hit renewal rate), the health trajectory is
//! piecewise linear between circuit-breaker events, and the burst percentile
//! is a compound-Poisson normal approximation
//! (`λTμ + Φ⁻¹(p)·√(λT·E[X²])` over the window, with the mixture's second
//! moment). The second moment squares expected post-block damage, so
//! Bernoulli block variance remains approximate.
//!
//! # Circuit breakers
//!
//! Circuit breakers are stateful defensive events (window + cooldown), not
//! averages:
//!
//! - **On-life breakers** (`Skill_PassiveOnLifeBuffSelf`: Blast Shield,
//!   Arcane Will): when expected health drops to the record's
//!   `lifeMonitorPercent` threshold, the breaker triggers — its window
//!   (`skillActiveDuration`) applies its defensive payload (flat/percent
//!   absorb, DA, resists, deflect, dodge) and it re-arms after its cooldown
//!   (`skillCooldownTime`). The trigger cadence emerges from the scenario's
//!   hit process, exactly like the M16 stream.
//! - **On-hit breakers** (`Skill_OnHitAttackRadius`, on-hit/crit buff-self
//!   procs): trigger per landed hit at `onHitActivationChance` with the
//!   §8.1 renewal rate `pλ/(1 + pλc)`; their contribution is attacker CC
//!   (stun/slow/fumble) reducing the attacker's effective attack rate while
//!   the scenario enemy is CC-eligible.
//! - **Active defensive buffs** (pressed buffs with absorb payloads, e.g.
//!   Arcane Shield): their window schedule is taken from the M16 action
//!   stream when rotation mode is on (exact re-press cadence), else from the
//!   static isolated rate; the buff's payload applies during its windows.
//!
//! The sheet's full-health baseline leaks pressed-buff stats (the
//! `Skill_Buff*` classifier folds them as permanent); the survival evaluator
//! subtracts each active-buff breaker's payload from the sheet-derived
//! defense and re-applies it during the windows, so nothing is double
//! counted.

use gd_evaluator::ensemble::Aggregation;
use gd_evaluator::quality::Difficulty;
use gd_model::charsheet::Sheet;
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::skills::Skill;

/// Capped TTW horizon: outcomes beyond it are reported as the horizon and
/// the aggregation score caps there. Keeps infinite-sustain builds finite in
/// the ensemble without lying about their survivability.
pub const HORIZON_SECONDS: f32 = 300.0;
/// The aggregation score cap: `min(TTW-with-sustain, SCORE_CAP_SECONDS)`.
pub const SCORE_CAP_SECONDS: f32 = HORIZON_SECONDS;

/// The crowd-control kind of a scenario's incoming CC stream (M23
/// mech-defense family 9): per-type CC resists reduce only their own kind,
/// so the scenario must name which kind its `cc_chance`/`cc_duration`
/// stream carries. `Generic` means an untyped stream that only the generic
/// `defensiveCrowdControl` resist mitigates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CcKind {
    #[default]
    Generic,
    Stun,
    Freeze,
    Knockdown,
    Trap,
    Petrify,
    Sleep,
}

impl CcKind {
    /// The scenario preset's dominant CC kind, per the 2026-08-25 data
    /// census (knowledge/04, "CC data census"): over all four databases,
    /// exactly ONE enemy skill applies Knockdown (the malmouth grenado NPC
    /// skill); plain melee applies NO CC; bosses and creature casters apply
    /// Stun — themed as Freeze/Petrify where the art demands — via NAMED
    /// skills with 0.3-2.5 s durations. Presets therefore model stun
    /// except the mixed celestial stream (Generic).
    fn preset_kind(name: &str) -> CcKind {
        match name {
            // Boss smashes are named-skill stuns in the data; the one
            // enemy Knockdown instance is a single NPC grenado.
            "large-burst" => CcKind::Stun,
            "celestial" => CcKind::Generic,
            // trash-aoe ("light CC, stunnable"), fast-small-hits,
            // spell-burst ("heavy stun"), sustained-boss.
            _ => CcKind::Stun,
        }
    }
}

/// One incoming-damage scenario (M17).
#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: String,
    pub description: &'static str,
    /// Attacker offensive ability: the pth/crit roll vs the player's DA.
    pub attacker_oa: f32,
    /// Attacker crit-damage bonus percent (0 = no bonus).
    pub attacker_crit_damage_pct: f32,
    /// Attacker attack rate (attacks per second, before the OA/DA roll,
    /// dodge, and attacker CC).
    pub attack_rate: f32,
    /// Expected pre-mitigation incoming damage per second by type.
    pub dps_by_type: [f32; N_TYPES],
    /// Hit-size mixture: `(fraction, multiplier of the mean hit)` pairs,
    /// normalized so `Σ fraction × multiplier = 1`.
    pub hit_size_mix: Vec<(f32, f32)>,
    /// Burst window length in seconds.
    pub burst_window_seconds: f32,
    /// Burst percentile (e.g. 0.99 = the 99th-percentile window).
    pub burst_percentile: f32,
    /// Chance per landed hit that the attacker applies crowd control.
    pub cc_chance: f32,
    /// Crowd-control duration in seconds (reduced by the player's CC
    /// resistance).
    pub cc_duration: f32,
    /// Which crowd-control kind the scenario's CC stream carries: selects
    /// the per-type resist that joins the generic value (family 9).
    pub cc_kind: CcKind,
    /// Share of the attacker's attacks that are projectiles (0..1): the
    /// player's projectile deflect counts against this share.
    pub projectile_share: f32,
    /// The enemy's defensive profile for the player's outgoing damage —
    /// drives the leech rate via the M16 rotation DPS against this profile.
    pub outgoing: TargetProfile,
    /// Whether the player's on-hit CC (stun/slow/fumble procs) affects the
    /// attacker (trash yes, bosses no).
    pub cc_eligible: bool,
}

impl Scenario {
    /// One of the six named scenario presets (the survival ensemble
    /// library), or `None` for an unknown name.
    ///
    /// Calibration is qualitative endgame-encounter design, documented here:
    /// attacker OA spans 1500 (trash) to 2600 (celestial), total incoming
    /// spans ~700 DPS (trash) to ~5,300 DPS (celestial) pre-mitigation, and
    /// the hit-size mixtures encode the archetype's spike structure (fast
    /// small hits have tiny variance; large bursts are dominated by rare
    /// huge hits). Against a capped-resist 22k-life endgame build the
    /// celestial scenario kills in ~25 s without healing, trash is
    /// sustainable, and the burst windows distinguish builds with and
    /// without circuit-breaker coverage.
    pub fn preset(name: &str) -> Option<Scenario> {
        let mix = |pairs: &[(f32, f32)]| -> Vec<(f32, f32)> {
            let total: f32 = pairs.iter().map(|(f, m)| f * m).sum();
            pairs
                .iter()
                .map(|&(f, m)| (f, m / total.max(1e-9)))
                .collect()
        };
        let physical_heavy = |v: f32| {
            let mut r = [v; N_TYPES];
            r[damage::PHYS as usize] = 10.0;
            r
        };
        let scenario = match name {
            "trash-aoe" => Scenario {
                name: name.to_string(),
                description: "dense trash packs: many small AoE hits, low OA, light CC, stunnable",
                attacker_oa: 1_500.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 3.0,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 220.0;
                    d[damage::PIERCE as usize] = 60.0;
                    d[damage::FIRE as usize] = 120.0;
                    d[damage::COLD as usize] = 60.0;
                    d[damage::LIGHTNING as usize] = 60.0;
                    d[damage::AETHER as usize] = 40.0;
                    d[damage::CHAOS as usize] = 40.0;
                    d[damage::VITALITY as usize] = 20.0;
                    d[damage::POISON as usize] = 40.0;
                    d
                },
                hit_size_mix: mix(&[(0.65, 0.6), (0.25, 1.6), (0.10, 3.5)]),
                burst_window_seconds: 6.0,
                burst_percentile: 0.99,
                cc_chance: 0.15,
                cc_duration: 1.5,
                cc_kind: CcKind::preset_kind("trash-aoe"),
                projectile_share: 0.3,
                outgoing: TargetProfile {
                    resists: physical_heavy(15.0),
                    da: 1_200.0,
                    armor: 800.0,
                    absorption: 0.5,
                    freeze_eligible: true,
                    ..TargetProfile::default()
                },
                cc_eligible: true,
            },
            "fast-small-hits" => Scenario {
                name: name.to_string(),
                description: "fast attack streams of small pierce/aether hits, high variance",
                attacker_oa: 1_700.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 5.0,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 120.0;
                    d[damage::PIERCE as usize] = 260.0;
                    d[damage::FIRE as usize] = 80.0;
                    d[damage::COLD as usize] = 80.0;
                    d[damage::LIGHTNING as usize] = 160.0;
                    d[damage::AETHER as usize] = 120.0;
                    d[damage::CHAOS as usize] = 60.0;
                    d[damage::VITALITY as usize] = 40.0;
                    d[damage::POISON as usize] = 60.0;
                    d
                },
                hit_size_mix: mix(&[(0.85, 0.7), (0.12, 2.5), (0.03, 6.0)]),
                burst_window_seconds: 4.0,
                burst_percentile: 0.99,
                cc_chance: 0.05,
                cc_duration: 1.0,
                cc_kind: CcKind::preset_kind("fast-small-hits"),
                projectile_share: 0.6,
                outgoing: TargetProfile {
                    resists: physical_heavy(10.0),
                    da: 1_400.0,
                    armor: 1_000.0,
                    absorption: 0.6,
                    freeze_eligible: true,
                    ..TargetProfile::default()
                },
                cc_eligible: true,
            },
            "large-burst" => Scenario {
                name: name.to_string(),
                description: "telegraphed boss smashes: rare enormous physical hits, stun on smash (data census), un-stunnable itself",
                attacker_oa: 2_000.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 0.6,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 1_800.0;
                    d[damage::PIERCE as usize] = 120.0;
                    d[damage::FIRE as usize] = 120.0;
                    d[damage::COLD as usize] = 60.0;
                    d[damage::LIGHTNING as usize] = 60.0;
                    d[damage::AETHER as usize] = 180.0;
                    d[damage::CHAOS as usize] = 180.0;
                    d[damage::VITALITY as usize] = 80.0;
                    d[damage::POISON as usize] = 40.0;
                    d
                },
                hit_size_mix: mix(&[(0.60, 0.25), (0.30, 1.8), (0.08, 5.5), (0.02, 11.0)]),
                burst_window_seconds: 3.0,
                burst_percentile: 0.99,
                cc_chance: 0.3,
                cc_duration: 2.5,
                cc_kind: CcKind::preset_kind("large-burst"),
                projectile_share: 0.1,
                outgoing: TargetProfile {
                    resists: physical_heavy(25.0),
                    da: 2_400.0,
                    armor: 3_000.0,
                    absorption: 0.8,
                    freeze_eligible: false,
                    ..TargetProfile::default()
                },
                cc_eligible: false,
            },
            "spell-burst" => Scenario {
                name: name.to_string(),
                description: "caster boss: aether/chaos spell volleys with heavy stun, un-stunnable",
                attacker_oa: 1_900.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 1.2,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 200.0;
                    d[damage::PIERCE as usize] = 80.0;
                    d[damage::FIRE as usize] = 260.0;
                    d[damage::COLD as usize] = 260.0;
                    d[damage::LIGHTNING as usize] = 260.0;
                    d[damage::AETHER as usize] = 420.0;
                    d[damage::CHAOS as usize] = 420.0;
                    d[damage::VITALITY as usize] = 100.0;
                    d[damage::POISON as usize] = 80.0;
                    d
                },
                hit_size_mix: mix(&[(0.75, 0.5), (0.20, 2.4), (0.05, 6.5)]),
                burst_window_seconds: 4.0,
                burst_percentile: 0.99,
                cc_chance: 0.25,
                cc_duration: 2.0,
                cc_kind: CcKind::preset_kind("spell-burst"),
                projectile_share: 0.8,
                outgoing: TargetProfile {
                    resists: physical_heavy(30.0),
                    da: 2_600.0,
                    armor: 2_000.0,
                    absorption: 0.7,
                    freeze_eligible: false,
                    ..TargetProfile::default()
                },
                cc_eligible: false,
            },
            "sustained-boss" => Scenario {
                name: name.to_string(),
                description: "steady boss pressure: moderate mixed hits over long windows",
                attacker_oa: 2_200.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 1.5,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 700.0;
                    d[damage::PIERCE as usize] = 300.0;
                    d[damage::FIRE as usize] = 250.0;
                    d[damage::COLD as usize] = 250.0;
                    d[damage::LIGHTNING as usize] = 250.0;
                    d[damage::AETHER as usize] = 300.0;
                    d[damage::CHAOS as usize] = 300.0;
                    d[damage::VITALITY as usize] = 150.0;
                    d[damage::POISON as usize] = 150.0;
                    d
                },
                hit_size_mix: mix(&[(0.60, 0.5), (0.35, 1.7), (0.05, 3.2)]),
                burst_window_seconds: 10.0,
                burst_percentile: 0.99,
                cc_chance: 0.2,
                cc_duration: 2.0,
                cc_kind: CcKind::preset_kind("sustained-boss"),
                projectile_share: 0.3,
                outgoing: TargetProfile {
                    resists: physical_heavy(35.0),
                    da: 2_800.0,
                    armor: 2_500.0,
                    absorption: 0.7,
                    freeze_eligible: false,
                    ..TargetProfile::default()
                },
                cc_eligible: false,
            },
            "celestial" => Scenario {
                name: name.to_string(),
                description: "the celestial benchmark: highest caliber, mixed damage, heavy CC",
                attacker_oa: 2_600.0,
                attacker_crit_damage_pct: 0.0,
                attack_rate: 2.0,
                dps_by_type: {
                    let mut d = [0.0; N_TYPES];
                    d[damage::PHYS as usize] = 1_200.0;
                    d[damage::PIERCE as usize] = 300.0;
                    d[damage::FIRE as usize] = 600.0;
                    d[damage::COLD as usize] = 500.0;
                    d[damage::LIGHTNING as usize] = 500.0;
                    d[damage::AETHER as usize] = 900.0;
                    d[damage::CHAOS as usize] = 900.0;
                    d[damage::VITALITY as usize] = 200.0;
                    d[damage::POISON as usize] = 200.0;
                    d
                },
                hit_size_mix: mix(&[(0.60, 0.4), (0.30, 2.0), (0.10, 4.5)]),
                burst_window_seconds: 8.0,
                burst_percentile: 0.99,
                cc_chance: 0.3,
                cc_duration: 2.5,
                cc_kind: CcKind::preset_kind("celestial"),
                projectile_share: 0.2,
                outgoing: TargetProfile {
                    resists: [60.0; N_TYPES],
                    da: 3_000.0,
                    armor: 4_000.0,
                    absorption: 1.0,
                    freeze_eligible: false,
                    ..TargetProfile::default()
                },
                cc_eligible: false,
            },
            _ => return None,
        };
        Some(scenario)
    }

    /// The six preset names in deterministic order (the survival ensemble
    /// order).
    pub const PRESETS: [&'static str; 6] = [
        "trash-aoe",
        "fast-small-hits",
        "large-burst",
        "spell-burst",
        "sustained-boss",
        "celestial",
    ];

    /// Parse a comma-separated scenario list: each name must be a preset or
    /// the token `all` (every preset in order).
    pub fn parse_list(list: &str) -> Result<Vec<Scenario>, String> {
        if list.trim().eq_ignore_ascii_case("all") {
            return Ok(Self::PRESETS
                .iter()
                .filter_map(|&n| Self::preset(n))
                .collect());
        }
        let mut out = Vec::new();
        for token in list.split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            match Self::preset(token) {
                Some(s) => out.push(s),
                None => {
                    return Err(format!(
                        "unknown scenario {token:?} (scenarios: {})",
                        Self::PRESETS.join(", ")
                    ));
                }
            }
        }
        if out.is_empty() {
            return Err("no scenarios selected".to_string());
        }
        Ok(out)
    }
}

/// The player's folded defense model (M17 §3).
///
/// `block`/`block_chance`/`block_recovery_seconds` come from the equipped
/// shield (`defensiveBlock` / `defensiveBlockChance` / `blockRecoveryTime`,
/// per-slot items). Fumble is not modeled on the
/// player side: the installed data carries no player-side fumble stat (M1
/// coverage: `offensiveFumble*` are attacker stats), so attacker fumble is a
/// documented approximation of the M1 coverage reference. Dodge is modeled
/// as a percent chance to avoid an attack entirely.
#[derive(Debug, Clone, Default)]
pub struct PlayerDefense {
    pub life: f32,
    pub da: f32,
    pub armor: f32,
    /// Armor absorption percent (0-100).
    pub absorption: f32,
    /// Effective (post-difficulty-penalty, uncapped) resists.
    pub resists: [f32; N_TYPES],
    /// Current resist caps.
    pub max_resists: [f32; N_TYPES],
    pub life_regen: f32,
    /// Authored global ADCTH percent for reporting only. Scenario healing is
    /// supplied by the evaluator's target-specific `SustainInput`.
    pub life_leech_pct: f32,
    /// Flat damage absorbed per incoming hit.
    pub damage_absorbed: f32,
    /// Percent of each incoming hit absorbed.
    pub damage_absorbed_pct: f32,
    /// Percent of each incoming attack's magnitude converted into energy
    /// (`characterEnergyAbsorptionPercent`, family 10). RE 2026-08-25
    /// (knowledge/04): the engine feeds `ea × 0.01 × attack magnitude` to
    /// `AddManaSlow` inside `CombatManager::TakeAttack`, while health loss
    /// flows through `ApplyDamage -> SubtractLife` untouched — energy
    /// GENERATION only, never mitigation and never a health-to-energy
    /// conversion. The survival model has no energy pool, so this value is
    /// carried (sheet fold + breaker-payload parity) and reported as an
    /// expected income rate; it never enters the incoming-damage process.
    pub energy_absorption_pct: f32,
    /// Chance (percent) to completely avoid an incoming attack.
    pub dodge_pct: f32,
    /// Percent of incoming projectiles deflected (breaker payloads).
    pub deflect_pct: f32,
    /// Crowd-control duration reduction percent.
    pub cc_resist: f32,
    /// Per-type crowd-control duration reduction percent, applied only
    /// when the scenario's CC stream carries the matching kind (added to
    /// `cc_resist` before the shared cap; see `effective_cc_resist`).
    pub cc_resist_stun: f32,
    pub cc_resist_freeze: f32,
    pub cc_resist_knockdown: f32,
    pub cc_resist_trap: f32,
    pub cc_resist_petrify: f32,
    pub cc_resist_sleep: f32,
    /// Authored cap (`defensiveCrowdControlMaxResist`) of the crowd-control
    /// duration reduction percent. Zero means NO authored cap — the resist
    /// pool then runs uncapped; the model never invents a default cap
    /// (OQ-CC-2/OQ-CC-3).
    pub cc_resist_max: f32,
    /// Shield block amount.
    pub block: f32,
    /// Shield block chance percent.
    pub block_chance: f32,
    /// Authored recovery time of the equipped shield, in seconds.
    pub block_recovery_seconds: f32,
    /// Total reduction to shield recovery time, in percent.
    pub block_recovery_reduction_pct: f32,
}

impl PlayerDefense {
    pub fn from_sheet(sheet: &Sheet) -> Self {
        Self {
            life: sheet.life,
            da: sheet.da,
            armor: sheet.armor,
            absorption: sheet.absorption,
            resists: sheet.resists,
            max_resists: sheet.max_resists,
            life_regen: sheet.life_regen,
            life_leech_pct: sheet.life_leech_pct,
            damage_absorbed: sheet.damage_absorbed,
            damage_absorbed_pct: sheet.damage_absorbed_pct,
            energy_absorption_pct: sheet.energy_absorption_pct,
            dodge_pct: sheet.dodge_pct,
            deflect_pct: 0.0,
            cc_resist: sheet.cc_resist,
            cc_resist_stun: sheet.cc_resist_stun,
            cc_resist_freeze: sheet.cc_resist_freeze,
            cc_resist_knockdown: sheet.cc_resist_knockdown,
            cc_resist_trap: sheet.cc_resist_trap,
            cc_resist_petrify: sheet.cc_resist_petrify,
            cc_resist_sleep: sheet.cc_resist_sleep,
            cc_resist_max: sheet.cc_resist_max,
            block: sheet.block,
            block_chance: sheet.block_chance,
            block_recovery_seconds: sheet.block_recovery_seconds,
            block_recovery_reduction_pct: sheet.block_recovery_reduction_pct,
        }
    }

    /// Shield recovery after the additive character reduction. Installed
    /// data and its localized tooltip identify `blockRecoveryTime` as seconds
    /// and `characterDefensiveBlockRecoveryReduction` as a percentage.
    pub fn effective_block_recovery_seconds(&self) -> f32 {
        self.block_recovery_seconds.max(0.0)
            * (1.0 - self.block_recovery_reduction_pct.clamp(0.0, 100.0) / 100.0)
    }

    /// Per-landed-hit block probability for the deterministic renewal model.
    fn effective_block_probability(&self, landed_hits_per_sec: f32) -> f32 {
        if self.block <= 0.0 || self.block_chance <= 0.0 {
            return 0.0;
        }
        let p = (self.block_chance / 100.0).clamp(0.0, 1.0);
        let recovery = self.effective_block_recovery_seconds();
        p / (1.0 + p * landed_hits_per_sec.max(0.0) * recovery)
    }

    /// The per-type effective resist multiplier (0..1): the resist is capped
    /// at the current maximum, floored at zero damage reduction.
    pub fn resist_mult(&self, t: usize) -> f32 {
        let resist = self.resists[t].min(self.max_resists[t]).max(0.0);
        (1.0 - resist / 100.0).clamp(0.0, 1.0)
    }

    /// The effective CC duration reduction for one scenario CC stream:
    /// generic + the matching per-type resist.
    ///
    /// TENTATIVE join (open question OQ-CC-1): same-type sources sum
    /// additively (GetTotalDefenseType 0x180107440, RE 2026-08-25), but how
    /// the generic bucket joins a per-type resist inside the CalculateStun
    /// caller is unverified; the model assumes sum, flagged by the
    /// confidence component "crowd-control resist join".
    ///
    /// TENTATIVE cap (open questions OQ-CC-2/OQ-CC-3): cap classes exist
    /// per family + generic CC + All (NO Knockdown cap), but the binding
    /// site was never located and no default cap value is verified — all
    /// 242 `defensiveStunMaxResist` data carriers are zero placeholders,
    /// and the only real authored raises (Eye of Reckoning,
    /// hungeringreach) are generic `defensiveCrowdControlMaxResist`. The
    /// model therefore applies min(pool, cap) ONLY where the build carries
    /// an authored cap value; with none, the pool is uncapped (a default
    /// cap would be invented, and a zero cap silently zeroes resists).
    pub fn effective_cc_resist(&self, kind: CcKind) -> f32 {
        let per_type = match kind {
            CcKind::Generic => 0.0,
            CcKind::Stun => self.cc_resist_stun,
            CcKind::Freeze => self.cc_resist_freeze,
            CcKind::Knockdown => self.cc_resist_knockdown,
            CcKind::Trap => self.cc_resist_trap,
            CcKind::Petrify => self.cc_resist_petrify,
            CcKind::Sleep => self.cc_resist_sleep,
        };
        let joined = self.cc_resist + per_type;
        if self.cc_resist_max > 0.0 {
            joined.min(self.cc_resist_max).max(0.0)
        } else {
            joined.max(0.0)
        }
    }
}

/// The defensive payload of one circuit-breaker window.
#[derive(Debug, Clone, Copy, Default)]
pub struct CbPayload {
    pub da: f32,
    pub armor: f32,
    /// Flat absorb per incoming hit while active.
    pub absorb_flat: f32,
    /// Percent absorb while active.
    pub absorb_pct: f32,
    /// Percent energy-absorb while active
    /// (`characterEnergyAbsorptionPercent`, family 10). Report-only income,
    /// carried with full parity so breaker windows keep the sheet state
    /// consistent; never a damage term (RE 2026-08-25).
    pub energy_absorb_pct: f32,
    /// Dodge chance while active.
    pub dodge_pct: f32,
    /// Projectile deflect chance while active.
    pub deflect_pct: f32,
    /// Resist deltas (added to the player's resists).
    pub resists: [f32; N_TYPES],
    /// Max-resist deltas.
    pub max_resists: [f32; N_TYPES],
    /// CC resistance while active (generic plus per-type).
    pub cc_resist: f32,
    pub cc_resist_stun: f32,
    pub cc_resist_freeze: f32,
    pub cc_resist_knockdown: f32,
    pub cc_resist_trap: f32,
    pub cc_resist_petrify: f32,
    pub cc_resist_sleep: f32,
    pub cc_resist_max: f32,
    /// Shield recovery reduction percent while active.
    pub block_recovery_reduction_pct: f32,
}

/// Attacker CC delivered by on-hit defensive procs.
#[derive(Debug, Clone, Copy, Default)]
pub struct AttackerCc {
    /// Stun duration seconds and chance percent per trigger.
    pub stun_duration: f32,
    pub stun_chance: f32,
    /// Attack-speed slow percent and duration seconds per trigger.
    pub slow_pct: f32,
    pub slow_duration: f32,
    /// Fumble percent (attacker damage reduction) and duration seconds.
    pub fumble_pct: f32,
    pub fumble_duration: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CbTrigger {
    /// Life-threshold breaker (Blast Shield, Arcane Will): triggers when
    /// expected health drops to `threshold_pct` percent.
    OnLife { threshold_pct: f32 },
    /// Per-landed-hit proc with an activation chance.
    OnHit { chance_pct: f32 },
    /// Pressed defensive buff; its windows come from the M16 stream.
    ActiveBuff,
}

impl CbTrigger {
    pub fn label(&self) -> String {
        match self {
            CbTrigger::OnLife { threshold_pct } => format!("on-life <={threshold_pct:.0}%"),
            CbTrigger::OnHit { chance_pct } => format!("on-hit {chance_pct:.0}%"),
            CbTrigger::ActiveBuff => "active buff".to_string(),
        }
    }
}

/// One circuit breaker / defensive event (M17 §4).
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    pub path: String,
    pub trigger: CbTrigger,
    /// Buff window length in seconds (0 = instantaneous).
    pub window_seconds: f32,
    /// Internal cooldown in seconds (0 = none).
    pub cooldown_seconds: f32,
    /// The payload applied during the window.
    pub payload: CbPayload,
    /// Attacker CC delivered per trigger (on-hit procs).
    pub attacker_cc: AttackerCc,
    /// Precomputed windows for `ActiveBuff` breakers: `(start, end)` pairs
    /// from the M16 action stream (or the static cadence in static mode).
    pub schedule: Vec<(f64, f64)>,
}

/// Sustained healing inputs: sheet life regen plus the evaluator's
/// target-specific source-aware ADCTH result.
#[derive(Debug, Clone, Copy)]
pub struct SustainInput {
    pub life_regen: f32,
    /// Health returned per second after source eligibility and target
    /// mitigation.
    pub leech_per_sec: f32,
}

/// One circuit breaker's contribution to one scenario's outcome.
#[derive(Debug, Clone)]
pub struct CbOutcome {
    pub path: String,
    pub trigger: String,
    /// Triggers per minute over the simulated horizon (stateful: the
    /// cooldown/window cycle of the stream, not an average).
    pub triggers_per_minute: f32,
    /// Fraction of the horizon the breaker's window (or attacker CC) was
    /// active.
    pub window_uptime: f32,
    /// Expected incoming DPS the breaker removes (single-breaker
    /// counterfactual over its windows).
    pub damage_reduced_per_sec: f32,
}

/// The full outcome metric set of one scenario.
#[derive(Debug, Clone)]
pub struct ScenarioOutcome {
    pub scenario: String,
    pub description: &'static str,
    /// Landed-hit chance (percent) vs the player's DA.
    pub hit_chance_pct: f32,
    /// Landed hits per second (after the DA roll and dodge).
    pub landed_hits_per_sec: f32,
    /// Expected post-mitigation incoming DPS with base defense (no breaker
    /// windows).
    pub incoming_dps_base: f32,
    /// Average incoming DPS over the simulated engagement with breaker
    /// coverage.
    pub incoming_dps_coverage: f32,
    /// Effective sustain per second at the base state: regen + leech ×
    /// (1 − CC fraction).
    pub sustain_per_sec: f32,
    /// Source-aware leech healing per second against this scenario target.
    pub leech_per_sec: f32,
    /// REPORT-ONLY energy income from `characterEnergyAbsorptionPercent`:
    /// landed hits × raw mean hit × pct/100, the `AddManaSlow` rate the
    /// engine would grant (RE 2026-08-25). Approximate: the exact engine
    /// parameter is unlocated and the regen-derived pool cap is unmodeled.
    /// Never consumed by the simulation or any score.
    pub energy_absorbed_per_sec: f32,
    /// Fraction of time the player is CC-vulnerable (0..1).
    pub cc_fraction: f32,
    /// Time to death with no healing (capped at the horizon).
    pub time_to_death_seconds: f32,
    /// Time to death with sustain (capped at the horizon; builds that
    /// outlive it report the horizon and `survived_horizon`).
    pub time_to_death_sustain_seconds: f32,
    /// Whether the build outlived the horizon with sustain.
    pub survived_horizon: bool,
    pub burst_window_seconds: f32,
    pub burst_percentile: f32,
    /// The percentile burst-window damage (mitigated, base state).
    pub burst_damage_percentile: f32,
    /// Whether the build survives the percentile window with breaker
    /// coverage.
    pub burst_survived: bool,
    /// Control: whether it survives the same window without any breaker.
    pub burst_survived_no_cb: bool,
    /// Per-breaker coverage in this scenario.
    pub circuit_breakers: Vec<CbOutcome>,
    /// The aggregation score: `min(TTW-with-sustain, SCORE_CAP_SECONDS)`.
    pub score: f32,
}

/// One ensemble member of the survival objective.
#[derive(Debug, Clone, Copy)]
pub struct ScenarioSpec {
    pub name: &'static str,
    pub weight: f32,
}

impl ScenarioSpec {
    pub fn preset(name: &'static str) -> Option<Self> {
        Scenario::preset(name).map(|_| Self { name, weight: 1.0 })
    }
}

/// The default M17 scenario ensemble: all six presets with unit weights.
pub fn default_scenarios() -> Vec<ScenarioSpec> {
    Scenario::PRESETS
        .iter()
        .filter_map(|&n| ScenarioSpec::preset(n))
        .collect()
}

/// Survival ensemble configuration (M17 wiring, reusing the M15 aggregation
/// machinery).
#[derive(Debug, Clone)]
pub struct SurvivalConfig {
    pub scenarios: Vec<ScenarioSpec>,
    pub aggregation: Aggregation,
    /// Primary scenario name (for `PrimaryWithFloor`).
    pub primary: Option<String>,
    /// Hard per-scenario floors: TTW-with-sustain seconds, e.g.
    /// `("celestial", 1.5)` means the celestial scenario must keep the build
    /// alive at least 1.5 s.
    pub floors: Vec<(String, f32)>,
    /// Difficulty whose player resistance penalties apply.
    pub difficulty: Difficulty,
}

impl Default for SurvivalConfig {
    fn default() -> Self {
        Self {
            scenarios: default_scenarios(),
            aggregation: Aggregation::WorstProfile,
            primary: None,
            floors: Vec::new(),
            difficulty: Difficulty::Ascendant,
        }
    }
}

impl SurvivalConfig {
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.scenarios.iter().position(|s| s.name == name)
    }

    pub fn primary_index(&self) -> Option<usize> {
        let p = self.primary.as_deref()?;
        self.index_of(p)
    }
}

/// The ensemble scores of a survival evaluation.
#[derive(Debug, Clone)]
pub struct SurvivalScores {
    pub outcomes: Vec<ScenarioOutcome>,
    /// Aggregated objective per the configured mode over the per-scenario
    /// scores (`min(TTW-with-sustain, SCORE_CAP_SECONDS)`).
    pub aggregate: f32,
    /// The primary scenario's score (0 when unset).
    pub primary_score: f32,
    /// The worst scenario's name (lowest score).
    pub worst_scenario: Option<String>,
    /// Normalized sum of the per-scenario floor deficits (0 when
    /// satisfied/unset).
    pub floor_deficit: f32,
    /// Per-floor normalized deficits, aligned with `SurvivalConfig::floors`.
    pub floor_deficits: Vec<f32>,
}

impl SurvivalScores {
    /// Aggregate the per-scenario outcomes and compute the floor deficits.
    pub fn compute(cfg: &SurvivalConfig, outcomes: Vec<ScenarioOutcome>) -> Self {
        let scores: Vec<f32> = outcomes.iter().map(|o| o.score).collect();
        let weighted: Vec<(f32, f32)> = cfg
            .scenarios
            .iter()
            .zip(&scores)
            .filter(|(s, _)| s.weight > 0.0)
            .map(|(s, v)| (s.weight, *v))
            .collect();
        let primary_score = cfg
            .primary_index()
            .and_then(|i| scores.get(i).copied())
            .unwrap_or(0.0);
        let aggregate = gd_evaluator::ensemble::aggregate_with(
            cfg.aggregation,
            &weighted,
            cfg.primary_index().and_then(|i| scores.get(i).copied()),
        );
        let mut floor_deficits = Vec::with_capacity(cfg.floors.len());
        let mut floor_deficit = 0.0;
        for (name, floor) in &cfg.floors {
            let actual = cfg
                .index_of(name)
                .and_then(|i| scores.get(i).copied())
                .unwrap_or(0.0);
            let d = (floor - actual).max(0.0) / floor.max(1.0);
            floor_deficits.push(d);
            floor_deficit += d;
        }
        let worst_scenario = outcomes
            .iter()
            .min_by(|a, b| a.score.partial_cmp(&b.score).unwrap())
            .map(|o| o.scenario.clone());
        Self {
            outcomes,
            aggregate,
            primary_score,
            worst_scenario,
            floor_deficit,
            floor_deficits,
        }
    }
}

/// The full survival report of one build.
#[derive(Debug, Clone)]
pub struct SurvivalReport {
    pub scores: SurvivalScores,
    /// The defense the scenarios were evaluated against (post
    /// active-buff-leak subtraction and difficulty penalties).
    pub defense: PlayerDefense,
    /// The build's circuit breakers (data-derived).
    pub circuit_breakers: Vec<CircuitBreaker>,
}

// ---------------------------------------------------------------------------
// Deterministic incoming-damage math
// ---------------------------------------------------------------------------

/// Inverse standard-normal CDF (Acklam's rational approximation), used for
/// the burst-window percentiles. Deterministic, no RNG.
#[allow(clippy::excessive_precision)]
fn inv_normal(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969683028665376e+01,
        2.209460984245205e+02,
        -2.759285104469687e+02,
        1.383577518672690e+02,
        -3.066479806614716e+01,
        2.506628277459239e+00,
    ];
    const B: [f64; 5] = [
        -5.447609879822406e+01,
        1.615858368580409e+02,
        -1.556989798598866e+02,
        6.680131188771972e+01,
        -1.328068155288572e+01,
    ];
    const C: [f64; 6] = [
        -7.784894002430293e-03,
        -3.223964580411365e-01,
        -2.400758277161838e+00,
        -2.549732539343734e+00,
        4.374664141464968e+00,
        2.938163982698783e+00,
    ];
    const D: [f64; 4] = [
        7.784695709041462e-03,
        3.224671290700398e-01,
        2.445134137142996e+00,
        3.754408661907416e+00,
    ];
    const PLOW: f64 = 0.02425;
    const PHIGH: f64 = 1.0 - PLOW;
    let p = p.clamp(1e-300, 1.0 - 1e-16);
    if p < PLOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= PHIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// The expected incoming process of one scenario against one defense state.
/// Returns `(landed hits/s, per-hit mean, per-hit second moment, incoming
/// DPS, CC fraction)`.
///
/// Deterministic expectations: the OA/DA roll enters as the expected hit
/// chance and the expected crit multiplier per landed hit (`crit_mult /
/// pth`), dodge/deflect as an avoidance fraction, block as its cooldown-
/// adjusted expected reduction per hit, and armor as the per-hit factor of
/// the physical portion (nonlinear in hit size, so evaluated per mixture
/// bin). The burst second moment remains approximate: it squares the
/// expected post-block damage rather than modeling the Bernoulli block event.
#[allow(clippy::too_many_arguments)]
fn incoming_process(
    scenario: &Scenario,
    d: &PlayerDefense,
    attacker_cc: f32,
) -> (f32, f32, f32, f32, f32) {
    let p = damage::pth(scenario.attacker_oa, d.da);
    let hit_chance = (p / 100.0).clamp(0.0, 1.0);
    // The expected per-attack multiplier (includes the miss band); the
    // conditional per-landed-hit multiplier is `crit_mult / hit_chance`.
    let crit = damage::crit_mult(
        scenario.attacker_oa,
        d.da,
        scenario.attacker_crit_damage_pct,
    );
    let crit_cond = if hit_chance > 1e-6 {
        crit / hit_chance
    } else {
        0.0
    };
    let avoid = (d.dodge_pct + scenario.projectile_share * d.deflect_pct).clamp(0.0, 100.0) / 100.0;
    let rate = scenario.attack_rate.max(0.0) * (1.0 - attacker_cc.clamp(0.0, 1.0));
    let landed = rate * hit_chance * (1.0 - avoid);
    let block_probability = d.effective_block_probability(landed) as f64;

    let mut mean = 0.0f64;
    let mut second = 0.0f64;
    for &(frac, mult) in &scenario.hit_size_mix {
        let mut raw = 0.0f64;
        for t in 0..N_TYPES {
            let h = scenario.dps_by_type[t] / scenario.attack_rate.max(1e-9) * mult;
            let phys = t == damage::PHYS as usize;
            let post_resist = h * d.resist_mult(t);
            let factor = if phys {
                damage::armor_factor_post_resist(d.armor, d.absorption / 100.0, post_resist) as f64
            } else {
                1.0
            };
            raw += post_resist as f64 * factor;
        }
        // Block (expected value per hit), then % absorb (damage absorption
        // only), then flat absorb. Energy absorption is NOT a damage term:
        // CombatManager::TakeAttack feeds it to AddManaSlow (energy income)
        // while ApplyDamage -> SubtractLife never reads it (RE 2026-08-25,
        // knowledge/04). It is reported per scenario, never folded here.
        let blocked = block_probability * (d.block.max(0.0) as f64).min(raw);
        let after = ((raw - blocked)
            * (1.0 - (d.damage_absorbed_pct / 100.0).clamp(0.0, 1.0) as f64)
            - d.damage_absorbed as f64)
            .max(0.0);
        let after = after * crit_cond as f64;
        mean += frac as f64 * after;
        second += frac as f64 * after * after;
    }
    let incoming = landed * mean as f32;
    // Family 9: the scenario's CC stream carries one kind; generic and the
    // matching per-type resist join per `effective_cc_resist` (tentative
    // sum, cap bound only when authored — OQ-CC-1/2/3).
    let cc_resist_eff = d.effective_cc_resist(scenario.cc_kind);
    let cc_duration_eff = scenario
        .cc_duration
        .mul_add(1.0 - cc_resist_eff / 100.0, 0.0)
        .max(0.0);
    let cc_fraction = (landed * scenario.cc_chance * cc_duration_eff).clamp(0.0, 1.0);
    (landed, mean as f32, second as f32, incoming, cc_fraction)
}

/// The percentile burst-window damage of a compound-Poisson process: the
/// normal approximation `λTμ + Φ⁻¹(p)·√(λT·E[X²])` over the mixture's second
/// moment.
fn burst_percentile_damage(
    landed: f32,
    mean: f32,
    second_moment: f32,
    window: f32,
    percentile: f32,
) -> f32 {
    let lambda_t = (landed * window).max(0.0) as f64;
    let mean_d = (landed * mean * window).max(0.0) as f64;
    let variance = (lambda_t * second_moment as f64).max(0.0);
    let z = inv_normal(percentile.clamp(1e-6, 0.999) as f64);
    (mean_d + z * variance.sqrt()).max(0.0) as f32
}

// ---------------------------------------------------------------------------
// The deterministic health simulation
// ---------------------------------------------------------------------------

/// The joint simulation state of every circuit breaker.
#[derive(Clone)]
struct SimCb {
    breaker: CircuitBreaker,
    /// Earliest time the breaker may trigger again.
    ready_at: f64,
    /// Window expiry; `NEG_INFINITY` when inactive.
    window_end: f64,
    triggers: u64,
    active_time: f64,
    /// Intervals the breaker's window was active (for counterfactual
    /// attribution).
    active_intervals: Vec<(f64, f64)>,
}

/// The deterministic health simulation over one scenario.
struct HealthSim<'a> {
    scenario: &'a Scenario,
    base: &'a PlayerDefense,
    sustain: SustainInput,
    cbs: Vec<SimCb>,
    t: f64,
    life: f64,
    horizon: f64,
    /// Accumulated incoming DPS × dt (coverage average).
    coverage_acc: f64,
    /// Whether breaker windows are enabled at all (the `no_cb` control).
    cbs_enabled: bool,
}

impl<'a> HealthSim<'a> {
    fn new(
        scenario: &'a Scenario,
        base: &'a PlayerDefense,
        sustain: SustainInput,
        cbs: Vec<CircuitBreaker>,
        horizon: f64,
        cbs_enabled: bool,
    ) -> Self {
        Self {
            scenario,
            base,
            sustain,
            cbs: cbs
                .into_iter()
                .map(|breaker| SimCb {
                    breaker,
                    ready_at: 0.0,
                    window_end: f64::NEG_INFINITY,
                    triggers: 0,
                    active_time: 0.0,
                    active_intervals: Vec::new(),
                })
                .collect(),
            t: 0.0,
            life: base.life as f64,
            horizon,
            coverage_acc: 0.0,
            cbs_enabled,
        }
    }

    /// The defense state at `t`: the base defense plus every active
    /// breaker's payload.
    fn defense_state(&self) -> PlayerDefense {
        let mut d = self.base.clone();
        if self.cbs_enabled {
            for cb in &self.cbs {
                if self.cb_active(cb) {
                    apply_payload(&mut d, &cb.breaker.payload);
                }
            }
        }
        d
    }

    /// Whether a breaker's window is active at `t` (schedule-based for
    /// active-buff breakers).
    fn cb_active(&self, cb: &SimCb) -> bool {
        match cb.breaker.trigger {
            CbTrigger::ActiveBuff => cb
                .breaker
                .schedule
                .iter()
                .any(|&(s, e)| self.t >= s && self.t < e),
            _ => self.t < cb.window_end,
        }
    }

    /// The next schedule boundary of an active-buff breaker at or after `t`.
    fn next_buff_boundary(&self, cb: &SimCb) -> Option<f64> {
        for &(s, e) in &cb.breaker.schedule {
            if e > self.t + 1e-12 {
                return Some(if self.t < s { s } else { e });
            }
        }
        None
    }

    /// The expected incoming DPS and CC fraction of the current state, with
    /// the on-hit breakers' attacker CC folded in.
    fn rates(&self, d: &PlayerDefense) -> (f32, f32) {
        let (landed, _, _, incoming, cc) = incoming_process(self.scenario, d, 0.0);
        if !self.cbs_enabled || !self.scenario.cc_eligible {
            return (incoming, cc);
        }
        let mut cc_uptime = 0.0;
        for cb in &self.cbs {
            let CbTrigger::OnHit { chance_pct } = cb.breaker.trigger else {
                continue;
            };
            let p = (chance_pct / 100.0).clamp(0.0, 1.0) as f64;
            let c = cb.breaker.cooldown_seconds.max(0.0) as f64;
            let trigger_rate = if c > 0.0 {
                p * landed as f64 / (1.0 + p * landed as f64 * c)
            } else {
                p * landed as f64
            };
            let cc = &cb.breaker.attacker_cc;
            let stun =
                (trigger_rate * cc.stun_duration as f64 * (cc.stun_chance / 100.0) as f64).min(1.0);
            let slow =
                (trigger_rate * cc.slow_duration as f64).min(1.0) * (cc.slow_pct as f64 / 100.0);
            let fumble = (trigger_rate * cc.fumble_duration as f64).min(1.0)
                * (cc.fumble_pct as f64 / 100.0);
            cc_uptime += stun + slow + fumble;
        }
        let attacker_cc = cc_uptime.min(1.0) as f32;
        if attacker_cc > 0.0 {
            let (_, _, _, incoming2, cc2) = incoming_process(self.scenario, d, attacker_cc);
            return (incoming2, cc2);
        }
        (incoming, cc)
    }

    /// The effective sustain: regen + leech × (1 − CC fraction).
    fn sustain_eff(&self, cc_fraction: f32) -> f64 {
        (self.sustain.life_regen + self.sustain.leech_per_sec * (1.0 - cc_fraction.clamp(0.0, 1.0)))
            .max(0.0) as f64
    }

    /// Trigger every on-life breaker whose threshold is crossed at `t`.
    /// Returns whether any triggered (the rates changed).
    fn trigger_at(&mut self, t: f64) -> bool {
        if !self.cbs_enabled {
            return false;
        }
        let mut any = false;
        for cb in &mut self.cbs {
            let CbTrigger::OnLife { threshold_pct } = cb.breaker.trigger else {
                continue;
            };
            let threshold = threshold_pct as f64 / 100.0 * self.base.life as f64;
            if self.life <= threshold + 1e-9 && cb.ready_at <= t + 1e-9 && self.t >= cb.window_end {
                cb.triggers += 1;
                cb.window_end = t + cb.breaker.window_seconds as f64;
                cb.ready_at = t + cb.breaker.cooldown_seconds as f64;
                cb.active_intervals.push((t, cb.window_end));
                any = true;
            }
        }
        any
    }

    /// Advance the simulation until death or the horizon. Returns the death
    /// time (or the horizon) and whether the horizon was reached.
    fn run(mut self) -> SimResult {
        loop {
            if self.t >= self.horizon {
                return SimResult {
                    death_time: self.horizon,
                    survived: true,
                    cbs: self.cbs,
                    coverage_acc: self.coverage_acc,
                };
            }
            if self.life <= 0.0 {
                return SimResult {
                    death_time: self.t,
                    survived: false,
                    cbs: self.cbs,
                    coverage_acc: self.coverage_acc,
                };
            }
            // Trigger check at the current time (window expired / cooldown
            // ready while below the threshold).
            if self.trigger_at(self.t) {
                continue;
            }
            let d = self.defense_state();
            let (incoming, cc_fraction) = self.rates(&d);
            let sustain = self.sustain_eff(cc_fraction);
            let net = sustain - incoming as f64;
            // The active state during the upcoming step (windows active at
            // its start); accumulated over the step length below.
            let step_active: Vec<bool> = if self.cbs_enabled {
                self.cbs.iter().map(|cb| self.cb_active(cb)).collect()
            } else {
                Vec::new()
            };

            // The next event: the earliest window end, cooldown ready, buff
            // boundary, on-life threshold crossing, or death.
            let mut next = self.horizon;
            if self.cbs_enabled {
                for cb in &self.cbs {
                    if self.t < cb.window_end {
                        next = next.min(cb.window_end);
                    }
                    if cb.ready_at > self.t {
                        next = next.min(cb.ready_at);
                    }
                    if matches!(cb.breaker.trigger, CbTrigger::ActiveBuff)
                        && let Some(b) = self.next_buff_boundary(cb)
                    {
                        next = next.min(b);
                    }
                }
            }
            // The earliest on-life threshold crossing under the current
            // rates (each breaker has its own threshold; only breakers
            // ready now can trigger at the crossing).
            let mut crossing = None;
            if net < 0.0 && self.cbs_enabled {
                for cb in &self.cbs {
                    let CbTrigger::OnLife { threshold_pct } = cb.breaker.trigger else {
                        continue;
                    };
                    let threshold = threshold_pct as f64 / 100.0 * self.base.life as f64;
                    if self.life > threshold + 1e-9 && cb.ready_at <= self.t + 1e-9 {
                        let t_x = self.t + (self.life - threshold) / (-net);
                        crossing = Some(crossing.map_or(t_x, |c: f64| c.min(t_x)));
                    }
                }
            }
            if let Some(t_x) = crossing {
                next = next.min(t_x);
            }
            let t_death = if net < 0.0 {
                self.t + self.life / (-net)
            } else {
                self.horizon
            };
            next = next.min(t_death);

            let dt = (next - self.t).max(0.0);
            if dt == 0.0 {
                // No progress possible (a degenerate state): advance to the
                // horizon to avoid an infinite loop.
                self.coverage_acc += incoming as f64 * (self.horizon - self.t);
                self.t = self.horizon;
                continue;
            }
            let mut died = false;
            if next >= t_death && t_death < self.horizon {
                died = true;
                self.t = t_death;
                self.life = 0.0;
            } else {
                self.life = (self.life + net * dt).max(0.0);
                self.t = next;
            }
            self.coverage_acc += incoming as f64 * dt;
            for (cb, active) in self.cbs.iter_mut().zip(&step_active) {
                if *active {
                    cb.active_time += dt;
                }
            }
            if died {
                return SimResult {
                    death_time: self.t,
                    survived: false,
                    cbs: self.cbs,
                    coverage_acc: self.coverage_acc,
                };
            }
        }
    }
}

struct SimResult {
    death_time: f64,
    survived: bool,
    cbs: Vec<SimCb>,
    coverage_acc: f64,
}

fn apply_payload(d: &mut PlayerDefense, p: &CbPayload) {
    d.da += p.da;
    d.armor += p.armor;
    d.damage_absorbed += p.absorb_flat;
    d.damage_absorbed_pct += p.absorb_pct;
    d.energy_absorption_pct += p.energy_absorb_pct;
    d.dodge_pct += p.dodge_pct;
    d.deflect_pct += p.deflect_pct;
    for t in 0..N_TYPES {
        d.resists[t] += p.resists[t];
        d.max_resists[t] += p.max_resists[t];
    }
    d.cc_resist += p.cc_resist;
    d.cc_resist_stun += p.cc_resist_stun;
    d.cc_resist_freeze += p.cc_resist_freeze;
    d.cc_resist_knockdown += p.cc_resist_knockdown;
    d.cc_resist_trap += p.cc_resist_trap;
    d.cc_resist_petrify += p.cc_resist_petrify;
    d.cc_resist_sleep += p.cc_resist_sleep;
    d.cc_resist_max += p.cc_resist_max;
    d.block_recovery_reduction_pct += p.block_recovery_reduction_pct;
}

/// Remove every active-buff breaker's payload from the sheet-derived defense
/// (the full-health baseline leaks pressed-buff stats as permanent); the
/// payloads are re-applied during the breakers' windows.
pub fn subtract_active_buff_leaks(breakers: &[CircuitBreaker], defense: &mut PlayerDefense) {
    for cb in breakers {
        if !matches!(cb.trigger, CbTrigger::ActiveBuff) {
            continue;
        }
        let mut subtract = CbPayload {
            da: -cb.payload.da,
            armor: -cb.payload.armor,
            absorb_flat: -cb.payload.absorb_flat,
            absorb_pct: -cb.payload.absorb_pct,
            energy_absorb_pct: -cb.payload.energy_absorb_pct,
            dodge_pct: -cb.payload.dodge_pct,
            deflect_pct: -cb.payload.deflect_pct,
            cc_resist: -cb.payload.cc_resist,
            cc_resist_stun: -cb.payload.cc_resist_stun,
            cc_resist_freeze: -cb.payload.cc_resist_freeze,
            cc_resist_knockdown: -cb.payload.cc_resist_knockdown,
            cc_resist_trap: -cb.payload.cc_resist_trap,
            cc_resist_petrify: -cb.payload.cc_resist_petrify,
            cc_resist_sleep: -cb.payload.cc_resist_sleep,
            cc_resist_max: -cb.payload.cc_resist_max,
            block_recovery_reduction_pct: -cb.payload.block_recovery_reduction_pct,
            resists: [0.0; N_TYPES],
            max_resists: [0.0; N_TYPES],
        };
        for t in 0..N_TYPES {
            subtract.resists[t] = -cb.payload.resists[t];
            subtract.max_resists[t] = -cb.payload.max_resists[t];
        }
        apply_payload(defense, &subtract);
    }
}

/// Counterfactual single-breaker contribution: over the breaker's active
/// intervals, the incoming rate with only this breaker active vs the base.
fn breaker_contribution(
    scenario: &Scenario,
    base: &PlayerDefense,
    breaker: &CircuitBreaker,
    intervals: &[(f64, f64)],
    horizon: f64,
) -> f32 {
    if intervals.is_empty() || horizon <= 0.0 {
        return 0.0;
    }
    let mut with = base.clone();
    apply_payload(&mut with, &breaker.payload);
    let (_, _, _, r_base, _) = incoming_process(scenario, base, 0.0);
    let (_, _, _, r_with, _) = incoming_process(scenario, &with, 0.0);
    let reduced = (r_base as f64 - r_with as f64).max(0.0);
    let total: f64 = intervals
        .iter()
        .map(|&(s, e)| (e - s).max(0.0))
        .sum::<f64>()
        * reduced;
    (total / horizon) as f32
}

/// The on-hit breaker's CC metrics: the base incoming rate vs the rate with
/// the proc's stun/slow/fumble uptime applied, plus the proc's CC uptime and
/// trigger rate (the §8.1 renewal rate on the scenario's landed-hit stream).
fn onhit_metrics(
    scenario: &Scenario,
    defense: &PlayerDefense,
    cb: &CircuitBreaker,
) -> (f32, f32, f32) {
    let (landed, _, _, r_base, _) = incoming_process(scenario, defense, 0.0);
    let CbTrigger::OnHit { chance_pct } = cb.trigger else {
        return (0.0, 0.0, 0.0);
    };
    let p = (chance_pct / 100.0).clamp(0.0, 1.0) as f64;
    let c = cb.cooldown_seconds.max(0.0) as f64;
    let trigger_rate = if c > 0.0 {
        p * landed as f64 / (1.0 + p * landed as f64 * c)
    } else {
        p * landed as f64
    };
    let cc = &cb.attacker_cc;
    let stun = (trigger_rate * cc.stun_duration as f64 * (cc.stun_chance / 100.0) as f64).min(1.0);
    let slow = (trigger_rate * cc.slow_duration as f64).min(1.0) * (cc.slow_pct as f64 / 100.0);
    let fumble =
        (trigger_rate * cc.fumble_duration as f64).min(1.0) * (cc.fumble_pct as f64 / 100.0);
    let uptime = (stun + slow + fumble).min(1.0) as f32;
    let reduced = if scenario.cc_eligible && uptime > 0.0 {
        let (_, _, _, r_cc, _) = incoming_process(scenario, defense, uptime);
        (r_base - r_cc).max(0.0)
    } else {
        0.0
    };
    (uptime, (trigger_rate * 60.0) as f32, reduced)
}

/// Evaluate one scenario end to end: the TTW simulations (no healing and
/// with sustain), the burst-percentile survival checks, CC exposure, and the
/// breaker coverage.
pub fn evaluate_scenario(
    scenario: &Scenario,
    defense: &PlayerDefense,
    sustain: SustainInput,
    breakers: Vec<CircuitBreaker>,
) -> ScenarioOutcome {
    let (landed, mean, second, incoming, cc_fraction) = incoming_process(scenario, defense, 0.0);
    let burst_damage = burst_percentile_damage(
        landed,
        mean,
        second,
        scenario.burst_window_seconds,
        scenario.burst_percentile,
    );

    // TTW with no healing (breakers still trigger — they are part of the
    // build's defense).
    let no_heal = HealthSim::new(
        scenario,
        defense,
        SustainInput {
            life_regen: 0.0,
            leech_per_sec: 0.0,
        },
        breakers.clone(),
        HORIZON_SECONDS as f64,
        true,
    )
    .run();

    // TTW with sustain.
    let with_sustain = HealthSim::new(
        scenario,
        defense,
        sustain,
        breakers.clone(),
        HORIZON_SECONDS as f64,
        true,
    )
    .run();

    // The burst: the percentile window realized as a uniform rate multiplier
    // over the window, with and without breaker coverage.
    let window_mean = (incoming as f64) * scenario.burst_window_seconds as f64;
    let rho = if window_mean > 0.0 {
        (burst_damage as f64 / window_mean).max(1.0)
    } else {
        1.0
    };
    let burst_survived = burst_sim(
        scenario,
        defense,
        sustain,
        breakers.clone(),
        rho,
        scenario.burst_window_seconds as f64,
        true,
    );
    let burst_survived_no_cb = burst_sim(
        scenario,
        defense,
        sustain,
        breakers.clone(),
        rho,
        scenario.burst_window_seconds as f64,
        false,
    );

    // Per-breaker coverage from the with-sustain run.
    let horizon = HORIZON_SECONDS as f64;
    let mut cb_outcomes = Vec::with_capacity(with_sustain.cbs.len());
    for sim_cb in &with_sustain.cbs {
        let cb = &sim_cb.breaker;
        let (contribution, triggers_per_minute, window_uptime) = match cb.trigger {
            CbTrigger::OnHit { .. } => {
                let (uptime, tpm, reduced) = onhit_metrics(scenario, defense, cb);
                (reduced, tpm, uptime)
            }
            CbTrigger::ActiveBuff => {
                let intervals: Vec<(f64, f64)> = cb
                    .schedule
                    .iter()
                    .filter(|&&(s, e)| s < horizon && e > 0.0)
                    .map(|&(s, e)| (s, e.min(horizon)))
                    .collect();
                let contribution = breaker_contribution(scenario, defense, cb, &intervals, horizon);
                let uptime = (intervals
                    .iter()
                    .map(|&(s, e)| (e - s).max(0.0))
                    .sum::<f64>()
                    / horizon)
                    .min(1.0) as f32;
                (contribution, 0.0, uptime)
            }
            _ => {
                let contribution =
                    breaker_contribution(scenario, defense, cb, &sim_cb.active_intervals, horizon);
                let tpm = sim_cb.triggers as f64 * 60.0 / horizon;
                let uptime = sim_cb.active_time / horizon;
                (contribution, tpm as f32, uptime.min(1.0) as f32)
            }
        };
        cb_outcomes.push(CbOutcome {
            path: cb.path.clone(),
            trigger: cb.trigger.label(),
            triggers_per_minute,
            window_uptime,
            damage_reduced_per_sec: contribution,
        });
    }

    let ttw_no_heal = no_heal.death_time.min(HORIZON_SECONDS as f64) as f32;
    let ttw_sustain = with_sustain.death_time.min(HORIZON_SECONDS as f64) as f32;
    let incoming_coverage = if with_sustain.death_time > 0.0 {
        (with_sustain.coverage_acc / with_sustain.death_time) as f32
    } else {
        incoming
    };
    let sustain_per_sec =
        sustain.life_regen + sustain.leech_per_sec * (1.0 - cc_fraction.clamp(0.0, 1.0));
    // Report-only energy absorption income (family 10): the raw (pre-
    // mitigation) mean hit × landed rate × pct. The hit-size mixture is
    // normalized to mean 1, so the raw mean per attack is the total DPS
    // divided by the attack rate.
    let raw_mean_hit = scenario.dps_by_type.iter().sum::<f32>() / scenario.attack_rate.max(1e-9);
    let energy_absorbed_per_sec =
        landed * raw_mean_hit * defense.energy_absorption_pct.max(0.0) / 100.0;
    ScenarioOutcome {
        scenario: scenario.name.to_string(),
        description: scenario.description,
        hit_chance_pct: (damage::pth(scenario.attacker_oa, defense.da) / 100.0).clamp(0.0, 1.0)
            * 100.0,
        landed_hits_per_sec: landed,
        incoming_dps_base: incoming,
        incoming_dps_coverage: incoming_coverage,
        sustain_per_sec,
        leech_per_sec: sustain.leech_per_sec,
        energy_absorbed_per_sec,
        cc_fraction,
        time_to_death_seconds: ttw_no_heal,
        time_to_death_sustain_seconds: ttw_sustain,
        survived_horizon: with_sustain.survived,
        burst_window_seconds: scenario.burst_window_seconds,
        burst_percentile: scenario.burst_percentile,
        burst_damage_percentile: burst_damage,
        burst_survived,
        burst_survived_no_cb,
        circuit_breakers: cb_outcomes,
        score: ttw_sustain.min(SCORE_CAP_SECONDS),
    }
}

/// The burst episode: run the health sim over the window with every
/// incoming rate scaled by `rho` (the percentile event).
fn burst_sim(
    scenario: &Scenario,
    defense: &PlayerDefense,
    sustain: SustainInput,
    breakers: Vec<CircuitBreaker>,
    rho: f64,
    window: f64,
    cbs_enabled: bool,
) -> bool {
    let scaled = Scenario {
        dps_by_type: std::array::from_fn(|t| scenario.dps_by_type[t] * rho as f32),
        ..scenario.clone()
    };
    let sim = HealthSim::new(&scaled, defense, sustain, breakers, window, cbs_enabled);
    sim.run().survived
}

// ---------------------------------------------------------------------------
// Evaluator integration: circuit-breaker extraction and the survival report
// ---------------------------------------------------------------------------

use gd_evaluator::build::{BuildResult, DpsContext, Evaluator};
use gd_model::build_spec::Build;
use gd_model::charsheet::{self, CharConfig};
use gd_model::rotation_report::{ActionKind, RotationReport};
use gd_model::vocab::SparseStat;
use gd_rotation::{RotationConfig, evaluate_rotation_targets};

/// The pressed defensive-buff templates whose payloads are modeled as
/// stream-scheduled circuit breakers (Arcane Shield and friends).
fn is_pressed_buff(type_name: &str) -> bool {
    matches!(
        type_name,
        "Skill_BuffSelfDuration" | "Skill_BuffRadius" | "Skill_BuffSelfImmobilize"
    )
}

/// Whether a payload carries anything the survival model can use.
fn payload_has_defense(p: &CbPayload) -> bool {
    p.da != 0.0
        || p.armor != 0.0
        || p.absorb_flat != 0.0
        || p.absorb_pct != 0.0
        || p.energy_absorb_pct != 0.0
        || p.dodge_pct != 0.0
        || p.deflect_pct != 0.0
        || p.cc_resist != 0.0
        || p.cc_resist_stun != 0.0
        || p.cc_resist_freeze != 0.0
        || p.cc_resist_knockdown != 0.0
        || p.cc_resist_trap != 0.0
        || p.cc_resist_petrify != 0.0
        || p.cc_resist_sleep != 0.0
        || p.block_recovery_reduction_pct != 0.0
        || p.resists.iter().any(|&v| v != 0.0)
        || p.max_resists.iter().any(|&v| v != 0.0)
}

/// The vocab indices of every CB-relevant field, resolved once per
/// extraction call (the string `format!`s and lookups would otherwise
/// dominate the hot path — this is called per search candidate).
struct CbRefs {
    da: u16,
    da_mod: u16,
    armor: u16,
    armor_mod: u16,
    absorb_flat: u16,
    absorb_pct: u16,
    energy_absorb_pct: u16,
    dodge: u16,
    deflect: u16,
    cc_resist: u16,
    cc_resist_stun: u16,
    cc_resist_freeze: u16,
    cc_resist_knockdown: u16,
    cc_resist_trap: u16,
    cc_resist_petrify: u16,
    cc_resist_sleep: u16,
    cc_resist_max: u16,
    block_recovery_reduction_pct: u16,
    /// Gear/buff retaliation slow-attack-speed riders (M23 fields family
    /// 11): percent, duration seconds, and the per-hit chance gate.
    retal_slow_pct: u16,
    retal_slow_duration: u16,
    retal_chance: u16,
    all_res: u16,
    all_max: u16,
    elemental: u16,
    resist: [u16; N_TYPES],
    resist_mod: [u16; N_TYPES],
    max_resist: [u16; N_TYPES],
    life_monitor: u16,
    active_duration: u16,
    cooldown_time: u16,
    on_hit_chance: u16,
    stun_min: u16,
    stun_max: u16,
    stun_chance: u16,
    slow_pct: u16,
    slow_duration: u16,
    fumble_pct: u16,
    fumble_duration: u16,
    cdr: u16,
    cdr_mod: u16,
}

fn cb_refs(vocab: &gd_model::vocab::StatVocab) -> CbRefs {
    let g = |n: &str| vocab.get(n).unwrap_or(u16::MAX);
    CbRefs {
        da: g("characterDefensiveAbility"),
        da_mod: g("characterDefensiveAbilityModifier"),
        armor: g("defensiveProtection"),
        armor_mod: g("defensiveProtectionModifier"),
        absorb_flat: g("damageAbsorption"),
        absorb_pct: g("damageAbsorptionPercent"),
        energy_absorb_pct: g("characterEnergyAbsorptionPercent"),
        dodge: g("characterDodgePercent"),
        deflect: g("characterDeflectProjectile"),
        cc_resist: g("defensiveCrowdControl"),
        cc_resist_stun: g("defensiveStun"),
        cc_resist_freeze: g("defensiveFreeze"),
        cc_resist_knockdown: g("defensiveKnockdown"),
        cc_resist_trap: g("defensiveTrap"),
        cc_resist_petrify: g("defensivePetrify"),
        cc_resist_sleep: g("defensiveSleep"),
        cc_resist_max: g("defensiveCrowdControlMaxResist"),
        block_recovery_reduction_pct: g("characterDefensiveBlockRecoveryReduction"),
        // M23 fields family 11: retaliation slow-attack-speed riders on
        // armor/jewelry/offhands and sheet-folded passives ("X% reduction to
        // enemy attack speed" retaliation payloads). The chance field is
        // authored only on chance-gated affixes; absent means the payload
        // applies on every landed hit.
        retal_slow_pct: g("retaliationSlowAttackSpeedMin"),
        retal_slow_duration: g("retaliationSlowAttackSpeedDurationMin"),
        retal_chance: g("retaliationSlowAttackSpeedChance"),
        all_res: g("defensiveAllResistance"),
        all_max: g("defensiveAllMaxResist"),
        elemental: g("defensiveElementalResistance"),
        resist: std::array::from_fn(|t| g(&format!("defensive{}", damage::field_name(t as u8)))),
        resist_mod: std::array::from_fn(|t| {
            g(&format!("defensive{}Modifier", damage::field_name(t as u8)))
        }),
        max_resist: std::array::from_fn(|t| {
            g(&format!(
                "defensive{}MaxResist",
                damage::field_name(t as u8)
            ))
        }),
        life_monitor: g("lifeMonitorPercent"),
        active_duration: g("skillActiveDuration"),
        cooldown_time: g("skillCooldownTime"),
        on_hit_chance: g("onHitActivationChance"),
        stun_min: g("offensiveStunMin"),
        stun_max: g("offensiveStunMax"),
        stun_chance: g("offensiveStunChance"),
        slow_pct: g("offensiveSlowAttackSpeedMin"),
        slow_duration: g("offensiveSlowAttackSpeedDurationMin"),
        fumble_pct: g("offensiveFumbleMin"),
        fumble_duration: g("offensiveFumbleDurationMin"),
        cdr: g("skillCooldownReduction"),
        cdr_mod: g("skillCooldownReductionModifier"),
    }
}

/// Sum a stat's contributions in a sparse stat vector by vocab index.
fn stat_sum_idx(stats: &[SparseStat], idx: u16) -> f32 {
    if idx == u16::MAX {
        return 0.0;
    }
    stats
        .iter()
        .filter(|(i, _)| *i == idx)
        .map(|(_, v)| *v)
        .sum()
}

/// The defensive payload of a skill's stats at its effective level.
fn cb_payload(refs: &CbRefs, stats: &[SparseStat]) -> CbPayload {
    let all_res = stat_sum_idx(stats, refs.all_res);
    let all_max = stat_sum_idx(stats, refs.all_max);
    let elemental = stat_sum_idx(stats, refs.elemental);
    let mut p = CbPayload {
        da: stat_sum_idx(stats, refs.da) + stat_sum_idx(stats, refs.da_mod),
        armor: stat_sum_idx(stats, refs.armor) + stat_sum_idx(stats, refs.armor_mod),
        absorb_flat: stat_sum_idx(stats, refs.absorb_flat),
        absorb_pct: stat_sum_idx(stats, refs.absorb_pct),
        energy_absorb_pct: stat_sum_idx(stats, refs.energy_absorb_pct),
        dodge_pct: stat_sum_idx(stats, refs.dodge),
        deflect_pct: stat_sum_idx(stats, refs.deflect),
        cc_resist: stat_sum_idx(stats, refs.cc_resist),
        cc_resist_stun: stat_sum_idx(stats, refs.cc_resist_stun),
        cc_resist_freeze: stat_sum_idx(stats, refs.cc_resist_freeze),
        cc_resist_knockdown: stat_sum_idx(stats, refs.cc_resist_knockdown),
        cc_resist_trap: stat_sum_idx(stats, refs.cc_resist_trap),
        cc_resist_petrify: stat_sum_idx(stats, refs.cc_resist_petrify),
        cc_resist_sleep: stat_sum_idx(stats, refs.cc_resist_sleep),
        cc_resist_max: stat_sum_idx(stats, refs.cc_resist_max),
        block_recovery_reduction_pct: stat_sum_idx(stats, refs.block_recovery_reduction_pct),
        ..CbPayload::default()
    };
    for t in 0..N_TYPES {
        p.resists[t] =
            stat_sum_idx(stats, refs.resist[t]) + stat_sum_idx(stats, refs.resist_mod[t]);
        p.max_resists[t] = stat_sum_idx(stats, refs.max_resist[t]);
    }
    for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
        p.resists[t as usize] += elemental;
    }
    for v in p.resists.iter_mut() {
        *v += all_res;
    }
    for v in p.max_resists.iter_mut() {
        *v += all_max;
    }
    p
}

/// The stream-derived window schedule of an active defensive buff: the
/// M16 action stream's casts of the skill (exact re-press cadence), or
/// the static isolated cadence `max(C, a)` when the stream does not
/// press the skill — static mode, a buff outside the rotation, or a
/// DPS-ordered auto-priority that never reaches a defensive button (a
/// player managing defensives keeps it on cooldown).
#[allow(clippy::too_many_arguments)]
fn active_buff_windows(
    ev: &Evaluator<'_>,
    refs: &CbRefs,
    skill: &Skill,
    stats: &[SparseStat],
    base: &[f32],
    sheet: &Sheet,
    window_seconds: f32,
    rotation: Option<&RotationReport>,
) -> Vec<(f64, f64)> {
    if window_seconds <= 0.0 {
        return Vec::new();
    }
    if let Some(report) = rotation {
        let mut windows = Vec::new();
        for a in &report.actions {
            if a.kind == ActionKind::Cast && a.skill.as_deref() == Some(skill.path.as_str()) {
                let end = (a.t + window_seconds as f64).min(report.window);
                if end > a.t {
                    windows.push((a.t, end));
                }
            }
        }
        if !windows.is_empty() {
            return windows;
        }
        // The stream never pressed the buff (defensive buttons sort
        // last in the DPS-ordered auto-priority): fall through to the
        // static cadence.
    }
    // Static cadence: the M7 isolated interval `max(C, a)`.
    let local_cdr = stat_sum_idx(stats, refs.cdr) + stat_sum_idx(stats, refs.cdr_mod);
    let global_cdr = ev.refs.cooldown_reduction;
    let global_cdr = if global_cdr == u16::MAX {
        0.0
    } else {
        base[global_cdr as usize]
    };
    let cooldown = (stat_sum_idx(stats, refs.cooldown_time) as f64)
        * (1.0 - local_cdr.clamp(0.0, 100.0) / 100.0) as f64
        * (1.0 - global_cdr.clamp(0.0, 100.0) / 100.0) as f64;
    let cast_time = if skill.cast_time_seconds > 0.0 {
        skill.cast_time_seconds as f64 * 100.0 / sheet.cast_speed_pct.max(1.0) as f64
    } else {
        0.0
    };
    let interval = cooldown.max(cast_time).max(1e-9);
    let mut windows = Vec::new();
    let mut t = 0.0f64;
    while t < HORIZON_SECONDS as f64 {
        let end = (t + window_seconds as f64).min(HORIZON_SECONDS as f64);
        if end > t {
            windows.push((t, end));
        }
        t += interval;
        if windows.len() > 4096 {
            break;
        }
    }
    windows
}

/// The build's circuit breakers, data-derived from the allocated class
/// skills: `Skill_PassiveOnLifeBuffSelf` (life-threshold breakers),
/// on-hit/crit defensive procs, and pressed defensive buffs with a
/// defensive payload.
pub fn circuit_breakers(
    ev: &Evaluator<'_>,
    build: &Build,
    base: &[f32],
    sheet: &Sheet,
    rotation: Option<&RotationReport>,
) -> Vec<CircuitBreaker> {
    let refs = cb_refs(ev.vocab);
    // The gear skill/mastery bonuses of every equipped piece, accumulated
    // once: per-skill `gear_skill_bonus` scans all 14 slots and would
    // dominate this per-candidate extraction.
    let mut bonus: std::collections::HashMap<String, u8> = std::collections::HashMap::new();
    let mut tree_bonus: std::collections::HashMap<String, u8> = std::collections::HashMap::new();
    let mut add_bonuses = |items: &gd_model::items::Item| {
        for (p, lvl) in &items.skill_bonuses {
            *bonus.entry(p.clone()).or_insert(0) =
                u8::saturating_add(*bonus.entry(p.clone()).or_insert(0), *lvl);
        }
        for (p, lvl) in &items.mastery_bonuses {
            *tree_bonus.entry(p.clone()).or_insert(0) =
                u8::saturating_add(*tree_bonus.entry(p.clone()).or_insert(0), *lvl);
        }
    };
    for slot in gd_model::items::SLOTS {
        let Some(path) = build.gear.items.get(slot) else {
            continue;
        };
        if let Some(item) = ev
            .items
            .by_path
            .get(path)
            .and_then(|&id| ev.items.items.get(id as usize))
        {
            add_bonuses(item);
            let affix_eligible = matches!(
                item.classification,
                gd_model::items::Classification::Magical | gd_model::items::Classification::Rare
            );
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(apath) = affix_map.get(slot)
                    && let Some(affix) = ev.find_affix(apath)
                    && affix_eligible
                {
                    add_bonuses(affix);
                }
            }
        }
        if let Some(apath) = build.gear.augment.get(slot)
            && let Some(augment) = ev.find_augment(apath)
        {
            add_bonuses(augment);
        }
        if let Some(cpath) = build.gear.component.get(slot)
            && let Some(component) = ev.find_component(cpath)
        {
            add_bonuses(component);
        }
    }
    let skill_bonus = |self_: &Evaluator, path: &str| -> u8 {
        let own = bonus.get(path).copied().unwrap_or(0);
        let tree = self_
            .skill_index
            .get(path)
            .map(|&key| self_.trees[key / 10_000].mastery.path.clone());
        let from_tree = tree
            .as_deref()
            .and_then(|t| tree_bonus.get(t))
            .copied()
            .unwrap_or(0);
        u8::saturating_add(own, from_tree)
    };
    let mut out = Vec::new();
    for (path, &pts) in &build.skills.points {
        if pts == 0 {
            continue;
        }
        let Some(skill) = ev.find_skill(path) else {
            continue;
        };
        let level = (pts + skill_bonus(ev, path)).min(skill.ultimate);
        let stats = ev.skill_at(skill, level);
        let window = stat_sum_idx(stats, refs.active_duration);
        let cooldown = stat_sum_idx(stats, refs.cooldown_time);
        match skill.type_name.as_str() {
            "Skill_PassiveOnLifeBuffSelf" => {
                let threshold = stat_sum_idx(stats, refs.life_monitor);
                if threshold <= 0.0 || threshold > 100.0 {
                    continue;
                }
                out.push(CircuitBreaker {
                    path: path.clone(),
                    trigger: CbTrigger::OnLife {
                        threshold_pct: threshold,
                    },
                    window_seconds: window,
                    cooldown_seconds: cooldown,
                    payload: cb_payload(&refs, stats),
                    attacker_cc: AttackerCc::default(),
                    schedule: Vec::new(),
                });
            }
            t if t == "Skill_OnHitAttackRadius"
                || t == "Skill_PassiveOnHitBuffSelf"
                || t == "Skill_PassiveOnCritBuffSelf" =>
            {
                let chance = stat_sum_idx(stats, refs.on_hit_chance).max(0.0);
                out.push(CircuitBreaker {
                    path: path.clone(),
                    trigger: CbTrigger::OnHit {
                        chance_pct: chance.min(100.0),
                    },
                    window_seconds: window,
                    cooldown_seconds: cooldown,
                    payload: cb_payload(&refs, stats),
                    attacker_cc: AttackerCc {
                        // Durations are authored as single values in the
                        // Min field; when both exist the longer wins.
                        stun_duration: stat_sum_idx(stats, refs.stun_min)
                            .max(stat_sum_idx(stats, refs.stun_max)),
                        stun_chance: stat_sum_idx(stats, refs.stun_chance),
                        slow_pct: stat_sum_idx(stats, refs.slow_pct),
                        slow_duration: stat_sum_idx(stats, refs.slow_duration),
                        fumble_pct: stat_sum_idx(stats, refs.fumble_pct),
                        fumble_duration: stat_sum_idx(stats, refs.fumble_duration),
                    },
                    schedule: Vec::new(),
                });
            }
            t if is_pressed_buff(t) => {
                let payload = cb_payload(&refs, stats);
                if payload_has_defense(&payload) {
                    let schedule =
                        active_buff_windows(ev, &refs, skill, stats, base, sheet, window, rotation);
                    out.push(CircuitBreaker {
                        path: path.clone(),
                        trigger: CbTrigger::ActiveBuff,
                        window_seconds: window,
                        cooldown_seconds: cooldown,
                        payload,
                        attacker_cc: AttackerCc::default(),
                        schedule,
                    });
                }
            }
            _ => {}
        }
    }
    // Gear retaliation slow-attack-speed (M23 fields family 11): the
    // aggregated build vector carries the retaliation riders of armor,
    // jewelry, offhands, and sheet-folded passives. They fire on every
    // landed enemy hit (or at their authored chance), so they map onto the
    // same OnHit breaker channel as the skill-carried attacker CC: no
    // cooldown, payload empty — only the slow uptime enters the incoming
    // model.
    if let Some(breaker) = gear_retaliation_slow_breaker(&refs, base) {
        out.push(breaker);
    }
    out
}

/// The synthesized gear-retaliation attacker-CC breaker: `Some` only when
/// the build carries both a slow percent and a duration. Chance defaults to
/// 100% when no gate field is authored.
fn gear_retaliation_slow_breaker(refs: &CbRefs, base: &[f32]) -> Option<CircuitBreaker> {
    let stat = |idx: u16| {
        if idx == u16::MAX {
            0.0
        } else {
            base[idx as usize]
        }
    };
    let slow_pct = stat(refs.retal_slow_pct);
    let slow_duration = stat(refs.retal_slow_duration);
    if slow_pct <= 0.0 || slow_duration <= 0.0 {
        return None;
    }
    let chance = stat(refs.retal_chance);
    Some(CircuitBreaker {
        path: "gear-retaliation-slow".to_string(),
        trigger: CbTrigger::OnHit {
            chance_pct: if chance > 0.0 {
                chance.min(100.0)
            } else {
                100.0
            },
        },
        window_seconds: 0.0,
        cooldown_seconds: 0.0,
        payload: CbPayload::default(),
        attacker_cc: AttackerCc {
            slow_pct,
            slow_duration,
            ..AttackerCc::default()
        },
        schedule: Vec::new(),
    })
}

/// The full M17 survival report: one fold, per-scenario outgoing DPS for
/// the leech rate, the circuit-breaker extraction, and the per-scenario
/// outcome simulation. In rotation mode the per-scenario DPS and the
/// active-buff window schedules come from the M16 action stream; in
/// static mode from the static per-target pipeline and the isolated
/// cadence.
pub fn evaluate_survival(
    ev: &Evaluator<'_>,
    build: &Build,
    main_skill: Option<&str>,
    char_cfg: &CharConfig,
    config: &SurvivalConfig,
    rotation: Option<&RotationConfig>,
) -> SurvivalReport {
    let mut base = vec![0.0; ev.vocab.len()];
    let mut min_only = vec![0.0; ev.vocab.len()];
    charsheet::fold_character(&mut base, ev.vocab, char_cfg);
    ev.fold_gear(&mut base, &mut min_only, build);
    ev.fold_sets(&mut base, &mut min_only, build);
    let skill_fold = ev.fold_skills_scoped(&mut base, &mut min_only, build);
    ev.fold_devotions(&mut base, &mut min_only, build);
    let mut sheet = charsheet::compute_sheet_refs(&base, &ev.sheet_refs);
    ev.apply_attack_speed_display(&mut sheet, build);

    let scenarios: Vec<Scenario> = config
        .scenarios
        .iter()
        .filter_map(|s| Scenario::preset(s.name))
        .collect();

    // Per-scenario evaluator-produced healing and the rotation report for
    // active-buff window schedules. No survival path reconstructs leech from
    // aggregate DPS.
    let (per_scenario_leech, rotation_report): (Vec<f32>, Option<RotationReport>) = match rotation {
        Some(rot) => {
            let targets: Vec<TargetProfile> = scenarios.iter().map(|s| s.outgoing).collect();
            let results = evaluate_rotation_targets(ev, build, main_skill, &targets, char_cfg, rot);
            let report = results.first().and_then(|r| r.rotation.clone());
            let leech = results.iter().map(|r| r.leech.health_per_second).collect();
            (leech, report)
        }
        None => {
            let skill = main_skill.and_then(|p| ev.find_skill(p));
            let leech = scenarios
                .iter()
                .map(|s| {
                    skill
                        .map(|sk| {
                            ev.main_skill_dps(
                                &base,
                                &min_only,
                                &sheet,
                                build,
                                sk,
                                &skill_fold.combat_stats,
                                DpsContext {
                                    target: &s.outgoing,
                                    include_set_bonuses: true,
                                },
                            )
                            .leech
                            .health_per_second
                        })
                        .unwrap_or(0.0)
                })
                .collect();
            (leech, None)
        }
    };

    let breakers = circuit_breakers(ev, build, &base, &sheet, rotation_report.as_ref());

    // The base defense: the sheet minus the active-buff breaker payloads
    // that leaked into the full-health baseline (they are re-applied
    // during the breaker windows), plus the difficulty penalties.
    let mut defense = PlayerDefense::from_sheet(&sheet);
    let adjustment = config.difficulty.resistance_adjustment();
    for (resist, adj) in defense.resists.iter_mut().zip(adjustment) {
        *resist += adj;
    }
    subtract_active_buff_leaks(&breakers, &mut defense);

    let mut outcomes = Vec::with_capacity(scenarios.len());
    for (i, scenario) in scenarios.iter().enumerate() {
        let sustain = SustainInput {
            life_regen: defense.life_regen,
            leech_per_sec: per_scenario_leech[i],
        };
        outcomes.push(evaluate_scenario(
            scenario,
            &defense,
            sustain,
            breakers.clone(),
        ));
    }

    let scores = SurvivalScores::compute(config, outcomes);
    SurvivalReport {
        scores,
        defense,
        circuit_breakers: breakers,
    }
}

/// The primary result of a survival evaluation (the primary scenario's
/// outgoing-target result, else the first): backs the constraint report,
/// whose sheet/energy/metrics fields are target-independent.
pub fn survival_primary_result(
    ev: &Evaluator<'_>,
    build: &Build,
    main_skill: Option<&str>,
    char_cfg: &CharConfig,
    config: &SurvivalConfig,
    rotation: Option<&RotationConfig>,
) -> BuildResult {
    let targets: Vec<TargetProfile> = config
        .scenarios
        .iter()
        .filter_map(|s| Scenario::preset(s.name))
        .map(|s| s.outgoing)
        .collect();
    let results = match rotation {
        Some(rot) => evaluate_rotation_targets(ev, build, main_skill, &targets, char_cfg, rot),
        None => ev.evaluate_targets(build, main_skill, &targets, char_cfg),
    };
    config
        .primary_index()
        .and_then(|i| results.get(i).cloned())
        .unwrap_or_else(|| results.first().cloned().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bare defensive baseline with no breaker interactions: 10k life, no
    /// resists, no armor, no dodge/block/absorb.
    fn base_defense() -> PlayerDefense {
        PlayerDefense {
            life: 10_000.0,
            da: 1_000.0,
            armor: 0.0,
            absorption: 0.0,
            resists: [0.0; N_TYPES],
            max_resists: [80.0; N_TYPES],
            life_regen: 0.0,
            life_leech_pct: 0.0,
            damage_absorbed: 0.0,
            damage_absorbed_pct: 0.0,
            energy_absorption_pct: 0.0,
            dodge_pct: 0.0,
            deflect_pct: 0.0,
            cc_resist: 0.0,
            cc_resist_stun: 0.0,
            cc_resist_freeze: 0.0,
            cc_resist_knockdown: 0.0,
            cc_resist_trap: 0.0,
            cc_resist_petrify: 0.0,
            cc_resist_sleep: 0.0,
            cc_resist_max: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            block_recovery_reduction_pct: 0.0,
        }
    }

    /// A synthetic large-burst scenario: 1 attack/s, physical-only 5,000
    /// DPS pre-mitigation, uniform hit sizes. Vs `base_defense` the landed
    /// rate is 0.9/s (attacker OA == player DA => 90% PTH) and the incoming
    /// rate is 4,500 DPS.
    fn burst_scenario() -> Scenario {
        let mut d = [0.0; N_TYPES];
        d[damage::PHYS as usize] = 5_000.0;
        Scenario {
            name: "fixture-burst".to_string(),
            description: "synthetic burst fixture",
            attacker_oa: 1_000.0,
            attacker_crit_damage_pct: 0.0,
            attack_rate: 1.0,
            dps_by_type: d,
            hit_size_mix: vec![(1.0, 1.0)],
            burst_window_seconds: 3.0,
            burst_percentile: 0.99,
            cc_chance: 0.0,
            cc_duration: 0.0,
            cc_kind: CcKind::Generic,
            projectile_share: 0.0,
            outgoing: TargetProfile::default(),
            cc_eligible: false,
        }
    }

    /// A Blast Shield-shaped on-life breaker: triggers at 60% life, 4 s
    /// window, 9 s cooldown, absorbs 9,999 flat per hit during the window.
    fn blast_shield() -> CircuitBreaker {
        CircuitBreaker {
            path: "fixtures/blastshield.dbr".to_string(),
            trigger: CbTrigger::OnLife {
                threshold_pct: 60.0,
            },
            window_seconds: 4.0,
            cooldown_seconds: 9.0,
            payload: CbPayload {
                absorb_flat: 9_999.0,
                ..CbPayload::default()
            },
            attacker_cc: AttackerCc::default(),
            schedule: Vec::new(),
        }
    }

    #[test]
    fn scenario_presets_are_normalized_and_distinct() {
        assert_eq!(Scenario::PRESETS.len(), 6);
        for name in Scenario::PRESETS {
            let s = Scenario::preset(name).unwrap_or_else(|| panic!("preset {name}"));
            assert!(s.attack_rate > 0.0);
            assert!(s.burst_window_seconds > 0.0);
            assert!((0.0..1.0).contains(&s.burst_percentile));
            assert!(s.dps_by_type.iter().sum::<f32>() > 0.0);
            // The hit-size mixture is normalized to mean 1.
            let mean: f32 = s.hit_size_mix.iter().map(|(f, m)| f * m).sum();
            assert!((mean - 1.0).abs() < 1e-5, "{name} mixture mean {mean}");
            let frac_sum: f32 = s.hit_size_mix.iter().map(|(f, _)| f).sum();
            assert!((frac_sum - 1.0).abs() < 1e-5, "{name} fraction sum");
        }
        assert!(Scenario::preset("not-a-scenario").is_none());
        // The `all` token expands to the six presets in order.
        let all = Scenario::parse_list("all").unwrap();
        assert_eq!(
            all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            Scenario::PRESETS
        );
        assert!(Scenario::parse_list("bogus").is_err());
        assert!(Scenario::parse_list("").is_err());
    }

    /// The M17 acceptance fixture: a build's TTW-with-healing tracks its
    /// leech/regen inputs linearly. Against the burst scenario the net
    /// decline is `incoming − sustain`, so `1/TTW = (incoming − sustain) /
    /// life` is exactly linear in sustain.
    #[test]
    fn ttw_with_sustain_tracks_sustain_linearly() {
        let scenario = burst_scenario();
        let defense = base_defense();
        // The exact per-attack multiplier at 90% PTH is 0.901 (the tier-1
        // crit band), so the incoming rate is 0.9 × 5000 × 0.901/0.9 = 4505.
        let incoming = 0.9 * 5_000.0 * damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        for sustain in [0.0, 1_000.0, 2_000.0, 3_000.0, 4_000.0] {
            let outcome = evaluate_scenario(
                &scenario,
                &defense,
                SustainInput {
                    life_regen: sustain,
                    leech_per_sec: 0.0,
                },
                Vec::new(),
            );
            let expected = 10_000.0 / (incoming - sustain);
            assert!(
                (outcome.time_to_death_sustain_seconds - expected).abs() < 0.01,
                "sustain {sustain}: got {}, expected {expected}",
                outcome.time_to_death_sustain_seconds
            );
            assert_eq!(
                outcome.time_to_death_seconds,
                10_000.0 / incoming,
                "no-heal TTW is the sustain=0 case"
            );
            let _ = sustain;
        }
        // 1/TTW is linear in sustain with slope −1/life.
        let t0 = 1.0
            / evaluate_scenario(
                &scenario,
                &defense,
                SustainInput {
                    life_regen: 0.0,
                    leech_per_sec: 0.0,
                },
                Vec::new(),
            )
            .time_to_death_sustain_seconds;
        let t2 = 1.0
            / evaluate_scenario(
                &scenario,
                &defense,
                SustainInput {
                    life_regen: 2_000.0,
                    leech_per_sec: 0.0,
                },
                Vec::new(),
            )
            .time_to_death_sustain_seconds;
        assert!((t0 - incoming / 10_000.0).abs() < 1e-6);
        assert!((t2 - (incoming - 2_000.0) / 10_000.0).abs() < 1e-6);
    }

    /// The M17 circuit-breaker fixture: a build with a Blast Shield-shaped
    /// breaker survives the 99th-percentile burst window it dies to without
    /// the breaker.
    #[test]
    fn circuit_breaker_survives_a_burst_window_it_dies_to_without() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let sustain = SustainInput {
            life_regen: 0.0,
            leech_per_sec: 0.0,
        };
        let with_cb = evaluate_scenario(&scenario, &defense, sustain, vec![blast_shield()]);
        let without_cb = evaluate_scenario(&scenario, &defense, sustain, Vec::new());
        // The percentile window (99th) kills the un-broken build: ~32.6k vs
        // 10k life; the breaker's 9,999 flat absorb carries the window.
        assert!(!without_cb.burst_survived, "dies without the breaker");
        assert!(without_cb.burst_damage_percentile > defense.life);
        assert!(with_cb.burst_survived, "survives with the breaker");
        assert!(with_cb.burst_survived_no_cb == without_cb.burst_survived);
        // The breaker triggered during the burst and its coverage shows.
        assert_eq!(with_cb.circuit_breakers.len(), 1);
        assert!(with_cb.circuit_breakers[0].triggers_per_minute > 0.0);
    }

    /// The on-life breaker's refresh is stream-derived: below the threshold
    /// it re-arms exactly at its cooldown (the same cooldown/window cycle
    /// the M16 scheduler uses for skill readiness), so over the horizon the
    /// trigger cadence is the cooldown period and the uptime is
    /// `window/cooldown`-shaped.
    #[test]
    fn on_life_breaker_refresh_is_rotation_derived() {
        let scenario = burst_scenario();
        let defense = base_defense();
        // Net decline 505/s below the 4,505 incoming: the health crosses
        // 60% (6,000) at t=7.92, the window runs 4 s (recovering 16,000 life
        // above the threshold), then declines back: trigger-to-trigger is
        // 4 + 16,000/505 = 35.68 s, so 9 triggers over the 300 s horizon.
        let incoming = 0.9 * 5_000.0 * damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        let net = 4_000.0 - incoming;
        let crossing = (10_000.0 - 6_000.0) / (-net);
        let cycle = 4.0 + 16_000.0 / (-net);
        let triggers = ((HORIZON_SECONDS - crossing) / cycle).floor() as u32 + 1;
        let outcome = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 4_000.0,
                leech_per_sec: 0.0,
            },
            vec![blast_shield()],
        );
        let cb = &outcome.circuit_breakers[0];
        assert!(
            (cb.triggers_per_minute - triggers as f32 * 60.0 / HORIZON_SECONDS).abs() < 1e-3,
            "triggers {}/min, expected {}",
            cb.triggers_per_minute,
            triggers as f32 * 60.0 / HORIZON_SECONDS
        );
        assert!(
            (cb.window_uptime - triggers as f32 * 4.0 / HORIZON_SECONDS).abs() < 1e-3,
            "uptime {}, expected {}",
            cb.window_uptime,
            triggers as f32 * 4.0 / HORIZON_SECONDS
        );
        // The breaker's contribution is the flat-absorb window vs the base.
        assert!(cb.damage_reduced_per_sec > 0.0);
        // Without the breaker the same build dies at 10,000/(incoming-4,000).
        let plain = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 4_000.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );
        assert!(
            (plain.time_to_death_sustain_seconds - 10_000.0 / (incoming - 4_000.0)).abs() < 0.01
        );
        assert!(outcome.time_to_death_sustain_seconds > plain.time_to_death_sustain_seconds);
    }

    /// Active defensive buffs take their windows from the M16 stream: the
    /// schedule's windows are the uptime and the payload applies only
    /// inside them.
    #[test]
    fn active_buff_schedule_windows_define_uptime_and_payload() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let mut cb = CircuitBreaker {
            path: "fixtures/arcaneshield.dbr".to_string(),
            trigger: CbTrigger::ActiveBuff,
            window_seconds: 3.0,
            cooldown_seconds: 30.0,
            payload: CbPayload {
                absorb_pct: 100.0,
                ..CbPayload::default()
            },
            attacker_cc: AttackerCc::default(),
            schedule: Vec::new(),
        };
        // A stream-derived schedule: 3 s windows every 27 s (an off-cooldown
        // re-press), 11 windows over the horizon.
        let mut t = 0.0f64;
        while t < HORIZON_SECONDS as f64 {
            cb.schedule.push((t, (t + 3.0).min(HORIZON_SECONDS as f64)));
            t += 27.0;
        }
        let outcome = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            vec![cb],
        );
        let cb_out = &outcome.circuit_breakers[0];
        assert!(
            (cb_out.window_uptime - 12.0 * 3.0 / HORIZON_SECONDS).abs() < 1e-3,
            "uptime {} (12 windows of 3s in {}s)",
            cb_out.window_uptime,
            HORIZON_SECONDS
        );
        // The 100% absorb window zeroes the incoming rate while active:
        // 12% uptime of the 4,505 DPS stream.
        assert!(cb_out.damage_reduced_per_sec > 400.0);
        // TTW with the buff's 12% absorb uptime: 10,000 / (4,505·0.88) ≈ 2.5 s
        // vs the bare 2.22 s.
        assert!(
            outcome.time_to_death_seconds > 2.45,
            "got {}",
            outcome.time_to_death_seconds
        );
    }

    #[test]
    fn active_buff_block_recovery_reduction_is_removed_and_reapplied() {
        let mut defense = base_defense();
        defense.block = 2_000.0;
        defense.block_chance = 50.0;
        defense.block_recovery_seconds = 1.0;
        defense.block_recovery_reduction_pct = 130.0;
        let cb = CircuitBreaker {
            path: "fixtures/overguard.dbr".to_string(),
            trigger: CbTrigger::ActiveBuff,
            window_seconds: 5.0,
            cooldown_seconds: 20.0,
            payload: CbPayload {
                block_recovery_reduction_pct: 50.0,
                ..CbPayload::default()
            },
            attacker_cc: AttackerCc::default(),
            schedule: Vec::new(),
        };

        subtract_active_buff_leaks(std::slice::from_ref(&cb), &mut defense);
        assert_eq!(defense.block_recovery_reduction_pct, 80.0);
        assert!((defense.effective_block_recovery_seconds() - 0.2).abs() < 1e-6);
        apply_payload(&mut defense, &cb.payload);
        assert_eq!(defense.block_recovery_reduction_pct, 130.0);
        assert_eq!(defense.effective_block_recovery_seconds(), 0.0);
    }

    /// On-hit breakers follow the §8.1 renewal rate on the scenario's
    /// landed-hit stream: `pλ/(1 + pλc)`.
    #[test]
    fn on_hit_breaker_cc_uptime_follows_the_renewal_rate() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let cb = CircuitBreaker {
            path: "fixtures/vindictiveflame.dbr".to_string(),
            trigger: CbTrigger::OnHit { chance_pct: 100.0 },
            window_seconds: 0.0,
            cooldown_seconds: 2.0,
            payload: CbPayload::default(),
            attacker_cc: AttackerCc {
                stun_duration: 1.5,
                stun_chance: 100.0,
                ..AttackerCc::default()
            },
            schedule: Vec::new(),
        };
        // Landed rate 0.9/s; renewal rate = 0.9/(1 + 0.9·2) = 0.321/s;
        // stun uptime = 0.321·1.5 = 0.482. The scenario enemy is
        // CC-eligible, so the attacker's attack rate drops accordingly.
        let mut stunnable = burst_scenario();
        stunnable.cc_eligible = true;
        let outcome = evaluate_scenario(
            &stunnable,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            vec![cb],
        );
        let cb_out = &outcome.circuit_breakers[0];
        let expected_tpm = 0.9 / (1.0 + 0.9 * 2.0) * 60.0;
        assert!((cb_out.triggers_per_minute - expected_tpm).abs() < 1e-3);
        assert!((cb_out.window_uptime - 0.9 / (1.0 + 0.9 * 2.0) * 1.5).abs() < 1e-3);
        assert!(cb_out.damage_reduced_per_sec > 0.0);
        // A CC-immune boss scenario gets no CC reduction.
        let outcome = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            vec![CircuitBreaker {
                path: "fixtures/vindictiveflame.dbr".to_string(),
                trigger: CbTrigger::OnHit { chance_pct: 100.0 },
                window_seconds: 0.0,
                cooldown_seconds: 2.0,
                payload: CbPayload::default(),
                attacker_cc: AttackerCc {
                    stun_duration: 1.5,
                    stun_chance: 100.0,
                    ..AttackerCc::default()
                },
                schedule: Vec::new(),
            }],
        );
        assert_eq!(outcome.circuit_breakers[0].damage_reduced_per_sec, 0.0);
    }

    /// The incoming process respects the resist cap, the dodge chance, and
    /// the block expected value.
    #[test]
    fn defense_stats_enter_the_incoming_process() {
        let scenario = burst_scenario();
        let mut defense = base_defense();
        // 80% capped resist: only 20% of the physical hits pass.
        defense.resists[damage::PHYS as usize] = 200.0;
        let crit_cond = damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        let (landed, _, _, incoming, _) = incoming_process(&scenario, &defense, 0.0);
        assert!((landed - 0.9).abs() < 1e-6, "DA roll unchanged by resists");
        assert!(
            (incoming - 0.9 * 5_000.0 * 0.2 * crit_cond).abs() < 1.0,
            "incoming {incoming}, expected {}",
            0.9 * 5_000.0 * 0.2 * crit_cond
        );
        // Dodge avoids the attack entirely.
        let mut dodging = base_defense();
        dodging.dodge_pct = 50.0;
        let (landed, _, _, incoming, _) = incoming_process(&scenario, &dodging, 0.0);
        assert!((landed - 0.45).abs() < 1e-6);
        assert!((incoming - 0.9 * 0.5 * 5_000.0 * crit_cond).abs() < 1.0);
        // Block reduces the hit by its expected value.
        let mut blocking = base_defense();
        blocking.block = 2_000.0;
        blocking.block_chance = 100.0;
        let (_, _, _, incoming, _) = incoming_process(&scenario, &blocking, 0.0);
        assert!((incoming - 0.9 * (5_000.0 - 2_000.0) * crit_cond).abs() < 1.0);
    }

    #[test]
    fn block_recovery_uses_the_landed_hit_renewal_rate() {
        let scenario = burst_scenario();
        let mut defense = base_defense();
        defense.block = 2_000.0;
        defense.block_chance = 50.0;
        defense.block_recovery_seconds = 1.0;

        let (landed, mean, second, incoming, _) = incoming_process(&scenario, &defense, 0.0);
        let p = 0.5;
        let expected_probability = p / (1.0 + p * landed);
        let expected_rate = p * landed / (1.0 + p * landed);
        let crit_cond = damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        let expected_mean = (5_000.0 - expected_probability * 2_000.0) * crit_cond;

        assert!((defense.effective_block_probability(landed) - expected_probability).abs() < 1e-6);
        assert!((expected_probability * landed - expected_rate).abs() < 1e-6);
        assert!((mean - expected_mean).abs() < 1e-3, "mean {mean}");
        assert!((incoming - landed * expected_mean).abs() < 1e-3);
        assert!(
            (second - mean * mean).abs() < mean * mean * 1e-6,
            "the burst second moment deliberately squares expected post-block damage"
        );

        defense.block_recovery_reduction_pct = 50.0;
        let reduced_probability = p / (1.0 + p * landed * 0.5);
        assert!((defense.effective_block_probability(landed) - reduced_probability).abs() < 1e-6);
        defense.block_recovery_reduction_pct = 150.0;
        assert_eq!(defense.effective_block_recovery_seconds(), 0.0);
        assert_eq!(defense.effective_block_probability(landed), p);
        defense.block_recovery_reduction_pct = -50.0;
        assert_eq!(defense.effective_block_recovery_seconds(), 1.0);
    }

    #[test]
    fn block_needs_amount_and_chance_and_zero_recovery_preserves_the_old_mean() {
        let scenario = burst_scenario();
        let (_, _, _, base_incoming, _) = incoming_process(&scenario, &base_defense(), 0.0);

        let mut no_amount = base_defense();
        no_amount.block_chance = 100.0;
        no_amount.block_recovery_seconds = 1.0;
        let (_, _, _, no_amount_incoming, _) = incoming_process(&scenario, &no_amount, 0.0);
        assert_eq!(no_amount_incoming, base_incoming);

        let mut no_chance = base_defense();
        no_chance.block = 2_000.0;
        no_chance.block_recovery_seconds = 1.0;
        let (_, _, _, no_chance_incoming, _) = incoming_process(&scenario, &no_chance, 0.0);
        assert_eq!(no_chance_incoming, base_incoming);

        let mut immediate = base_defense();
        immediate.block = 2_000.0;
        immediate.block_chance = 100.0;
        let (_, _, _, immediate_incoming, _) = incoming_process(&scenario, &immediate, 0.0);
        let crit_cond = damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        assert!((immediate_incoming - 0.9 * 3_000.0 * crit_cond).abs() < 1.0);
    }

    #[test]
    fn incoming_physical_armor_uses_the_post_resistance_hit() {
        let mut scenario = burst_scenario();
        scenario.dps_by_type[damage::PHYS as usize] = 1_000.0;
        let mut defense = base_defense();
        defense.resists[damage::PHYS as usize] = 50.0;
        defense.armor = 400.0;
        defense.absorption = 100.0;
        let crit_cond = damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;

        let (landed, mean, _, incoming, _) = incoming_process(&scenario, &defense, 0.0);

        assert!((landed - 0.9).abs() < 1e-6);
        assert!((mean - 100.0 * crit_cond).abs() < 1e-3, "mean {mean}");
        assert!(
            (incoming - landed * 100.0 * crit_cond).abs() < 1e-3,
            "incoming {incoming}"
        );
    }

    /// The normal-approximation z-values used by the burst percentiles.
    #[test]
    fn inv_normal_matches_standard_quantiles() {
        assert!(inv_normal(0.5).abs() < 1e-9);
        assert!((inv_normal(0.99) - 2.326_348).abs() < 1e-4);
        assert!((inv_normal(0.95) - 1.644_854).abs() < 1e-4);
        assert!(inv_normal(0.999) > 3.0);
    }

    /// Aggregation over synthetic outcomes reuses the M15 modes and the
    /// per-scenario floors fold in as normalized deficits.
    #[test]
    fn survival_scores_aggregate_and_enforce_floors() {
        let outcome = |scenario: &str, score: f32| ScenarioOutcome {
            scenario: scenario.to_string(),
            description: "",
            hit_chance_pct: 0.0,
            landed_hits_per_sec: 0.0,
            incoming_dps_base: 0.0,
            incoming_dps_coverage: 0.0,
            sustain_per_sec: 0.0,
            leech_per_sec: 0.0,
            energy_absorbed_per_sec: 0.0,
            cc_fraction: 0.0,
            time_to_death_seconds: score,
            time_to_death_sustain_seconds: score,
            survived_horizon: score >= HORIZON_SECONDS,
            burst_window_seconds: 0.0,
            burst_percentile: 0.0,
            burst_damage_percentile: 0.0,
            burst_survived: false,
            burst_survived_no_cb: false,
            circuit_breakers: Vec::new(),
            score,
        };
        let outcomes = vec![
            outcome("trash-aoe", 300.0),
            outcome("celestial", 20.0),
            outcome("large-burst", 5.0),
        ];
        let mut cfg = SurvivalConfig {
            scenarios: vec![
                ScenarioSpec {
                    name: "trash-aoe",
                    weight: 1.0,
                },
                ScenarioSpec {
                    name: "celestial",
                    weight: 1.0,
                },
                ScenarioSpec {
                    name: "large-burst",
                    weight: 1.0,
                },
            ],
            aggregation: Aggregation::WorstProfile,
            primary: None,
            floors: vec![("celestial".to_string(), 10.0)],
            difficulty: Difficulty::Ultimate,
        };
        let scores = SurvivalScores::compute(&cfg, outcomes.clone());
        assert_eq!(scores.aggregate, 5.0, "worst-profile takes the minimum");
        assert_eq!(scores.worst_scenario.as_deref(), Some("large-burst"));
        assert_eq!(scores.floor_deficit, 0.0, "celestial 20 >= 10 floor");

        cfg.floors = vec![("celestial".to_string(), 40.0)];
        let scores = SurvivalScores::compute(&cfg, outcomes);
        assert!((scores.floor_deficit - (40.0 - 20.0) / 40.0).abs() < 1e-6);
        assert!((scores.floor_deficits[0] - (40.0 - 20.0) / 40.0).abs() < 1e-6);

        // Primary-with-floor returns the primary scenario's score; the
        // floor is a constraint, not part of the aggregate.
        cfg.aggregation = Aggregation::PrimaryWithFloor;
        cfg.primary = Some("celestial".to_string());
        let scores = SurvivalScores::compute(&cfg, Vec::new());
        assert_eq!(scores.aggregate, 0.0);
        let outcomes = vec![
            outcome("trash-aoe", 300.0),
            outcome("celestial", 20.0),
            outcome("large-burst", 5.0),
        ];
        let scores = SurvivalScores::compute(&cfg, outcomes);
        assert_eq!(scores.aggregate, 20.0);
        assert_eq!(scores.primary_score, 20.0);
        // Zero-weight scenarios drop out of the aggregate.
        cfg.aggregation = Aggregation::WeightedAverage;
        cfg.scenarios[1].weight = 0.0;
        let outcomes = vec![
            outcome("trash-aoe", 300.0),
            outcome("celestial", 20.0),
            outcome("large-burst", 5.0),
        ];
        let scores = SurvivalScores::compute(&cfg, outcomes);
        assert!((scores.aggregate - 152.5).abs() < 1e-4);
    }

    /// The survival model consumes the evaluator's source-aware healing rate
    /// directly; it never reconstructs healing from aggregate DPS.
    #[test]
    fn source_aware_leech_input_extends_survival() {
        let scenario = burst_scenario();
        let defense = base_defense();
        // The evaluator has already classified sources and computed 200/s
        // target-specific healing. This scenario has no CC, so sustain is
        // exactly regen + the supplied leech rate.
        let sustain = SustainInput {
            life_regen: 0.0,
            leech_per_sec: 200.0,
        };
        let outcome = evaluate_scenario(&scenario, &defense, sustain, Vec::new());
        assert!((outcome.leech_per_sec - 200.0).abs() < 1e-4);
        assert!((outcome.sustain_per_sec - 200.0).abs() < 1e-4);
        // TTW extends from 2.22 s to 10,000/(incoming-200) s.
        let incoming = 0.9 * 5_000.0 * damage::crit_mult(1_000.0, 1_000.0, 0.0) / 0.9;
        let expected = 10_000.0 / (incoming - 200.0);
        assert!((outcome.time_to_death_sustain_seconds - expected).abs() < 0.01);
    }

    /// CC exposure: the attacker's CC is reduced by the player's CC
    /// resistance up to its cap.
    #[test]
    fn cc_resistance_reduces_cc_exposure() {
        let mut scenario = burst_scenario();
        scenario.cc_chance = 1.0;
        scenario.cc_duration = 1.0;
        let defense = base_defense();
        let (_, _, _, _, cc0) = incoming_process(&scenario, &defense, 0.0);
        // Landed 0.9/s × 1.0 × 1.0 s = 0.9 s of CC per second.
        assert!((cc0 - 0.9).abs() < 1e-6);
        let mut resisty = base_defense();
        resisty.cc_resist = 50.0;
        resisty.cc_resist_max = 50.0;
        let (_, _, _, _, cc1) = incoming_process(&scenario, &resisty, 0.0);
        assert!((cc1 - 0.45).abs() < 1e-6, "50% duration reduction");
        // The cap binds: 50% resist with a 25% cap leaves 75% of the CC.
        let mut capped = base_defense();
        capped.cc_resist = 50.0;
        capped.cc_resist_max = 25.0;
        let (_, _, _, _, cc2) = incoming_process(&scenario, &capped, 0.0);
        assert!((cc2 - 0.9 * 0.75).abs() < 1e-6);
    }

    /// Family 9 (M23 mech-defense): the per-type resist reduces the CC
    /// exposure only when the scenario's CC kind matches, and generic +
    /// per-type sum under the shared cap.
    #[test]
    fn per_type_cc_resist_reduces_only_its_own_kind() {
        let mut scenario = burst_scenario();
        scenario.cc_chance = 1.0;
        scenario.cc_duration = 1.0;
        let mut defense = base_defense();
        defense.cc_resist_max = 80.0;
        defense.cc_resist_stun = 40.0;
        defense.cc_resist_freeze = 60.0;

        // Stun stream: only the stun resist (40%) applies.
        scenario.cc_kind = CcKind::Stun;
        let (_, _, _, _, cc_stun) = incoming_process(&scenario, &defense, 0.0);
        assert!((cc_stun - 0.9 * 0.6).abs() < 1e-6);

        // Freeze stream: only the freeze resist (60%) applies.
        scenario.cc_kind = CcKind::Freeze;
        let (_, _, _, _, cc_freeze) = incoming_process(&scenario, &defense, 0.0);
        assert!((cc_freeze - 0.9 * 0.4).abs() < 1e-6);

        // Generic stream: neither per-type value applies.
        scenario.cc_kind = CcKind::Generic;
        let (_, _, _, _, cc_generic) = incoming_process(&scenario, &defense, 0.0);
        assert!((cc_generic - 0.9).abs() < 1e-6);

        // Knockdown stream: no knockdown resist on this build.
        scenario.cc_kind = CcKind::Knockdown;
        let (_, _, _, _, cc_kd) = incoming_process(&scenario, &defense, 0.0);
        assert!((cc_kd - 0.9).abs() < 1e-6);
    }

    /// Generic and per-type resists stack additively (TENTATIVE join,
    /// OQ-CC-1); where data authors a cap it bounds the sum.
    #[test]
    fn generic_and_per_type_cc_resists_sum_under_an_authored_cap() {
        let d = PlayerDefense {
            cc_resist: 30.0,
            cc_resist_petrify: 35.0,
            cc_resist_max: 50.0,
            ..base_defense()
        };
        // Sum 65% capped to the authored 50%.
        assert_eq!(d.effective_cc_resist(CcKind::Petrify), 50.0);
        // Other kinds see the uncapped generic value.
        assert_eq!(d.effective_cc_resist(CcKind::Trap), 30.0);
        assert_eq!(d.effective_cc_resist(CcKind::Generic), 30.0);

        let uncapped = PlayerDefense {
            cc_resist: 20.0,
            cc_resist_sleep: 25.0,
            cc_resist_max: 80.0,
            ..base_defense()
        };
        assert_eq!(uncapped.effective_cc_resist(CcKind::Sleep), 45.0);
    }

    /// Q2 (2026-08-25, TENTATIVE): cap classes exist but binding semantics
    /// are unknown, and no default cap value is verified — all authored
    /// `defensiveStunMaxResist` carriers are zero placeholders. A build
    /// without an authored cap must keep its full resist pool (the old
    /// min(pool, 0) default silently zeroed every CC resist).
    #[test]
    fn cc_resists_run_uncapped_when_no_cap_is_authored() {
        let d = PlayerDefense {
            cc_resist: 30.0,
            cc_resist_stun: 65.0,
            cc_resist_max: 0.0,
            ..base_defense()
        };
        assert_eq!(d.effective_cc_resist(CcKind::Stun), 95.0);
        assert_eq!(d.effective_cc_resist(CcKind::Generic), 30.0);

        // The engine has NO Knockdown cap class at all (export census),
        // yet the model holds a single authored generic cap field; until
        // OQ-CC-3 locates which cap binds where, that one authored value
        // applies uniformly across kinds — pinned here so any future
        // per-kind split is a deliberate change.
        let kd = PlayerDefense {
            cc_resist_knockdown: 40.0,
            cc_resist_max: 25.0,
            ..base_defense()
        };
        assert_eq!(kd.effective_cc_resist(CcKind::Knockdown), 25.0);
    }

    /// The preset CC-kind assignments follow the 2026-08-25 data census
    /// (knowledge/04): enemies stun — exactly ONE enemy Knockdown instance
    /// exists data-wide — the mixed celestial stream stays untyped, and
    /// every other preset is stun.
    #[test]
    fn scenario_presets_carry_their_documented_cc_kind() {
        assert_eq!(
            Scenario::preset("large-burst").unwrap().cc_kind,
            CcKind::Stun
        );
        assert_eq!(
            Scenario::preset("celestial").unwrap().cc_kind,
            CcKind::Generic
        );
        for name in [
            "trash-aoe",
            "fast-small-hits",
            "spell-burst",
            "sustained-boss",
        ] {
            assert_eq!(
                Scenario::preset(name).unwrap().cc_kind,
                CcKind::Stun,
                "{name}"
            );
        }
    }

    /// A pressed-buff/on-hit payload carries its per-type CC resists through
    /// `cb_payload` (family 9 fold parity with the sheet path).
    #[test]
    fn cb_payload_extracts_per_type_cc_resists() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        for name in [
            "defensiveCrowdControl",
            "defensiveCrowdControlMaxResist",
            "defensiveStun",
            "defensiveFreeze",
            "defensiveKnockdown",
            "defensiveTrap",
            "defensivePetrify",
            "defensiveSleep",
        ] {
            vocab.intern(name);
        }
        let refs = cb_refs(&vocab);
        let stats = vec![
            (vocab.get("defensiveCrowdControl").unwrap(), 15.0),
            (vocab.get("defensiveStun").unwrap(), 45.0),
            (vocab.get("defensiveSleep").unwrap(), 20.0),
        ];
        let p = cb_payload(&refs, &stats);
        assert_eq!(p.cc_resist, 15.0);
        assert_eq!(p.cc_resist_stun, 45.0);
        assert_eq!(p.cc_resist_sleep, 20.0);
        assert_eq!(p.cc_resist_freeze, 0.0);
        assert!(payload_has_defense(&p));
    }

    /// M23 fields family 11: gear retaliation slow-attack-speed riders
    /// synthesize an OnHit attacker-CC breaker — full chance when no gate is
    /// authored, the authored gate otherwise, and nothing when the build
    /// carries no slow+duration pair.
    #[test]
    fn gear_retaliation_slow_breaker_defaults_to_full_chance() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        for name in [
            "retaliationSlowAttackSpeedMin",
            "retaliationSlowAttackSpeedDurationMin",
            "retaliationSlowAttackSpeedChance",
        ] {
            vocab.intern(name);
        }
        let refs = cb_refs(&vocab);
        let base = vec![0.0; vocab.len()];
        // No retaliation stats: no breaker.
        assert!(gear_retaliation_slow_breaker(&refs, &base).is_none());

        // Percent + duration without a chance field: fires on every landed
        // hit (chance 100%).
        let mut base = vec![0.0; vocab.len()];
        base[refs.retal_slow_pct as usize] = 20.0;
        base[refs.retal_slow_duration as usize] = 1.5;
        let breaker = gear_retaliation_slow_breaker(&refs, &base).unwrap();
        assert_eq!(breaker.path, "gear-retaliation-slow");
        assert_eq!(breaker.trigger, CbTrigger::OnHit { chance_pct: 100.0 });
        assert_eq!(breaker.attacker_cc.slow_pct, 20.0);
        assert_eq!(breaker.attacker_cc.slow_duration, 1.5);
        assert!(!payload_has_defense(&breaker.payload));

        // An authored chance gate flows through verbatim.
        base[refs.retal_chance as usize] = 12.0;
        let breaker = gear_retaliation_slow_breaker(&refs, &base).unwrap();
        assert_eq!(breaker.trigger, CbTrigger::OnHit { chance_pct: 12.0 });
    }

    /// Family 10 (M23 mech-defense), corrected per the 2026-08-25 RE wave:
    /// energy absorption NEVER mitigates — `TakeAttack` converts the attack
    /// magnitude into `AddManaSlow` income while
    /// `ApplyDamage -> SubtractLife` never reads it (knowledge/04). The
    /// incoming process is unchanged by any absorption value.
    #[test]
    fn energy_absorption_does_not_mitigate() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let (_, mean0, _, incoming0, _) = incoming_process(&scenario, &defense, 0.0);

        let mut absorbing = base_defense();
        absorbing.energy_absorption_pct = 25.0;
        let (_, mean1, _, incoming1, _) = incoming_process(&scenario, &absorbing, 0.0);
        assert_eq!(mean1, mean0, "no mitigation from absorption");
        assert_eq!(incoming1, incoming0);

        // Stacked with damage absorption: only the real absorb applies.
        let mut both = absorbing;
        both.damage_absorbed_pct = 50.0;
        let (_, mean2, _, _, _) = incoming_process(&scenario, &both, 0.0);
        assert!((mean2 - mean0 * 0.5).abs() < 1e-5);
    }

    /// Q5 (2026-08-25): no engine clamp at 100 exists for absorption
    /// (`CharAttributeAccumulator::GetValue` is unbounded; Mirror of
    /// Ereoctes authors 200). Sources >100 must flow verbatim through the
    /// sheet fold and the breaker payload, with no implicit ceiling.
    #[test]
    fn energy_absorption_has_no_implicit_clamp() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        vocab.intern("characterEnergyAbsorptionPercent");
        // The survival defense carries the sheet value verbatim (200 =
        // Mirror of Ereoctes' modifier)...
        let mut defense = base_defense();
        defense.energy_absorption_pct = 200.0;
        assert_eq!(defense.energy_absorption_pct, 200.0);

        // ...and a breaker payload sums on top without clamping.
        let refs = cb_refs(&vocab);
        let stats = vec![(
            vocab.get("characterEnergyAbsorptionPercent").unwrap(),
            200.0,
        )];
        let p = cb_payload(&refs, &stats);
        assert_eq!(p.energy_absorb_pct, 200.0);
        apply_payload(&mut defense, &p);
        assert_eq!(defense.energy_absorption_pct, 400.0);

        // And the build still takes full damage with 400% absorption.
        let scenario = burst_scenario();
        let defense_plain = base_defense();
        let (_, mean_plain, _, incoming_plain, _) =
            incoming_process(&scenario, &defense_plain, 0.0);
        let (_, mean_soaked, _, incoming_soaked, _) = incoming_process(&scenario, &defense, 0.0);
        assert_eq!(mean_soaked, mean_plain);
        assert_eq!(incoming_soaked, incoming_plain);
    }

    /// The report-only income term: expected absorbed energy per second is
    /// landed rate × raw (pre-mitigation) mean hit × pct/100, independent of
    /// mitigation, and zero when the build carries none.
    #[test]
    fn energy_income_is_reported_per_scenario() {
        let scenario = burst_scenario();
        let mut defense = base_defense();
        let none = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );
        assert_eq!(none.energy_absorbed_per_sec, 0.0);

        defense.energy_absorption_pct = 40.0;
        let report = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );
        // Raw mean hit = 5000 DPS / 1 attack/s; landed = 0.9/s (90% PTH).
        let raw_mean = 5_000.0;
        let landed = 0.9;
        assert!(
            (report.energy_absorbed_per_sec - landed * raw_mean * 0.4).abs() < 1e-3,
            "income {}",
            report.energy_absorbed_per_sec
        );
    }

    #[test]
    fn energy_absorption_payload_flows_through_the_breaker_plumbing() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        vocab.intern("characterEnergyAbsorptionPercent");
        let refs = cb_refs(&vocab);
        let stats = vec![(vocab.get("characterEnergyAbsorptionPercent").unwrap(), 25.0)];
        let p = cb_payload(&refs, &stats);
        assert_eq!(p.energy_absorb_pct, 25.0);
        assert!(payload_has_defense(&p));

        let mut defense = base_defense();
        apply_payload(&mut defense, &p);
        assert_eq!(defense.energy_absorption_pct, 25.0);

        // The leak-subtraction inverse restores the base state exactly.
        let cb = CircuitBreaker {
            path: "fixtures/sop.dbr".to_string(),
            trigger: CbTrigger::ActiveBuff,
            window_seconds: 4.0,
            cooldown_seconds: 10.0,
            payload: p,
            attacker_cc: AttackerCc::default(),
            schedule: Vec::new(),
        };
        subtract_active_buff_leaks(std::slice::from_ref(&cb), &mut defense);
        assert_eq!(defense.energy_absorption_pct, 0.0);
    }
}
#[test]
fn probe() {
    use crate::{PlayerDefense, Scenario};
    use gd_model::damage;
    let mut d = PlayerDefense {
        life: 10000.0,
        da: 1000.0,
        max_resists: [80.0; damage::N_TYPES],
        ..Default::default()
    };
    d.resists[damage::PHYS as usize] = 200.0;
    let mut s = Scenario::preset("celestial").unwrap();
    let mut dps = [0.0; damage::N_TYPES];
    dps[damage::PHYS as usize] = 5000.0;
    s.attack_rate = 1.0;
    s.attacker_oa = 1000.0;
    s.dps_by_type = dps;
    s.hit_size_mix = vec![(1.0, 1.0)];
    let (l, m, inc, _, _) = incoming_process(&s, &d, 0.0);
    eprintln!(
        "landed {l} mean {m} incoming {inc} mult {}",
        d.resist_mult(damage::PHYS as usize)
    );
}
