//! Scenario-based survival + circuit breakers.
//!
//! Survival evaluation uses an ensemble of six incoming-damage scenarios.
//! Each scenario models an endgame encounter archetype: the attacker's
//! OA/crit against the player's DA (hit chance), the attacker's attack rate,
//! the expected
//! incoming damage per second by type, the hit-size distribution (a
//! normalized mixture), and the burst window percentile.
//!
//! Incoming crowd control is out of the model: whether an enemy lands its
//! stun is opponent-dependent and
//! not worth modeling, so the scenario presets carry their CC streams
//! (`cc_chance`/`cc_duration`/`cc_kind`) as DESCRIPTIVE documentation only
//! and nothing consumes them. The six per-type CC-resist fields stay parsed
//! and classified Supported in gd-model/charsheet, but they are unused by
//! the survival math by design.
//!
//! # Outcome metrics
//!
//! Per scenario the model produces: time to death without healing, time to
//! death with sustain (life regen + the evaluator's target-specific,
//! source-aware ADCTH result at rotation-derived rates), the mitigated
//! burst-window percentile damage, burst survival with and without
//! circuit-breaker coverage, and the authored DoT pressure the scenario
//! carries (see `DotProfile`).
//!
//! # Determinism
//!
//! Like the rotation scheduler, the survival model is a deterministic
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
//!   hit process, exactly like the stream.
//! - **On-hit breakers** (`Skill_OnHitAttackRadius`, on-hit/crit buff-self
//!   procs): trigger per landed hit at `onHitActivationChance` with the
//!   §8.1 renewal rate `pλ/(1 + pλc)`; their contribution is attacker CC
//!   (stun/slow/fumble) reducing the attacker's effective attack rate while
//!   the scenario enemy is CC-eligible.
//! - **Active defensive buffs** (pressed buffs with absorb payloads, e.g.
//!   Arcane Shield): their window schedule is taken from the action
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

/// Damage type order of the single-hit defense thresholds.
pub const DEFENSE_DAMAGE_TYPES: [u8; N_TYPES] = [
    damage::PHYS,
    damage::PIERCE,
    damage::FIRE,
    damage::COLD,
    damage::LIGHTNING,
    damage::POISON,
    damage::VITALITY,
    damage::AETHER,
    damage::CHAOS,
    damage::BLEEDING,
];

/// Total raw size of the reference hit, split equally across the damage types.
pub const DEFENSE_REFERENCE_HIT: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefenseBreakdown {
    /// Full-life lethal threshold in `DEFENSE_DAMAGE_TYPES` order.
    pub max_hit_by_type: [f64; N_TYPES],
    /// Life divided by the fraction of the reference hit that gets through.
    pub ehp_reference: f64,
    pub life_regen_per_sec: f64,
    pub leech_per_sec: f64,
    pub total_recovery_per_sec: f64,
}

/// Model a landed hit on the folded sheet, with no critical hit, shield
/// block, enemy debuff or temporary reaction. Bleeding is treated as a single
/// damage lane for this reference calculation. Fully absorbed hits give
/// infinite EHP. Leech is the evaluator's healing rate for the selected target.
pub fn defense_breakdown(
    sheet: &Sheet,
    difficulty: Difficulty,
    leech_per_sec: f32,
) -> DefenseBreakdown {
    let mut defense = PlayerDefense::from_sheet(sheet);
    defense.resists = difficulty.sheet_resistances(sheet).effective_uncapped;
    // Ignore 100% temporary invulnerability buffs (e.g. Blade Barrier, Mirror of Ereoctes)
    // folded onto the static sheet so analytical EHP and Max Hit Taken remain finite and meaningful.
    if defense.damage_absorbed_pct >= 99.0 {
        defense.damage_absorbed_pct = 0.0;
    }
    let life = f64::from(defense.life.max(0.0));
    let armor = f64::from(defense.armor.max(0.0));
    let armor_absorption = f64::from(defense.absorption / 100.0).clamp(0.0, 1.0);
    let taken = defense.damage_taken_after_percent_absorb();
    let flat_absorb = f64::from(defense.damage_absorbed);
    let max_hit_by_type = DEFENSE_DAMAGE_TYPES.map(|ty| {
        let resist_mult = f64::from(defense.resist_mult(ty as usize));
        if life == 0.0 {
            return 0.0;
        }
        if taken == 0.0 || resist_mult == 0.0 {
            return f64::INFINITY;
        }
        let after_armor = ((life + flat_absorb) / taken).max(0.0);
        let after_resist = if ty != damage::PHYS {
            after_armor
        } else if after_armor < armor * (1.0 - armor_absorption) {
            after_armor / (1.0 - armor_absorption)
        } else {
            after_armor + armor * armor_absorption
        };
        after_resist / resist_mult
    });
    let portion = (DEFENSE_REFERENCE_HIT / N_TYPES as f64) as f32;
    let reference = DEFENSE_DAMAGE_TYPES
        .into_iter()
        .map(|ty| defense.after_resist_and_armor(portion, ty as usize))
        .sum::<f64>();
    let reference_taken = defense.after_absorption(reference);
    let ehp_reference = if life == 0.0 {
        0.0
    } else {
        life / (reference_taken / DEFENSE_REFERENCE_HIT)
    };
    let life_regen_per_sec = f64::from(defense.life_regen);
    let leech_per_sec = f64::from(leech_per_sec);
    DefenseBreakdown {
        max_hit_by_type,
        ehp_reference,
        life_regen_per_sec,
        leech_per_sec,
        total_recovery_per_sec: life_regen_per_sec + leech_per_sec,
    }
}

/// Instant analytical defense scores derived directly from `defense_breakdown`,
/// with zero combat-encounter simulation. `aggregate` and `primary_score` hold
/// the character's analytical Effective Hit Pool (`ehp_reference`).
pub fn analytical_scores(
    sheet: &Sheet,
    difficulty: Difficulty,
    leech_per_sec: f32,
) -> SurvivalScores {
    let breakdown = defense_breakdown(sheet, difficulty, leech_per_sec);
    let ehp = if breakdown.ehp_reference.is_finite() {
        breakdown.ehp_reference as f32
    } else {
        0.0
    };
    SurvivalScores {
        outcomes: Vec::new(),
        aggregate: ehp,
        primary_score: ehp,
        worst_scenario: None,
        floor_deficit: 0.0,
        floor_deficits: Vec::new(),
    }
}

/// Deterministic defenses against single-type hits, in the order Physical,
/// Pierce, Fire, Cold, Lightning, Acid/Poison, Vitality, Aether, Chaos, Bleeding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefenseSummary {
    /// Raw hit size at which the remaining damage equals full life.
    pub max_hit: [f32; 10],
    /// Full life divided by the fraction of a reference hit that gets through.
    pub ehp: [f32; 10],
    pub life_regen_per_sec: f32,
    pub leech_per_sec: f32,
    pub total_recovery_per_sec: f32,
    /// Lowest signed margin between supplied resistance and its cap.
    pub min_resist_overcap: f32,
}

/// Uses post-difficulty, uncapped resistances in percentage points. The
/// reference hit determines armor's contribution to EHP. A zero reference
/// uses the small-hit limit. A fully mitigated lane has infinite EHP.
#[allow(clippy::too_many_arguments)]
pub fn defense_summary(
    life: f32,
    armor: f32,
    absorption_pct: f32,
    damage_absorption_pct: f32,
    effective_resists: [f32; 10],
    resist_caps: [f32; 10],
    life_regen: f32,
    adcth_pct: f32,
    practical_dps: f32,
    reference_hit: f32,
) -> DefenseSummary {
    let life = life.max(0.0);
    let armor = armor.max(0.0);
    let absorption = (absorption_pct / 100.0).clamp(0.0, 1.0);
    let damage_taken = 1.0 - (damage_absorption_pct / 100.0).clamp(0.0, 1.0);
    let mut max_hit = [0.0; 10];
    let mut ehp = [0.0; 10];
    let mut min_resist_overcap = f32::INFINITY;
    for t in 0..10 {
        let resist = effective_resists[t].min(resist_caps[t]);
        min_resist_overcap = min_resist_overcap.min(effective_resists[t] - resist_caps[t]);
        let resist_factor = (1.0 - resist / 100.0).max(0.0);
        let mut reference_factor = resist_factor * damage_taken;
        if life == 0.0 {
            continue;
        }
        if reference_factor == 0.0 {
            max_hit[t] = f32::INFINITY;
            ehp[t] = f32::INFINITY;
            continue;
        }
        let mut lethal = life / damage_taken;
        if t == damage::PHYS as usize {
            // Invert x - absorption * min(armor, x) = life / damage_taken
            // in the two regions of the post-resistance hit x.
            lethal = if lethal <= armor * (1.0 - absorption) {
                lethal / (1.0 - absorption)
            } else {
                lethal + armor * absorption
            };
            let post_resist = reference_hit * resist_factor;
            reference_factor *= if post_resist > 0.0 {
                damage::armor_factor_post_resist(armor, absorption, post_resist)
            } else if armor > 0.0 {
                1.0 - absorption
            } else {
                1.0
            };
        }
        max_hit[t] = lethal / resist_factor;
        ehp[t] = life / reference_factor;
    }
    let leech_per_sec = practical_dps.max(0.0) * (adcth_pct.max(0.0) / 100.0);
    DefenseSummary {
        max_hit,
        ehp,
        life_regen_per_sec: life_regen,
        leech_per_sec,
        total_recovery_per_sec: life_regen + leech_per_sec,
        min_resist_overcap,
    }
}

/// Capped TTW horizon: outcomes beyond it are reported as the horizon and
/// the aggregation score caps there. Keeps infinite-sustain builds finite in
/// the ensemble without lying about their survivability.
pub const HORIZON_SECONDS: f32 = 300.0;
/// The aggregation score cap: `min(TTW-with-sustain, SCORE_CAP_SECONDS)`.
pub const SCORE_CAP_SECONDS: f32 = HORIZON_SECONDS;

/// The crowd-control kind of a scenario's incoming CC stream.
/// DESCRIPTIVE ONLY: crowd control is opponent-dependent and not worth
/// modeling, so
/// the kind documents what each encounter's CC stream would carry (per the
/// data census: bosses stun via named skills; the mixed celestial stream is
/// untyped) but no calculation reads it — per-type CC resists are
/// likewise unused by the survival math.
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
    /// The scenario preset's dominant CC kind, per the data
    /// census: over all four databases,
    /// exactly ONE enemy skill applies Knockdown (the malmouth grenado NPC
    /// skill); plain melee applies NO CC; bosses and creature casters apply
    /// Stun — themed as Freeze/Petrify where the art demands — via NAMED
    /// skills with 0.3-2.5 s durations. Presets therefore model stun
    /// except the mixed celestial stream (Generic).
    ///
    /// Descriptive metadata only: no survival
    /// calculation consumes the kind.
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

/// The authored enemy-DoT application profile of one scenario. Enemy
/// damage-over-time on the
/// player was absent from the model; each preset now carries an expected
/// DoT pressure alongside its strike stream.
///
/// All magnitudes are qualitative endgame-encounter calibration, flagged
/// Approximate like every other survival magnitude — no capture validates
/// them. The three quantities are linked by Little's law: an application
/// rate of `λ` with mean duration `d` keeps `λ·d` concurrent applications,
/// and `dps/λ` is the total damage of one application.
///
/// Pipeline position: DoT ticks join the incoming stream AFTER dodge and
/// block (they are applications, not strikes — no OA/DA roll, no dodge,
/// no block, no per-hit absorption, no crit) but BEFORE armor/resist per
/// type. Sustain is unchanged: regen + leech already net against the
/// TOTAL incoming stream.
#[derive(Debug, Clone, Copy, Default)]
pub struct DotProfile {
    /// Expected steady-state pre-mitigation DoT DPS by damage type.
    pub dps_by_type: [f32; N_TYPES],
    /// Expected DoT applications per second by damage type.
    pub applications_per_sec: [f32; N_TYPES],
    /// Mean duration of one DoT application in seconds (one value per
    /// scenario: the preset's dominant debuff family).
    pub mean_duration_seconds: f32,
}

impl DotProfile {
    /// Total authored pre-mitigation DoT DPS across all types.
    pub fn total_dps(&self) -> f32 {
        self.dps_by_type.iter().sum()
    }
}

/// One incoming-damage scenario.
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
    /// DESCRIPTIVE ONLY (opponent-dependent, not
    /// worth modeling) — documented calibration for the encounter's CC
    /// stream; no survival calculation consumes it.
    pub cc_chance: f32,
    /// Crowd-control duration in seconds. DESCRIPTIVE ONLY;
    /// no survival calculation consumes it.
    pub cc_duration: f32,
    /// Which crowd-control kind the scenario's CC stream would carry.
    /// DESCRIPTIVE ONLY; no survival calculation
    /// consumes it.
    pub cc_kind: CcKind,
    /// Share of the attacker's attacks that are projectiles (0..1): the
    /// player's projectile deflect counts against this share.
    pub projectile_share: f32,
    /// The authored enemy-DoT pressure of this scenario (qualitative
    /// calibration, Approximate).
    pub dot: DotProfile,
    /// The enemy's defensive profile for the player's outgoing damage —
    /// drives the leech rate via the rotation DPS against this profile.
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
    /// huge hits). DoT pressure spans light
    /// incidental debuffs on trash (~66 DPS) to the heaviest broad coverage
    /// on the celestial benchmark (~3,100 DPS); the per-preset assumption
    /// entries are documented in the preset definitions below. Against a capped-resist
    /// 22k-life endgame build the celestial scenario kills in ~25 s without
    /// healing, trash is sustainable, and the burst windows distinguish
    /// builds with and without circuit-breaker coverage.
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
        // DoT profile authoring helper: (type, steady-state DPS,
        // applications/s) triples plus one mean duration. Qualitative
        // calibration spans, light (trash) to heaviest (celestial);
        // documented per preset in the definitions below.
        let dot = |entries: &[(u8, f32, f32)], duration: f32| -> DotProfile {
            let mut p = DotProfile {
                mean_duration_seconds: duration,
                ..DotProfile::default()
            };
            for &(t, dps, rate) in entries {
                p.dps_by_type[t as usize] = dps;
                p.applications_per_sec[t as usize] = rate;
            }
            p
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
                // DoT calibration, LIGHT: only caster trash applies brief
                // burns/poison between swings; most packs apply none.
                dot: dot(
                    &[
                        (damage::POISON, 25.0, 1.0),
                        (damage::FIRE, 25.0, 0.8),
                        (damage::COLD, 8.0, 0.3),
                        (damage::AETHER, 8.0, 0.3),
                    ],
                    2.0,
                ),
                projectile_share: 0.3,
                outgoing: TargetProfile {
                    resists: physical_heavy(15.0),
                    da: 1_200.0,
                    armor: 800.0,
                    absorption: 50.0,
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
                // DoT calibration, LIGHT-MID: fast weapon-swarm enemies
                // reapply small bleeds/poisons frequently at low uptime.
                dot: dot(
                    &[
                        (damage::PIERCE, 40.0, 2.0),
                        (damage::POISON, 15.0, 1.0),
                        (damage::LIGHTNING, 20.0, 0.5),
                        (damage::VITALITY, 10.0, 0.4),
                    ],
                    1.5,
                ),
                projectile_share: 0.6,
                outgoing: TargetProfile {
                    resists: physical_heavy(10.0),
                    da: 1_400.0,
                    armor: 1_000.0,
                    absorption: 60.0,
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
                // DoT calibration, MODERATE + BLEED-HEAVY: each smash
                // carries a heavy physical bleed; sparse otherwise.
                dot: dot(
                    &[
                        (damage::PHYS, 300.0, 0.3),
                        (damage::FIRE, 60.0, 0.4),
                        (damage::VITALITY, 60.0, 0.3),
                    ],
                    4.0,
                ),
                projectile_share: 0.1,
                outgoing: TargetProfile {
                    resists: physical_heavy(25.0),
                    da: 2_400.0,
                    armor: 3_000.0,
                    absorption: 80.0,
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
                // DoT calibration, MODERATE elemental: volley debuffs burn
                // and scorch in the caster's own elements.
                dot: dot(
                    &[
                        (damage::AETHER, 200.0, 0.8),
                        (damage::CHAOS, 150.0, 0.6),
                        (damage::FIRE, 120.0, 0.8),
                        (damage::COLD, 100.0, 0.6),
                        (damage::LIGHTNING, 100.0, 0.6),
                    ],
                    3.0,
                ),
                projectile_share: 0.8,
                outgoing: TargetProfile {
                    resists: physical_heavy(30.0),
                    da: 2_600.0,
                    armor: 2_000.0,
                    absorption: 70.0,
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
                // DoT calibration, HEAVY long-duration: a steady boss fight
                // keeps several bleeding/poisoning/burning sources up.
                dot: dot(
                    &[
                        (damage::PHYS, 350.0, 0.7),
                        (damage::POISON, 250.0, 0.8),
                        (damage::FIRE, 200.0, 0.7),
                        (damage::VITALITY, 150.0, 0.6),
                        (damage::CHAOS, 150.0, 0.6),
                        (damage::COLD, 100.0, 0.5),
                        (damage::AETHER, 100.0, 0.5),
                    ],
                    5.0,
                ),
                projectile_share: 0.3,
                outgoing: TargetProfile {
                    resists: physical_heavy(35.0),
                    da: 2_800.0,
                    armor: 2_500.0,
                    absorption: 70.0,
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
                // DoT calibration, HEAVIEST broad coverage: the celestial
                // benchmark keeps every damage family's DoT pressure live
                // with long durations.
                dot: dot(
                    &[
                        (damage::PHYS, 500.0, 0.8),
                        (damage::PIERCE, 150.0, 0.5),
                        (damage::FIRE, 400.0, 0.9),
                        (damage::COLD, 350.0, 0.8),
                        (damage::LIGHTNING, 350.0, 0.8),
                        (damage::AETHER, 450.0, 0.8),
                        (damage::CHAOS, 400.0, 0.7),
                        (damage::VITALITY, 250.0, 0.6),
                        (damage::POISON, 250.0, 0.6),
                    ],
                    6.0,
                ),
                projectile_share: 0.2,
                outgoing: TargetProfile {
                    resists: [60.0; N_TYPES],
                    da: 3_000.0,
                    armor: 4_000.0,
                    absorption: 100.0,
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

/// The player's folded defense model.
///
/// `block`/`block_chance`/`block_recovery_seconds` come from the equipped
/// shield (`defensiveBlock` / `defensiveBlockChance` / `blockRecoveryTime`,
/// per-slot items). Fumble is not modeled on the
/// player side: the installed data carries no player-side fumble stat
/// (`offensiveFumble*` are attacker stats), so attacker fumble is a
/// documented approximation. Dodge is modeled
/// as a percent chance to avoid an attack entirely.
///
/// CC resists are deliberately ABSENT: the sheet
/// still folds `defensiveCrowdControl`, the six per-type values, and the cap
/// (all classified Supported in gd-model), but crowd control is
/// opponent-dependent and not worth modeling, so no survival defense state
/// carries or consumes them.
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
    /// (`characterEnergyAbsorptionPercent`). Reverse-engineering verdict:
    /// the engine feeds `ea × 0.01 × attack magnitude` to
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
    #[cfg(test)]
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

    fn after_resist_and_armor(&self, hit: f32, ty: usize) -> f64 {
        let post_resist = hit * self.resist_mult(ty);
        let armor_factor = if ty == damage::PHYS as usize {
            damage::armor_factor_post_resist(self.armor, self.absorption / 100.0, post_resist)
        } else {
            1.0
        };
        f64::from(post_resist) * f64::from(armor_factor)
    }

    fn damage_taken_after_percent_absorb(&self) -> f64 {
        1.0 - f64::from((self.damage_absorbed_pct / 100.0).clamp(0.0, 1.0))
    }

    fn after_absorption(&self, hit: f64) -> f64 {
        (hit * self.damage_taken_after_percent_absorb() - f64::from(self.damage_absorbed)).max(0.0)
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
    /// (`characterEnergyAbsorptionPercent`). Report-only income,
    /// carried with full parity so breaker windows keep the sheet state
    /// consistent; never a damage term.
    pub energy_absorb_pct: f32,
    /// Dodge chance while active.
    pub dodge_pct: f32,
    /// Projectile deflect chance while active.
    pub deflect_pct: f32,
    /// Resist deltas (added to the player's resists).
    pub resists: [f32; N_TYPES],
    /// Max-resist deltas.
    pub max_resists: [f32; N_TYPES],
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
    /// Pressed defensive buff; its windows come from the stream.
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

/// One circuit breaker / defensive event.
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
    /// from the action stream (or the static cadence in static mode).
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
    /// Effective sustain per second at the base state: regen + leech (the
    /// CC-fraction reduction is out of the model with the CC resists).
    pub sustain_per_sec: f32,
    /// Source-aware leech healing per second against this scenario target.
    pub leech_per_sec: f32,
    /// REPORT-ONLY energy income from `characterEnergyAbsorptionPercent`:
    /// landed hits × raw mean hit × pct/100, the `AddManaSlow` rate the
    /// engine would grant. Approximate: the exact engine
    /// parameter is unlocated and the regen-derived pool cap is unmodeled.
    /// Never consumed by the simulation or any score.
    pub energy_absorbed_per_sec: f32,
    /// Mitigated steady-state DoT pressure of this scenario (qualitative
    /// calibration, Approximate). Also included in
    /// `incoming_dps_base`, TTW, and the burst window — reported separately
    /// so builds can see the DoT share of their incoming stream.
    pub dot_pressure_per_sec: f32,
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

/// The default scenario ensemble: all six presets with unit weights.
pub fn default_scenarios() -> Vec<ScenarioSpec> {
    Scenario::PRESETS
        .iter()
        .filter_map(|&n| ScenarioSpec::preset(n))
        .collect()
}

/// Survival ensemble configuration ( wiring, reusing the aggregation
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
// Test-only legacy encounter simulator & unit tests (completely stripped from
// all production builds — production uses instant analytical defense metrics)
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::items::{Classification, GrantLevel, Item, ItemDb, ItemGrant, Slot};
    use gd_model::procs::ProcTrigger;
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;
    use std::collections::HashMap;
    use std::sync::Arc;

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
    ///
    /// Deterministic expectations: the OA/DA roll enters as the expected hit
    /// chance and the expected crit multiplier per landed hit (`crit_mult /
    /// pth`), dodge/deflect as an avoidance fraction, block as its cooldown-
    /// adjusted expected reduction per hit, and armor as the per-hit factor of
    /// the physical portion (nonlinear in hit size, so evaluated per mixture
    /// bin). The burst second moment remains approximate: it squares the
    /// expected post-block damage rather than modeling the Bernoulli block event.
    ///
    /// The scenario's DoT pressure joins AFTER dodge/block — applications are
    /// not strikes, so no OA/DA roll, dodge, block, per-hit absorption, or crit
    /// applies — but BEFORE armor/resist per type. Armor is evaluated at the
    /// smoothed per-second tick scale (the engine's true tick cadence is not
    /// modeled; documented approximation).
    ///
    /// Crowd control is absent: no CC-resist term exists,
    /// and the scenario's descriptive CC stream never alters these rates.
    struct Incoming {
        /// Landed hits per second (after the DA roll and dodge).
        landed: f32,
        /// Expected mitigated STRIKE damage per landed hit (mixture-weighted;
        /// excludes DoT pressure).
        mean: f32,
        /// Mixture-weighted second moment of the per-hit damage (burst input;
        /// strikes only).
        second: f32,
        /// Expected total incoming DPS (`landed × mean` + DoT pressure).
        incoming: f32,
        /// Mitigated steady-state DoT DPS at this defense state.
        dot_pressure: f32,
        /// DoT burst-variance RATE: the variance of the DoT window integral per
        /// second of window length, `Σ mitᵗ²/(3λᵗ)` (Poisson shot noise of the
        /// applications' overlap with the window; spikier when applications are
        /// rare and large).
        dot_variance_rate: f32,
    }

    fn incoming_process(scenario: &Scenario, d: &PlayerDefense, attacker_cc: f32) -> Incoming {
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
        let avoid =
            (d.dodge_pct + scenario.projectile_share * d.deflect_pct).clamp(0.0, 100.0) / 100.0;
        let rate = scenario.attack_rate.max(0.0) * (1.0 - attacker_cc.clamp(0.0, 1.0));
        let landed = rate * hit_chance * (1.0 - avoid);
        let block_probability = d.effective_block_probability(landed) as f64;

        let mut mean = 0.0f64;
        let mut second = 0.0f64;
        for &(frac, mult) in &scenario.hit_size_mix {
            let mut raw = 0.0f64;
            for t in 0..N_TYPES {
                let h = scenario.dps_by_type[t] / scenario.attack_rate.max(1e-9) * mult;
                raw += d.after_resist_and_armor(h, t);
            }
            // Block (expected value per hit), then % absorb (damage absorption
            // only), then flat absorb. Energy absorption is NOT a damage term:
            // CombatManager::TakeAttack feeds it to AddManaSlow (energy income)
            // while ApplyDamage -> SubtractLife never reads it. It is reported
            // per scenario, never folded here.
            let blocked = block_probability * (d.block.max(0.0) as f64).min(raw);
            let after = d.after_absorption(raw - blocked);
            let after = after * crit_cond as f64;
            mean += frac as f64 * after;
            second += frac as f64 * after * after;
        }
        let mean = mean as f32;
        // The DoT stream: mitigated per type by
        // resist + armor only — it bypasses dodge/block/absorb/crit entirely
        // (applications, not strikes).
        let mut dot_pressure = 0.0f64;
        let mut dot_variance_rate = 0.0f64;
        for t in 0..N_TYPES {
            let dps = scenario.dot.dps_by_type[t];
            if dps <= 0.0 {
                continue;
            }
            let rate = (scenario.dot.applications_per_sec[t] as f64).max(1e-9);
            let post_resist = dps * d.resist_mult(t);
            let mit = if t == damage::PHYS as usize {
                post_resist
                    * damage::armor_factor_post_resist(d.armor, d.absorption / 100.0, post_resist)
            } else {
                post_resist
            };
            dot_pressure += mit as f64;
            // One application carries mit/rate total damage; the shot-noise
            // variance of its window overlap is D²·λ/3 per second of window.
            dot_variance_rate += mit as f64 * mit as f64 / (3.0 * rate);
        }
        Incoming {
            landed,
            mean,
            second: second as f32,
            incoming: landed * mean + dot_pressure as f32,
            dot_pressure: dot_pressure as f32,
            dot_variance_rate: dot_variance_rate as f32,
        }
    }

    /// The percentile burst-window damage of a compound-Poisson process: the
    /// normal approximation `λTμ + Φ⁻¹(p)·√(λT·E[X²])` over the strike mixture's
    /// second moment, plus the DoT stream as an independent normal component
    /// (`dot_pressure·W` mean, `W·dot_variance_rate` variance) — the joint tail
    /// of the two processes shares the one z-quantile.
    fn burst_percentile_damage(
        landed: f32,
        mean: f32,
        second_moment: f32,
        dot_pressure: f32,
        dot_variance_rate: f32,
        window: f32,
        percentile: f32,
    ) -> f32 {
        let lambda_t = (landed * window).max(0.0) as f64;
        let strike_mean = (landed * mean * window).max(0.0) as f64;
        let dot_mean = (dot_pressure * window).max(0.0) as f64;
        let variance =
            (lambda_t * second_moment as f64 + window as f64 * dot_variance_rate as f64).max(0.0);
        let z = inv_normal(percentile.clamp(1e-6, 0.999) as f64);
        (strike_mean + dot_mean + z * variance.sqrt()).max(0.0) as f32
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

        /// The expected incoming DPS of the current state, with the on-hit
        /// breakers' attacker CC folded in. (Attacker-side CC — the player's
        /// own procs slowing the enemy — is a distinct mechanic and stays; the
        /// incoming-CC stream on the player is out of the model.)
        fn rates(&self, d: &PlayerDefense) -> f32 {
            let base = incoming_process(self.scenario, d, 0.0);
            if !self.cbs_enabled || !self.scenario.cc_eligible {
                return base.incoming;
            }
            let mut cc_uptime = 0.0;
            let landed = base.landed as f64;
            for cb in &self.cbs {
                let CbTrigger::OnHit { chance_pct } = cb.breaker.trigger else {
                    continue;
                };
                let p = (chance_pct / 100.0).clamp(0.0, 1.0) as f64;
                let c = cb.breaker.cooldown_seconds.max(0.0) as f64;
                let trigger_rate = if c > 0.0 {
                    p * landed / (1.0 + p * landed * c)
                } else {
                    p * landed
                };
                let cc = &cb.breaker.attacker_cc;
                let stun =
                    (trigger_rate * cc.stun_duration as f64 * (cc.stun_chance / 100.0) as f64)
                        .min(1.0);
                let slow = (trigger_rate * cc.slow_duration as f64).min(1.0)
                    * (cc.slow_pct as f64 / 100.0);
                let fumble = (trigger_rate * cc.fumble_duration as f64).min(1.0)
                    * (cc.fumble_pct as f64 / 100.0);
                cc_uptime += stun + slow + fumble;
            }
            let attacker_cc = cc_uptime.min(1.0) as f32;
            if attacker_cc > 0.0 {
                return incoming_process(self.scenario, d, attacker_cc).incoming;
            }
            base.incoming
        }

        /// Effective sustain is regen plus leech, clamped to zero. It runs at
        /// full rate in every scenario. Crowd control does not reduce sustain.
        fn sustain_eff(&self) -> f64 {
            (self.sustain.life_regen + self.sustain.leech_per_sec).max(0.0) as f64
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
                if self.life <= threshold + 1e-9
                    && cb.ready_at <= t + 1e-9
                    && self.t >= cb.window_end
                {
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
                let incoming = self.rates(&d);
                let sustain = self.sustain_eff();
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
        let r_base = incoming_process(scenario, base, 0.0).incoming;
        let r_with = incoming_process(scenario, &with, 0.0).incoming;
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
        let landed = incoming_process(scenario, defense, 0.0).landed;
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
        let stun =
            (trigger_rate * cc.stun_duration as f64 * (cc.stun_chance / 100.0) as f64).min(1.0);
        let slow = (trigger_rate * cc.slow_duration as f64).min(1.0) * (cc.slow_pct as f64 / 100.0);
        let fumble =
            (trigger_rate * cc.fumble_duration as f64).min(1.0) * (cc.fumble_pct as f64 / 100.0);
        let uptime = (stun + slow + fumble).min(1.0) as f32;
        let reduced = if scenario.cc_eligible && uptime > 0.0 {
            let r_base = incoming_process(scenario, defense, 0.0).incoming;
            let r_cc = incoming_process(scenario, defense, uptime).incoming;
            (r_base - r_cc).max(0.0)
        } else {
            0.0
        };
        (uptime, (trigger_rate * 60.0) as f32, reduced)
    }

    /// Clip active-buff windows and collapse overlapping or adjacent coverage.
    fn union_buff_windows(schedule: &mut Vec<(f64, f64)>, horizon: f64) {
        schedule.retain_mut(|(start, end)| {
            if *start < *end && *start < horizon && *end > 0.0 {
                *start = start.max(0.0);
                *end = end.min(horizon);
                true
            } else {
                false
            }
        });
        schedule.sort_by(|a, b| a.0.total_cmp(&b.0));
        schedule.dedup_by(|next, previous| {
            if next.0 <= previous.1 {
                previous.1 = previous.1.max(next.1);
                true
            } else {
                false
            }
        });
    }

    /// Evaluate one scenario end to end (test-only; stripped from all production
    /// code paths in favor of analytical `defense_breakdown` / `analytical_scores`).
    fn evaluate_scenario(
        scenario: &Scenario,
        defense: &PlayerDefense,
        sustain: SustainInput,
        mut breakers: Vec<CircuitBreaker>,
    ) -> ScenarioOutcome {
        let horizon = HORIZON_SECONDS as f64;
        for breaker in &mut breakers {
            if matches!(breaker.trigger, CbTrigger::ActiveBuff) {
                union_buff_windows(&mut breaker.schedule, horizon);
            }
        }

        let base = incoming_process(scenario, defense, 0.0);
        let landed = base.landed;
        let burst_damage = burst_percentile_damage(
            landed,
            base.mean,
            base.second,
            base.dot_pressure,
            base.dot_variance_rate,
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
        let window_mean = (base.incoming as f64) * scenario.burst_window_seconds as f64;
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
        let mut cb_outcomes = Vec::with_capacity(with_sustain.cbs.len());
        for sim_cb in &with_sustain.cbs {
            let cb = &sim_cb.breaker;
            let (contribution, triggers_per_minute, window_uptime) = match cb.trigger {
                CbTrigger::OnHit { .. } => {
                    let (uptime, tpm, reduced) = onhit_metrics(scenario, defense, cb);
                    (reduced, tpm, uptime)
                }
                CbTrigger::ActiveBuff => {
                    let contribution =
                        breaker_contribution(scenario, defense, cb, &cb.schedule, horizon);
                    let covered: f64 = cb.schedule.iter().map(|&(s, e)| e - s).sum();
                    let uptime = (covered / horizon).min(1.0) as f32;
                    (contribution, 0.0, uptime)
                }
                _ => {
                    let contribution = breaker_contribution(
                        scenario,
                        defense,
                        cb,
                        &sim_cb.active_intervals,
                        horizon,
                    );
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
            base.incoming
        };
        // Sustain runs at full rate: the CC-fraction reduction is out of the
        // model with the CC resists.
        let sustain_per_sec = sustain.life_regen + sustain.leech_per_sec;
        // Report-only energy absorption income: the raw (pre-
        // mitigation) mean hit × landed rate × pct. The hit-size mixture is
        // normalized to mean 1, so the raw mean per attack is the total DPS
        // divided by the attack rate.
        let raw_mean_hit =
            scenario.dps_by_type.iter().sum::<f32>() / scenario.attack_rate.max(1e-9);
        let energy_absorbed_per_sec =
            landed * raw_mean_hit * defense.energy_absorption_pct.max(0.0) / 100.0;
        ScenarioOutcome {
            scenario: scenario.name.to_string(),
            description: scenario.description,
            hit_chance_pct: (damage::pth(scenario.attacker_oa, defense.da) / 100.0).clamp(0.0, 1.0)
                * 100.0,
            landed_hits_per_sec: landed,
            incoming_dps_base: base.incoming,
            incoming_dps_coverage: incoming_coverage,
            sustain_per_sec,
            leech_per_sec: sustain.leech_per_sec,
            energy_absorbed_per_sec,
            dot_pressure_per_sec: base.dot_pressure,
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
    /// incoming stream (strikes AND DoT pressure) scaled by `rho` — the
    /// percentile event realizes as one uniform multiplier, so the simulated
    /// window total equals the reported percentile figure.
    fn burst_sim(
        scenario: &Scenario,
        defense: &PlayerDefense,
        sustain: SustainInput,
        breakers: Vec<CircuitBreaker>,
        rho: f64,
        window: f64,
        cbs_enabled: bool,
    ) -> bool {
        let rho = rho as f32;
        let scaled = Scenario {
            dps_by_type: std::array::from_fn(|t| scenario.dps_by_type[t] * rho),
            dot: DotProfile {
                dps_by_type: std::array::from_fn(|t| scenario.dot.dps_by_type[t] * rho),
                applications_per_sec: std::array::from_fn(|t| {
                    scenario.dot.applications_per_sec[t] * rho
                }),
                mean_duration_seconds: scenario.dot.mean_duration_seconds,
            },
            ..scenario.clone()
        };
        let sim = HealthSim::new(&scaled, defense, sustain, breakers, window, cbs_enabled);
        sim.run().survived
    }

    // ---------------------------------------------------------------------------
    // Evaluator integration: circuit-breaker extraction and the survival report
    // ---------------------------------------------------------------------------

    use gd_evaluator::build::{BuildResult, Evaluator};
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

    /// Whether a payload carries anything the survival model can use. CC
    /// resists do NOT count: the survival math no
    /// longer consumes them, so a payload of only CC resists is not a breaker.
    fn payload_has_defense(p: &CbPayload) -> bool {
        p.da != 0.0
            || p.armor != 0.0
            || p.absorb_flat != 0.0
            || p.absorb_pct != 0.0
            || p.energy_absorb_pct != 0.0
            || p.dodge_pct != 0.0
            || p.deflect_pct != 0.0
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
        block_recovery_reduction_pct: u16,
        /// Gear/buff retaliation slow-attack-speed riders:
        /// percent, duration seconds, and the per-hit chance gate.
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
            // The CC-resist vocab entries (defensiveCrowdControl, the six
            // defensive*Type fields, defensiveCrowdControlMaxResist) are parsed
            // and classified Supported in gd-model, but deliberately NOT
            // extracted into breaker payloads: crowd control is out of the
            // survival math.
            block_recovery_reduction_pct: g("characterDefensiveBlockRecoveryReduction"),
            // Retaliation slow-attack-speed riders on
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
            resist: std::array::from_fn(|t| {
                g(&format!("defensive{}", damage::field_name(t as u8)))
            }),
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
    /// action stream's casts of the skill repeated over the survival horizon, or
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
        if !window_seconds.is_finite() || window_seconds <= 0.0 {
            return Vec::new();
        }
        let duration = f64::from(window_seconds);
        let horizon = f64::from(HORIZON_SECONDS);
        if let Some(report) = rotation.filter(|r| r.window.is_finite() && r.window > 0.0) {
            let casts: Vec<f64> = report
                .actions
                .iter()
                .filter(|a| {
                    a.kind == ActionKind::Cast && a.skill.as_deref() == Some(skill.path.as_str())
                })
                .map(|a| a.t)
                .filter(|t| (0.0..report.window).contains(t))
                .collect();
            if let Some(first) = casts.iter().copied().min_by(f64::total_cmp) {
                if duration >= report.window {
                    return if first < horizon {
                        vec![(first, horizon)]
                    } else {
                        Vec::new()
                    };
                }

                // Repeat cast starts. A buff can stay active across a rotation boundary.
                let mut windows = Vec::new();
                let mut offset = 0.0;
                while offset < horizon {
                    for &cast in &casts {
                        let start = offset + cast;
                        if start < horizon {
                            windows.push((start, (start + duration).min(horizon)));
                        }
                    }
                    offset += report.window;
                }
                return windows;
            }
        }
        // Static cadence: the isolated interval `max(C, a)`.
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
        while t < horizon {
            let end = (t + duration).min(horizon);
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

    /// Test-only circuit breaker extraction (stripped from production).
    fn circuit_breakers(
        ev: &Evaluator<'_>,
        build: &Build,
        base: &[f32],
        sheet: &Sheet,
        rotation: Option<&RotationReport>,
    ) -> Vec<CircuitBreaker> {
        let refs = cb_refs(ev.vocab);
        let gear_bonuses = ev.prepare_gear_bonuses(build);
        let mut out = Vec::new();
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = ev.find_skill(path) else {
                continue;
            };
            let level = pts
                .saturating_add(gear_bonuses.skill_bonus(path))
                .min(skill.ultimate);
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
                        let schedule = active_buff_windows(
                            ev, &refs, skill, stats, base, sheet, window, rotation,
                        );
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
        // Gear retaliation slow-attack-speed: the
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

    /// Test-only encounter survival simulation (stripped from all production
    /// binaries — production uses instant analytical `defense_breakdown` / `analytical_scores`).
    fn evaluate_survival(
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
        ev.fold_skills_scoped(&mut base, &mut min_only, build);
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
        let (per_scenario_leech, rotation_report): (Vec<f32>, Option<RotationReport>) =
            match rotation {
                Some(rot) => {
                    let targets: Vec<TargetProfile> =
                        scenarios.iter().map(|s| s.outgoing).collect();
                    let results =
                        evaluate_rotation_targets(ev, build, main_skill, &targets, char_cfg, rot);
                    let report = results.first().and_then(|r| r.rotation.clone());
                    let leech = results.iter().map(|r| r.leech.health_per_second).collect();
                    (leech, report)
                }
                None => {
                    let targets: Vec<TargetProfile> =
                        scenarios.iter().map(|s| s.outgoing).collect();
                    let leech = ev
                        .evaluate_targets(build, main_skill, &targets, char_cfg)
                        .into_iter()
                        .map(|result| result.leech.health_per_second)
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

    /// Test-only helper (stripped from production).
    #[allow(dead_code)]
    fn survival_primary_result(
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
            dot: DotProfile::default(),
            outgoing: TargetProfile::default(),
            cc_eligible: false,
        }
    }

    fn static_proc_skill(path: &str, type_name: &str, stats: Vec<SparseStat>) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![stats],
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

    const DEFENSIVE_BUFF: &str = "skills/defensive_buff.dbr";
    const RELIC: &str = "items/relic.dbr";
    const RELIC_COMPLETION: &str = "items/relic_completion.dbr";

    fn static_proc_fixture(with_proc: bool) -> (Evaluator<'static>, Build) {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let leech = vocab.intern("offensiveLifeLeechMin");
        let main_path = "skills/main.dbr";
        let proc_path = "skills/item_proc.dbr";
        let main = static_proc_skill(
            main_path,
            "Skill_AttackProjectile",
            vec![(fire_min, 100.0), (fire_max, 100.0)],
        );
        let duration = vocab.intern("skillActiveDuration");
        let cooldown = vocab.intern("skillCooldownTime");
        let absorb = vocab.intern("damageAbsorptionPercent");
        let mut buff = static_proc_skill(
            DEFENSIVE_BUFF,
            "Skill_BuffSelfDuration",
            vec![(duration, 4.0), (cooldown, 20.0), (absorb, 10.0)],
        );
        buff.ultimate = 2;
        buff.level_stats
            .push(vec![(duration, 4.0), (cooldown, 20.0), (absorb, 25.0)]);
        let trees = Box::leak(Box::new([ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: static_proc_skill("mastery", "Skill_BuffSelfDuration", Vec::new()),
            skills: vec![main, buff],
        }]));

        let mut helm = Item {
            id: 0,
            path: "items/proc_helm.dbr".to_string(),
            type_name: String::new(),
            name: "Proc Helm".to_string(),
            slot: Slot::Head,
            level: 100,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: vec![(life, 10_000.0)],
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand: false,
        };

        let relic = Item {
            id: 1,
            path: RELIC.to_string(),
            slot: Slot::Relic,
            stats: Vec::new(),
            ..helm.clone()
        };
        let completion = Item {
            path: RELIC_COMPLETION.to_string(),
            skill_bonuses: vec![(DEFENSIVE_BUFF.to_string(), 1)],
            ..relic.clone()
        };
        let mut items = ItemDb {
            items: vec![helm.clone(), relic],
            by_path: HashMap::from([(helm.path.clone(), 0), (RELIC.to_string(), 1)]),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: vec![completion],
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        items.by_slot[gd_model::items::slot_index(Slot::Head)].push(0);
        if with_proc {
            helm.granted_skills.push(ItemGrant {
                skill: proc_path.to_string(),
                level: GrantLevel::Fixed(1),
                auto_controller: Some("controllers/cast_@enemyonattack_20%.dbr".to_string()),
            });
            items.items[0] = helm;
            items.grants.controllers.insert(
                "controllers/cast_@enemyonattack_20%.dbr".to_string(),
                (ProcTrigger::OnAttack, 20.0),
            );
            items.grants.skills.insert(
                proc_path.to_string(),
                static_proc_skill(
                    proc_path,
                    "Skill_AttackProjectile",
                    vec![(fire_min, 50.0), (fire_max, 50.0), (leech, 20.0)],
                ),
            );
            items
                .grants
                .damage_flags
                .insert(proc_path.to_string(), true);
        }

        let items = Box::leak(Box::new(items));
        let sets = Box::leak(Box::new(HashMap::new()));
        let mut ev = Evaluator {
            trees,
            items,
            vocab: Box::leak(Box::new(vocab)),
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: Default::default(),
            sheet_refs: Default::default(),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Arc::new(HashMap::new()),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let mut build = Build {
            main_skill: Some(main_path.to_string()),
            ..Build::default()
        };
        build.skills.points.insert(main_path.to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "items/proc_helm.dbr".to_string());
        (ev, build)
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
    fn analytical_defense_applies_difficulty_armor_and_absorption_in_order() {
        let mut sheet = Sheet {
            life: 1_000.0,
            armor: 200.0,
            absorption: 50.0,
            damage_absorbed_pct: 50.0,
            damage_absorbed: 100.0,
            life_regen: 25.0,
            max_resists: [80.0; N_TYPES],
            ..Sheet::default()
        };
        sheet.resists[damage::POISON as usize] = 100.0;
        let breakdown = defense_breakdown(&sheet, Difficulty::Ultimate, 75.0);
        assert_eq!(breakdown.max_hit_by_type[0], 2_300.0);
        assert_eq!(breakdown.max_hit_by_type[1], 2_200.0);
        assert_eq!(breakdown.max_hit_by_type[5], 4_400.0);
        // 10,000 raw, less 100 armor and 500 poison resistance, then half
        // damage and 100 flat absorb.
        assert!((breakdown.ehp_reference - 10_000.0 / 4.6).abs() < 0.001);
        assert_eq!(breakdown.life_regen_per_sec, 25.0);
        assert_eq!(breakdown.leech_per_sec, 75.0);
        assert_eq!(breakdown.total_recovery_per_sec, 100.0);
    }

    #[test]
    fn defense_summary_inverts_armor_and_uses_reference_hit_for_ehp() {
        let mut resists = [90.0; 10];
        resists[0] = 0.0;
        resists[1] = -20.0;
        let mut caps = [80.0; 10];
        caps[0] = 100.0;
        let result = defense_summary(
            2_000.0, 1_000.0, 75.0, 20.0, resists, caps, 100.0, 8.0, 2_500.0, 800.0,
        );
        assert!((result.max_hit[0] - 3_250.0).abs() < 0.01);
        assert!((result.ehp[0] - 10_000.0).abs() < 0.01);
        assert!((result.max_hit[1] - 2_083.3333).abs() < 0.01);
        assert!((result.max_hit[5] - 12_500.0).abs() < 0.01);
        assert!((result.max_hit[5] - result.ehp[5]).abs() < 0.01);
        assert_eq!(result.min_resist_overcap, -100.0);
        assert_eq!(result.life_regen_per_sec, 100.0);
        assert_eq!(result.leech_per_sec, 200.0);
        assert_eq!(result.total_recovery_per_sec, 300.0);
    }

    #[test]
    fn defense_summary_handles_armor_below_the_coverage_threshold_and_immunity() {
        let small = defense_summary(
            100.0, 1_000.0, 75.0, 0.0, [0.0; 10], [80.0; 10], 0.0, 0.0, 0.0, 400.0,
        );
        assert_eq!(small.max_hit[0], 400.0);
        assert_eq!(small.ehp[0], 400.0);
        let immune = defense_summary(
            100.0, 1_000.0, 100.0, 100.0, [0.0; 10], [80.0; 10], 0.0, 0.0, 0.0, 400.0,
        );
        assert_eq!(immune.max_hit, [f32::INFINITY; 10]);
        assert_eq!(immune.ehp, [f32::INFINITY; 10]);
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

    #[test]
    fn scenario_outgoing_presets_use_percent_absorption_for_physical_mitigation() {
        let expected = [
            ("trash-aoe", 50.0),
            ("fast-small-hits", 60.0),
            ("large-burst", 80.0),
            ("spell-burst", 70.0),
            ("sustained-boss", 70.0),
            ("celestial", 100.0),
        ];
        for (name, absorption) in expected {
            assert_eq!(
                Scenario::preset(name).unwrap().outgoing.absorption,
                absorption
            );
        }

        let target = Scenario::preset("celestial").unwrap().outgoing;
        let factor =
            damage::armor_factor_post_resist(target.armor, target.absorption / 100.0, 1_000.0);
        assert!((factor - 0.0).abs() < 1e-6);
    }

    /// The acceptance fixture: a build's TTW-with-healing tracks its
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

    #[test]
    fn evaluate_survival_includes_static_proc_healing() {
        let config = SurvivalConfig {
            scenarios: vec![ScenarioSpec::preset("celestial").unwrap()],
            ..SurvivalConfig::default()
        };
        let cfg = CharConfig::default();
        let (plain_ev, plain_build) = static_proc_fixture(false);
        let (proc_ev, proc_build) = static_proc_fixture(true);
        let plain = evaluate_survival(
            &plain_ev,
            &plain_build,
            Some("skills/main.dbr"),
            &cfg,
            &config,
            None,
        );
        let with_proc = evaluate_survival(
            &proc_ev,
            &proc_build,
            Some("skills/main.dbr"),
            &cfg,
            &config,
            None,
        );
        assert!(
            with_proc.scores.outcomes[0].time_to_death_sustain_seconds
                > plain.scores.outcomes[0].time_to_death_sustain_seconds,
            "static proc healing must reach survival: plain={} proc={}",
            plain.scores.outcomes[0].time_to_death_sustain_seconds,
            with_proc.scores.outcomes[0].time_to_death_sustain_seconds
        );
    }

    /// The circuit-breaker fixture: a build with a Blast Shield-shaped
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
    /// the scheduler uses for skill readiness), so over the horizon the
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

    #[test]
    fn rotation_buff_casts_repeat_through_survival_horizon() {
        let (ev, mut build) = static_proc_fixture(false);
        build.skills.points.insert(DEFENSIVE_BUFF.to_string(), 1);
        let report = RotationReport {
            execution_profile: Default::default(),
            window: 30.0,
            per_target_dps: Vec::new(),
            actions: [4.0, 28.0]
                .map(|t| gd_model::rotation_report::Action {
                    t,
                    skill: Some(DEFENSIVE_BUFF.to_string()),
                    kind: ActionKind::Cast,
                })
                .to_vec(),
            energy_trace: Vec::new(),
            dry_out: None,
            energy_cost_per_sec: 0.0,
            skills: Vec::new(),
            procs: Vec::new(),
            pet_dps: Vec::new(),
            pet_uptime: Vec::new(),
            reset_simulation: Vec::new(),
            filler: None,
        };
        let base = vec![0.0; ev.vocab.len()];
        let sheet = gd_model::charsheet::compute_sheet_refs(&base, &ev.sheet_refs);
        let breakers = circuit_breakers(&ev, &build, &base, &sheet, Some(&report));
        let schedule = &breakers[0].schedule;
        assert_eq!(schedule.len(), 20);
        assert_eq!(
            &schedule[..4],
            &[(4.0, 8.0), (28.0, 32.0), (34.0, 38.0), (58.0, 62.0)]
        );
        assert_eq!(&schedule[18..], &[(274.0, 278.0), (298.0, 300.0)]);

        let outcome = evaluate_scenario(
            &burst_scenario(),
            &base_defense(),
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            breakers,
        );
        assert_eq!(
            outcome.circuit_breakers[0].window_uptime,
            78.0 / HORIZON_SECONDS
        );
    }

    #[test]
    fn overlapping_active_buff_coverage_counts_once() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let cb = CircuitBreaker {
            trigger: CbTrigger::ActiveBuff,
            payload: CbPayload {
                absorb_pct: 100.0,
                ..CbPayload::default()
            },
            schedule: vec![(2.0, 6.0), (-1.0, 4.0), (295.0, 305.0), (1.0, 3.0)],
            ..blast_shield()
        };
        let outcome = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            vec![cb],
        );
        let breaker = &outcome.circuit_breakers[0];
        let uptime = 11.0 / HORIZON_SECONDS;
        assert_eq!(breaker.window_uptime, uptime);
        assert!((breaker.damage_reduced_per_sec - outcome.incoming_dps_base * uptime).abs() < 1e-3);
        assert!(outcome.time_to_death_seconds > 6.0);
    }

    #[test]
    fn relic_completion_bonus_increases_defensive_buff_rank() {
        let (ev, mut build) = static_proc_fixture(false);
        build.skills.points.insert(DEFENSIVE_BUFF.to_string(), 1);
        build.gear.items.insert(Slot::Relic, RELIC.to_string());
        let base = vec![0.0; ev.vocab.len()];
        let sheet = gd_model::charsheet::compute_sheet_refs(&base, &ev.sheet_refs);
        let plain = circuit_breakers(&ev, &build, &base, &sheet, None);
        build.gear.relic_bonus = Some(RELIC_COMPLETION.to_string());
        let boosted = circuit_breakers(&ev, &build, &base, &sheet, None);
        assert_eq!(plain[0].payload.absorb_pct, 10.0);
        assert_eq!(boosted[0].payload.absorb_pct, 25.0);
    }

    /// Active defensive buffs take their windows from the stream: the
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
        let landed = incoming_process(&scenario, &defense, 0.0).landed;
        let incoming = incoming_process(&scenario, &defense, 0.0).incoming;
        assert!((landed - 0.9).abs() < 1e-6, "DA roll unchanged by resists");
        assert!(
            (incoming - 0.9 * 5_000.0 * 0.2 * crit_cond).abs() < 1.0,
            "incoming {incoming}, expected {}",
            0.9 * 5_000.0 * 0.2 * crit_cond
        );
        // Dodge avoids the attack entirely.
        let mut dodging = base_defense();
        dodging.dodge_pct = 50.0;
        let landed = incoming_process(&scenario, &dodging, 0.0).landed;
        let incoming = incoming_process(&scenario, &dodging, 0.0).incoming;
        assert!((landed - 0.45).abs() < 1e-6);
        assert!((incoming - 0.9 * 0.5 * 5_000.0 * crit_cond).abs() < 1.0);
        // Block reduces the hit by its expected value.
        let mut blocking = base_defense();
        blocking.block = 2_000.0;
        blocking.block_chance = 100.0;
        let incoming = incoming_process(&scenario, &blocking, 0.0).incoming;
        assert!((incoming - 0.9 * (5_000.0 - 2_000.0) * crit_cond).abs() < 1.0);
    }

    #[test]
    fn block_recovery_uses_the_landed_hit_renewal_rate() {
        let scenario = burst_scenario();
        let mut defense = base_defense();
        defense.block = 2_000.0;
        defense.block_chance = 50.0;
        defense.block_recovery_seconds = 1.0;

        let base = incoming_process(&scenario, &defense, 0.0);
        let (landed, mean, second, incoming) = (base.landed, base.mean, base.second, base.incoming);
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
        let base_incoming = incoming_process(&scenario, &base_defense(), 0.0).incoming;

        let mut no_amount = base_defense();
        no_amount.block_chance = 100.0;
        no_amount.block_recovery_seconds = 1.0;
        let no_amount_incoming = incoming_process(&scenario, &no_amount, 0.0).incoming;
        assert_eq!(no_amount_incoming, base_incoming);

        let mut no_chance = base_defense();
        no_chance.block = 2_000.0;
        no_chance.block_recovery_seconds = 1.0;
        let no_chance_incoming = incoming_process(&scenario, &no_chance, 0.0).incoming;
        assert_eq!(no_chance_incoming, base_incoming);

        let mut immediate = base_defense();
        immediate.block = 2_000.0;
        immediate.block_chance = 100.0;
        let immediate_incoming = incoming_process(&scenario, &immediate, 0.0).incoming;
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

        let base = incoming_process(&scenario, &defense, 0.0);
        let (landed, mean, incoming) = (base.landed, base.mean, base.incoming);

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

    /// Aggregation over synthetic outcomes reuses the modes and the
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
            dot_pressure_per_sec: 0.0,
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

    /// Crowd control is opponent-dependent and
    /// not worth modeling. The survival outcomes of a build carrying every
    /// CC resist must equal the bare build's byte-for-byte (the zero-CC
    /// case is unchanged; CC-carrying builds join it). The defense struct
    /// no longer even carries the fields, so this pins the outcome level.
    #[test]
    fn cc_resists_do_not_alter_any_outcome() {
        let scenario = burst_scenario();
        let bare = base_defense();
        // A maxed-out CC-resist sheet is now indistinguishable from none:
        // PlayerDefense has no fields to receive them (compile-time), and
        // a breaker payload carrying only CC resists is not a breaker
        // (pinned by payload_drops_cc_resists below).
        let plain = evaluate_scenario(
            &scenario,
            &bare,
            SustainInput {
                life_regen: 100.0,
                leech_per_sec: 50.0,
            },
            vec![blast_shield()],
        );
        assert!(plain.sustain_per_sec > 0.0);
        // The descriptive scenario fields remain but never enter the math:
        // mutating them changes nothing.
        let mut cc_heavy = burst_scenario();
        cc_heavy.cc_chance = 1.0;
        cc_heavy.cc_duration = 5.0;
        cc_heavy.cc_kind = CcKind::Stun;
        let heavy = evaluate_scenario(
            &cc_heavy,
            &bare,
            SustainInput {
                life_regen: 100.0,
                leech_per_sec: 50.0,
            },
            vec![blast_shield()],
        );
        assert_eq!(heavy.time_to_death_seconds, plain.time_to_death_seconds);
        assert_eq!(
            heavy.time_to_death_sustain_seconds,
            plain.time_to_death_sustain_seconds
        );
        assert_eq!(heavy.burst_damage_percentile, plain.burst_damage_percentile);
        assert!((plain.sustain_per_sec - 150.0).abs() < 1e-4, "full sustain");
    }

    // ---- DoT pressure ----

    /// Every preset authors a DoT profile: positive DPS implies a positive
    /// application rate, the qualitative calibration ordering holds (trash
    /// lightest, celestial heaviest), and durations are sane.
    #[test]
    fn presets_author_dot_profiles_across_the_calibration_span() {
        let mut totals = Vec::new();
        for name in Scenario::PRESETS {
            let s = Scenario::preset(name).unwrap();
            assert!(s.dot.mean_duration_seconds > 0.0, "{name} duration");
            for t in 0..N_TYPES {
                assert!(
                    s.dot.dps_by_type[t] <= 0.0 || s.dot.applications_per_sec[t] > 0.0,
                    "{name}: type {t} has DPS but no application rate"
                );
            }
            let total = s.dot.total_dps();
            assert!(total > 0.0, "{name} must carry DoT pressure");
            totals.push(total);
        }
        assert!(
            totals[0] < totals[5],
            "trash lightest vs celestial heaviest"
        );
        assert!(
            totals[0] < totals[2] && totals[2] < totals[4] && totals[4] < totals[5],
            "light < moderate < heavy < heaviest calibration span"
        );
        // The authored fields survive the preset round-trip exactly.
        let celestial = Scenario::preset("celestial").unwrap();
        assert_eq!(celestial.dot.dps_by_type[damage::PHYS as usize], 500.0);
        assert_eq!(
            celestial.dot.applications_per_sec[damage::FIRE as usize],
            0.9
        );
    }

    /// TTW falls monotonically as the authored DoT rate scales up; with no
    /// strikes the model reduces to life / dot_pressure exactly.
    #[test]
    fn dot_ticks_reduce_ttw_monotonically() {
        let mut scenario = burst_scenario();
        scenario.dps_by_type = [0.0; N_TYPES]; // strikes off
        scenario.dot.dps_by_type[damage::POISON as usize] = 1_000.0;
        scenario.dot.applications_per_sec[damage::POISON as usize] = 2.0;
        scenario.dot.mean_duration_seconds = 2.0;
        let defense = base_defense();
        let sustain = SustainInput {
            life_regen: 0.0,
            leech_per_sec: 0.0,
        };
        let mut previous = f32::INFINITY;
        for scale in [0.0f32, 0.25, 0.5, 1.0, 2.0] {
            let mut s = scenario.clone();
            for v in s.dot.dps_by_type.iter_mut() {
                *v *= scale;
            }
            let out = evaluate_scenario(&s, &defense, sustain, Vec::new());
            assert!(
                out.time_to_death_seconds < previous,
                "TTW must fall monotonically with DoT rate (scale {scale})"
            );
            previous = out.time_to_death_seconds;
            if scale == 1.0 {
                // No strikes: incoming is exactly the mitigated DoT pressure.
                assert!((out.dot_pressure_per_sec - 1_000.0).abs() < 1e-3);
                assert!(
                    (out.time_to_death_seconds - 10_000.0 / 1_000.0).abs() < 0.01,
                    "life / dot_pressure"
                );
            }
        }
    }

    /// Pipeline position: DoT bypasses dodge/block/absorb entirely
    /// (applications are not strikes) but respects per-type resists and
    /// armor.
    #[test]
    fn dot_bypasses_strike_defense_but_not_resists_and_armor() {
        let mut scenario = burst_scenario();
        scenario.dps_by_type = [0.0; N_TYPES];
        scenario.dot.dps_by_type[damage::POISON as usize] = 400.0;
        scenario.dot.dps_by_type[damage::PHYS as usize] = 600.0;
        scenario.dot.applications_per_sec[damage::POISON as usize] = 2.0;
        scenario.dot.applications_per_sec[damage::PHYS as usize] = 1.0;
        let bare = base_defense();
        let pressure_bare = incoming_process(&scenario, &bare, 0.0).dot_pressure;
        assert!((pressure_bare - 1_000.0).abs() < 1e-3);

        // 100% dodge + guaranteed block + full absorb: DoT unchanged.
        let mut strike_proof = base_defense();
        strike_proof.dodge_pct = 100.0;
        strike_proof.block = 9_999.0;
        strike_proof.block_chance = 100.0;
        strike_proof.damage_absorbed = 9_999.0;
        strike_proof.damage_absorbed_pct = 100.0;
        let pressure_proof = incoming_process(&scenario, &strike_proof, 0.0).dot_pressure;
        assert_eq!(pressure_proof, pressure_bare, "DoT ignores strike defense");

        // A capped 50% poison resist halves only that type.
        let mut resisty = base_defense();
        resisty.resists[damage::POISON as usize] = 200.0; // capped at 80? no: max is 80
        resisty.max_resists[damage::POISON as usize] = 50.0;
        resisty.max_resists[damage::PHYS as usize] = 80.0;
        let p = incoming_process(&scenario, &resisty, 0.0);
        assert!((p.dot_pressure - 800.0).abs() < 1e-3, "poison halved");

        // Armor shaves the physical share (positive absorption factor).
        let mut armored = base_defense();
        armored.armor = 2_000.0;
        armored.absorption = 50.0;
        let p = incoming_process(&scenario, &armored, 0.0);
        assert!(
            p.dot_pressure < pressure_bare && p.dot_pressure > 500.0,
            "physical DoT share reduced by armor: {}",
            p.dot_pressure
        );
        // Armor never touches the elemental share.
        let mut elemental_only = scenario.clone();
        elemental_only.dot.dps_by_type[damage::PHYS as usize] = 0.0;
        let p_bare = incoming_process(&elemental_only, &bare, 0.0).dot_pressure;
        let p_arm = incoming_process(&elemental_only, &armored, 0.0).dot_pressure;
        assert_eq!(p_arm, p_bare, "armor must not reduce elemental DoT");

        // Breaker resists reach the DoT stream through the payload path:
        // applying a +50 poison-resist payload halves the poison share too.
        let payload = CbPayload {
            resists: {
                let mut r = [0.0; N_TYPES];
                r[damage::POISON as usize] = 50.0;
                r
            },
            ..CbPayload::default()
        };
        let mut defended = base_defense();
        apply_payload(&mut defended, &payload);
        let p = incoming_process(&scenario, &defended, 0.0);
        assert!((p.dot_pressure - 800.0).abs() < 1e-3);
    }

    /// The burst window includes DoT variance where the profile says so:
    /// rare-and-large applications produce a higher percentile than the
    /// same mean spread over frequent small ones, and any DoT lifts the
    /// window above the strike-only baseline.
    #[test]
    fn burst_window_includes_dot_variance() {
        let mut scenario = burst_scenario(); // 4,505 DPS strikes
        scenario.burst_window_seconds = 6.0;
        let defense = base_defense();
        let base_out = evaluate_scenario(
            &scenario,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );

        let mut smooth = scenario.clone();
        smooth.dot.dps_by_type[damage::FIRE as usize] = 900.0;
        smooth.dot.applications_per_sec[damage::FIRE as usize] = 90.0; // tiny frequent ticks
        smooth.dot.mean_duration_seconds = 1.0;

        let mut spiky = scenario.clone();
        spiky.dot.dps_by_type[damage::FIRE as usize] = 900.0;
        spiky.dot.applications_per_sec[damage::FIRE as usize] = 0.09; // same mean, huge rare applications
        spiky.dot.mean_duration_seconds = 1.0;

        let smooth_out = evaluate_scenario(
            &smooth,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );
        let spiky_out = evaluate_scenario(
            &spiky,
            &defense,
            SustainInput {
                life_regen: 0.0,
                leech_per_sec: 0.0,
            },
            Vec::new(),
        );

        assert!(base_out.burst_damage_percentile < smooth_out.burst_damage_percentile);
        assert!(
            smooth_out.burst_damage_percentile < spiky_out.burst_damage_percentile,
            "rare-large applications must widen the percentile window"
        );
        // The reported pressure matches the authored mean (no mitigation).
        assert!((spiky_out.dot_pressure_per_sec - 900.0).abs() < 1e-3);
    }

    /// The preset CC-kind assignments survive as descriptive metadata
    /// (their only consumer is the report).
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

    /// CC-resist stats no longer extract into breaker payloads: a payload
    /// of only CC resists is not a breaker,
    /// and the fields stay parsed/classified in gd-model only.
    #[test]
    fn payload_drops_cc_resists() {
        let mut vocab = gd_model::vocab::StatVocab::new();
        for name in [
            "defensiveCrowdControl",
            "defensiveCrowdControlMaxResist",
            "defensiveStun",
            "defensiveFreeze",
            "characterDodgePercent",
        ] {
            vocab.intern(name);
        }
        let refs = cb_refs(&vocab);
        let stats = vec![
            (vocab.get("defensiveCrowdControl").unwrap(), 15.0),
            (vocab.get("defensiveStun").unwrap(), 45.0),
            (vocab.get("defensiveCrowdControlMaxResist").unwrap(), 80.0),
        ];
        let p = cb_payload(&refs, &stats);
        assert_eq!(p.da, 0.0);
        assert!(!payload_has_defense(&p), "CC-only payload is not a breaker");
        // A real defensive stat alongside CC resists still counts.
        let stats = vec![
            (vocab.get("defensiveStun").unwrap(), 45.0),
            (vocab.get("characterDodgePercent").unwrap(), 3.0),
        ];
        let p = cb_payload(&refs, &stats);
        assert_eq!(p.dodge_pct, 3.0);
        assert!(payload_has_defense(&p));
    }

    /// Gear retaliation slow-attack-speed riders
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

    /// Energy absorption NEVER mitigates: `TakeAttack` converts the attack
    /// magnitude into `AddManaSlow` income while
    /// `ApplyDamage -> SubtractLife` never reads it. The
    /// incoming process is unchanged by any absorption value.
    #[test]
    fn energy_absorption_does_not_mitigate() {
        let scenario = burst_scenario();
        let defense = base_defense();
        let mean0 = incoming_process(&scenario, &defense, 0.0).mean;
        let incoming0 = incoming_process(&scenario, &defense, 0.0).incoming;

        let mut absorbing = base_defense();
        absorbing.energy_absorption_pct = 25.0;
        let mean1 = incoming_process(&scenario, &absorbing, 0.0).mean;
        let incoming1 = incoming_process(&scenario, &absorbing, 0.0).incoming;
        assert_eq!(mean1, mean0, "no mitigation from absorption");
        assert_eq!(incoming1, incoming0);

        // Stacked with damage absorption: only the real absorb applies.
        let mut both = absorbing;
        both.damage_absorbed_pct = 50.0;
        let mean2 = incoming_process(&scenario, &both, 0.0).mean;
        assert!((mean2 - mean0 * 0.5).abs() < 1e-5);
    }

    /// No engine clamp at 100 exists for absorption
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

        //...and a breaker payload sums on top without clamping.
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
        let mean_plain = incoming_process(&scenario, &defense_plain, 0.0).mean;
        let incoming_plain = incoming_process(&scenario, &defense_plain, 0.0).incoming;
        let mean_soaked = incoming_process(&scenario, &defense, 0.0).mean;
        let incoming_soaked = incoming_process(&scenario, &defense, 0.0).incoming;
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
}
