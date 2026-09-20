//! Rotation scheduler + rotation-aware proc/devotion binding.
//!
//! The scheduler simulates a player following a priority list of the
//! build's active skills and produces the sustained DPS the rotation
//! actually achieves, replacing the isolated per-skill rate model when
//! rotation mode is enabled.
//!
//! # Determinism and exactness
//!
//! The simulation is a deterministic event simulation (never Monte Carlo):
//! a discrete event queue processed in strict time order — every event
//! (a skill's `ready_at`, the actor's busy window, buff expiry, movement
//! pause boundaries, the window end) is a tick of the simulation. All times
//! are exact floats; no tick quantization is introduced, so a fixture's
//! hand-computed expectation matches the simulation exactly.
//!
//! # Cooldown-reset passives
//!
//! The static path resolves cooldown-reset passives at their expectation:
//! each cast of a reset skill schedules the next cast at the expected
//! interval `q·a + (1-q)·max(C, a)` from cast initiation (a = cast/
//! animation time, C = post-CDR cooldown, q = per-cast reset chance capped
//! at 0.95, all data-derived per skill). That closed form remains the
//! static-path default and the reference value.
//!
//! The rotation scheduler instead simulates: after every cast of a
//! reset-bound single-charge skill it rolls `q` against the seeded
//! `SplitMix64` stream ([`RotationConfig::rng_seed`] — same seed, same
//! schedule bytes), and a success restarts the cooldown from zero (the
//! next gate is the animation alone). Charge pools bypass resets exactly
//! like the static path. The report carries one row per reset-bound skill
//! with the achieved mean interval next to the closed-form expectation,
//! so material divergence is visible; over many seeds the simulated mean
//! converges to the closed form (pinned by test).
//!
//! # Energy ( contract)
//!
//! Two selectable accounting modes ([`EnergyModel`]):
//!
//! * **Per-cast** (default): every press spends its cost from the live
//!   pool; regeneration accrues continuously and clamps at the cap; a
//!   press fires only when the pool covers its cost, so the stream
//!   stutters while dry instead of running on average cost. Channels
//!   drain per held second and die at the exact empty instant. Select
//!   this mode whenever burst windows or dry-out matter — i.e. any build
//!   whose stream-average cost exceeds regeneration.
//! * **Average rate**: the legacy integral model. The finished
//!   stream's average rate `Σ casts_i × cost_i / window` (plus channel
//!   drain) feeds one linear pool `clamp(available + (regen − cost/sec)·t)`;
//!   the dry-out is its exact zero crossing, which equals
//!   `burst_seconds` verdict on the same stream, and casts continue past
//!   it (the marker stays diagnostic). This mode reproduces earlier
//!   schedules byte-for-byte; select it when comparing against old
//!   results or when the verdict agreement is the contract under test.
//!
//! In both modes the reported `energy_cost_per_sec` is the achieved spend
//! over the window, which is what the energy constraint layer
//! (`quality::BuildConstraints::evaluate`) consumes, so the trace and the
//! verdicts stay consistent by construction.
//!
//! # Movement interruption
//!
//! A configurable uptime loss `u` (default 0) interleaves movement pauses
//! of `movement_pause_seconds` (default 1 s) every `u⁻¹` seconds. No cast
//! starts during a pause; an ongoing channel is interrupted at the pause
//! boundary (its hold time stops there).
//!
//! # Max button rate (button-rate constraint, derived locally)
//!
//! `max_actions_per_minute` enforces a minimum interval of `60/MAPM`
//! seconds between cast starts (a channel counts one press per hold). When
//! a press is rate-limited the scan defers to the earliest allowed press
//! time and re-runs the priority scan then (a higher-priority skill
//! becoming ready in the gap may preempt).
//!
//! # Rotation-aware proc binding (7C)
//!
//! Every allocated devotion proc star (`*_skill.dbr`, parsed by
//! `devotions::build_devotion_db` into `DevotionDb::procs`) is bound to the
//! rotation skill maximizing its expected trigger rate on the action
//! stream: on-attack procs trigger per attack, on-crit per crit
//! (`rate × crit_chance` of the bound skill), on-any-hit per hit
//! (`rate × expected targets of the bound skill's cast`). With a proc
//! internal cooldown c the expected trigger rate is the renewal rate
//! `pλ/(1 + pλc)`; the §8.1 uptime formulas — refreshable
//!   `1 - e^(-pλd)` and cooldown `min(1, d/(c + 1/(pλ)))` — are evaluated on
//!   those stream values. Damage procs contribute
//!   `trigger_rate × per-trigger damage` (computed with the evaluator's own
//!   hit pipeline); buff procs report their uptime (their conditional
//!   payload never folds into the sheet — `fold_devotions` skips
//!   `*_skill.dbr` stars exactly for this reason). Every binding decision
//!   carries its ledger: all candidate skills and their trigger rates.

use std::collections::HashMap;

use gd_evaluator::build::{BuildResult, DpsContext, Evaluator, LeechRateSource, SkillInputs};
use gd_evaluator::procstream::{proc_dot_dps, proc_payload};
use gd_model::build_spec::Build;
use gd_model::charsheet::CharConfig;
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::devotions::SplitMix64;
use gd_model::execution::{ExecutionProfile, StartingState};
use gd_model::leech::{LeechDamageKind, LeechReport};
use gd_model::procs::ProcTrigger;
use gd_model::rotation_report::{
    Action, ActionKind, EnergySample, FillerStreamReport, PetUptimeRow, ProcBinding,
    RotationReport, SkillDpsTerm,
};
use gd_model::skills::{self, Skill};
use gd_model::vocab::SparseStat;

/// The action-log record path of a default-attack filler swing (the plain
/// default attack).
const FILLER_PATH: &str = "records/skills/default/defaultwpbasicattack.dbr";

/// The ledger/binding label of the filler stream.
const FILLER_LABEL: &str = "default-attack filler";

const COMBO_CHARGE_TIME: f64 = 0.35;
const COMBO_CHARGE_TIME_RANGED: f64 = 0.25;

/// Energy accounting mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnergyModel {
    /// Per-cast instant charges: every press spends its cost from the live
    /// pool, regeneration accrues continuously (clamped at the pool cap),
    /// and the stream stutters while a press is unaffordable. Channels
    /// drain per held second and die at the exact instant the pool empties.
    /// This models burst windows and dry-out faithfully; it is the default.
    #[default]
    PerCast,
    /// Stream-average charging: the integral contract. The finished
    /// stream's average cost/sec feeds one linear pool, casts continue past
    /// dry-out (the marker stays diagnostic), and the scheduler dry-out
    /// equals the `burst_seconds` verdict on the same stream. Reproduces
    /// earlier schedules byte-for-byte; select it when comparing
    /// against old results or when the verdict agreement is the contract
    /// under test.
    AverageRate,
}

/// Rotation scheduler configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationConfig {
    /// Length of the simulated engagement in seconds.
    pub duration_seconds: f64,
    /// Player-defined maximum button presses per minute; `None` is
    /// unlimited. A press is a cast start (channels count once per hold).
    pub max_actions_per_minute: Option<f32>,
    /// Fraction of the timeline the player spends moving instead of
    /// casting (0..1; 0 = no movement interruption).
    pub movement_uptime_loss: f32,
    /// Length of one movement pause in seconds (used when the uptime loss
    /// is nonzero).
    pub movement_pause_seconds: f32,
    /// Explicit priority list (skill record paths, highest priority first).
    /// Empty = auto-generate: the main skill first, then the remaining
    /// castable actives ordered by their isolated DPS against a reference
    /// profile.
    pub priority: Vec<String>,
    /// Typed execution conditions. `None` keeps the legacy fields active.
    /// New callers should use [`RotationConfig::for_profile`].
    pub execution_profile: Option<ExecutionProfile>,
    /// Energy accounting mode. Defaults to per-cast instant
    /// charges; see [`EnergyModel`] for when each mode applies.
    pub energy_model: EnergyModel,
    /// Seed for the scheduler's stochastic rolls (per-cast
    /// cooldown-reset chances). The engine's `SplitMix64` stream; the same
    /// seed reproduces the same schedule bytes on the same build, and any
    /// seed converges to the closed-form reset expectation over a long
    /// enough window.
    pub rng_seed: u64,
    /// Default-attack filler stream: weave weapon attacks
    /// (the default attack rolling the weapon-pool chances) through the
    /// idle windows of the main action stream. Default on; `false`
    /// reproduces the pre-filler schedules byte-for-byte.
    pub use_filler: bool,
}

impl Default for RotationConfig {
    fn default() -> Self {
        Self {
            duration_seconds: 30.0,
            max_actions_per_minute: None,
            movement_uptime_loss: 0.0,
            movement_pause_seconds: 1.0,
            priority: Vec::new(),
            execution_profile: None,
            energy_model: EnergyModel::PerCast,
            rng_seed: 0x9E37_79B9_7F4A_7C15,
            use_filler: true,
        }
    }
}

impl RotationConfig {
    /// Sanity-validate the configuration (returns a readable problem,
    /// `None` when the config is usable).
    pub fn validate(&self) -> Option<String> {
        if let Some(profile) = &self.execution_profile {
            return profile.validate().err();
        }
        if self.duration_seconds <= 0.0 {
            return Some("duration_seconds must be positive".into());
        }
        if !(0.0..1.0).contains(&self.movement_uptime_loss) {
            return Some("movement_uptime_loss must be in [0, 1)".into());
        }
        if self.movement_uptime_loss > 0.0 && self.movement_pause_seconds <= 0.0 {
            return Some(
                "movement_pause_seconds must be positive when movement_uptime_loss > 0".into(),
            );
        }
        if self
            .max_actions_per_minute
            .is_some_and(|m| !m.is_finite() || m <= 0.0)
        {
            return Some("max_actions_per_minute must be a positive finite number".into());
        }
        None
    }

    /// Construct a rotation configuration from one typed execution profile.
    pub fn for_profile(profile: ExecutionProfile) -> Self {
        Self {
            duration_seconds: profile.duration_seconds,
            max_actions_per_minute: profile.max_apm,
            movement_uptime_loss: profile.movement_loss,
            movement_pause_seconds: 1.0,
            priority: Vec::new(),
            execution_profile: Some(profile),
            energy_model: EnergyModel::PerCast,
            rng_seed: 0x9E37_79B9_7F4A_7C15,
            use_filler: true,
        }
    }

    /// Return the typed profile used by the scheduler.
    pub fn effective_execution_profile(&self) -> ExecutionProfile {
        let Some(mut profile) = self.execution_profile.clone() else {
            return ExecutionProfile {
                duration_seconds: self.duration_seconds,
                movement_loss: self.movement_uptime_loss,
                max_apm: self.max_actions_per_minute,
                ready_delay_seconds: 0.0,
                cooldown_utilization: 1.0,
                starting_state: StartingState::Fresh,
                isolated_main_skill: false,
            };
        };
        // Legacy callers and CLI flags still write the old fields. Apply a
        // changed legacy value as an explicit compatibility override.
        if self.duration_seconds != profile.duration_seconds {
            profile.duration_seconds = self.duration_seconds;
        }
        if self.movement_uptime_loss != profile.movement_loss {
            profile.movement_loss = self.movement_uptime_loss;
        }
        if self.max_actions_per_minute != profile.max_apm {
            profile.max_apm = self.max_actions_per_minute;
        }
        profile
    }
}

/// Owned per-skill damage-pipeline inputs: `collect_skill_inputs` returns
/// borrowed references, but the rotation keeps them past the skill loop.
/// `borrow` rebuilds a `SkillInputs` over the owned data.
struct OwnedInputs {
    level: u8,
    main_skill_stats: Vec<SparseStat>,
    stats: Vec<SparseStat>,
    terms: [f32; N_TYPES],
    bonus: [f32; N_TYPES],
    skill_conversions: Vec<(u8, u8, f32)>,
    leech_sources: Vec<LeechRateSource>,
    dot_sources: Vec<(String, Vec<SparseStat>)>,
    itemmod_flat_min: [f32; N_TYPES],
    itemmod_flat_max: [f32; N_TYPES],
    itemmod_flat_single: [f32; N_TYPES],
    mod_flat_min: [f32; N_TYPES],
    mod_flat_max: [f32; N_TYPES],
    mod_flat_single: [f32; N_TYPES],
    flat_min: [f32; N_TYPES],
    flat_max: [f32; N_TYPES],
    flat_single: [f32; N_TYPES],
}

impl OwnedInputs {
    fn from(inputs: &SkillInputs<'_>) -> Self {
        Self {
            level: inputs.level,
            main_skill_stats: inputs.main_skill_stats.to_vec(),
            stats: inputs.stats.clone(),
            terms: inputs.terms,
            bonus: inputs.bonus,
            skill_conversions: inputs.skill_conversions.clone(),
            leech_sources: inputs.leech_sources.clone(),
            dot_sources: inputs.dot_sources.clone(),
            itemmod_flat_min: inputs.itemmod_flat_min,
            itemmod_flat_max: inputs.itemmod_flat_max,
            itemmod_flat_single: inputs.itemmod_flat_single,
            mod_flat_min: inputs.mod_flat_min,
            mod_flat_max: inputs.mod_flat_max,
            mod_flat_single: inputs.mod_flat_single,
            flat_min: inputs.flat_min,
            flat_max: inputs.flat_max,
            flat_single: inputs.flat_single,
        }
    }

    fn borrow<'a>(&'a self) -> SkillInputs<'a> {
        SkillInputs {
            level: self.level,
            main_skill_stats: &self.main_skill_stats,
            stats: self.stats.clone(),
            terms: self.terms,
            bonus: self.bonus,
            skill_conversions: self.skill_conversions.clone(),
            item_modifiers: Vec::new(),
            leech_sources: self.leech_sources.clone(),
            dot_sources: self.dot_sources.clone(),
            itemmod_flat_min: self.itemmod_flat_min,
            itemmod_flat_max: self.itemmod_flat_max,
            itemmod_flat_single: self.itemmod_flat_single,
            mod_flat_min: self.mod_flat_min,
            mod_flat_max: self.mod_flat_max,
            mod_flat_single: self.mod_flat_single,
            flat_min: self.flat_min,
            flat_max: self.flat_max,
            flat_single: self.flat_single,
        }
    }
}

/// A skill as the scheduler knows it: everything the stream needs plus the
/// owned damage-pipeline inputs.
struct SimSkill {
    path: String,
    skill: Skill,
    /// Cast/animation time in seconds (a), cast-speed scaled; for weapon
    /// skills the per-attack interval.
    cast_time: f64,
    /// Interval from cast initiation to the next cast of this skill:
    /// `q·a + (1-q)·max(C, a)` when a reset applies, else `max(C, a)`.
    interval: f64,
    /// Maximum stored charges: 1 (engine default) + authored
    /// `cooldownCharges` values in the skill's stat pool and its
    /// `skillDependancy` contributors.
    max_charges: u32,
    /// Time for one spent charge to recharge (`cooldownChargeRechargeTime`,
    /// default: the cooldown).
    recharge: f64,
    /// Isolated long-run opportunity interval, including charge pooling.
    /// This is used only by sub-perfect utilization profiles.
    mechanical_interval: f64,
    /// Per-use energy cost ( per-use cost, reductions applied); for
    /// channeled skills the per-second drain.
    energy_cost: f64,
    /// Buff window length (seconds) — the skill is re-pressed when the
    /// window expires; 0 for non-buff skills.
    buff_duration: f64,
    /// Channeled skill: the actor is occupied for the whole hold, damage
    /// accrues per held second, energy drains per second.
    channel: bool,
    /// Simulated per-cast cooldown-reset chance: nonzero only
    /// for single-charge skills with a real gate (cooldown or animation);
    /// charge pools bypass resets exactly like the static path. The
    /// scheduler rolls each cast against this chance instead of charging
    /// the closed-form expectation interval.
    reset_q: f64,
    /// The closed-form expected interval `q·a + (1−q)·max(C,a)` (the
    /// static-path default); reported next to the simulated achieved mean
    /// so divergences are visible.
    expected_interval: f64,
    /// Isolated DPS (against a reference profile) used by auto-priority.
    isolated_dps: f32,
    inputs: OwnedInputs,
    /// Non-zero for a weapon-pool skill that adds combo stacks.
    combo_generator_cap: u32,
    /// Shared-pool expiry duration for this generator.
    combo_duration: f64,
    /// Delay before this generator can add its next stack.
    combo_gate_delay: Option<f64>,
}

/// The default-attack filler plan: target-
/// independent. Every idle window of the schedule weaves weapon attacks
/// at `interval`; each swing rolls the weapon-pool `mix` rows (granted
/// WPS chances included, basic attack filling the remainder).
#[derive(Clone)]
struct FillerPlan {
    /// Per-attack interval in seconds (`Evaluator::default_attack_interval`).
    interval: f64,
    /// The mix rows one swing rolls through.
    mix: Vec<gd_evaluator::build::AttackMixRow>,
}

/// Simulator state for one skill.
struct SimState {
    path: String,
    /// Earliest time the skill can start casting (cooldown + charge gate).
    ready_at: f64,
    /// Recharge-completion times of spent charges.
    spent_charges: Vec<f64>,
    /// Buff window expiry; a buff skill is not wanted before this.
    buff_until: f64,
    /// Whether the buff is currently active (its next press refreshes it).
    buff_active: bool,
    /// Next utilization opportunity. The default profile leaves this at the
    /// legacy ready gate so utilization 1.0 is byte-for-byte equivalent.
    opportunity_ready_at: f64,
    /// Casts completed in the window (channeled: holds).
    casts: u64,
    /// Channeled hold seconds accumulated.
    hold_seconds: f64,
}

/// Update the shared combo pool for one scheduled cast.
#[allow(clippy::too_many_arguments)]
fn apply_combo_event(
    stacks: &mut u32,
    expires_at: &mut f64,
    gate_ready_at: &mut f64,
    pool_cap: u32,
    generator_cap: u32,
    generator_duration: f64,
    generator_gate_delay: Option<f64>,
    at: f64,
) -> bool {
    if *stacks > 0 && at >= *expires_at {
        *stacks = 0;
    }
    let Some(gate_delay) = generator_gate_delay else {
        return false;
    };
    if generator_cap == 0 || at + 1e-9 < *gate_ready_at {
        return false;
    }
    if pool_cap == 0 {
        return false;
    }
    *stacks = (*stacks + 1).min(pool_cap.min(generator_cap));
    *expires_at = at + generator_duration;
    *gate_ready_at = at + gate_delay;
    true
}

/// The simulation's output.
struct Simulation {
    states: Vec<SimState>,
    actions: Vec<Action>,
    trace: Vec<EnergySample>,
    dry_out: Option<f64>,
    /// Sustained cost per second over the window.
    cost_per_sec: f64,
    window: f64,
    /// The woven filler: `(interval, executed swings)`.
    filler: Option<(f64, u64)>,
}

/// The deterministic event simulator. The actor is a single resource; the
/// event queue is implicit — at every step the next relevant time is the
/// minimum of the actor's busy-until, every skill's ready/charge/buff
/// event, the movement pause boundaries, and the window end.
struct Simulator<'a> {
    skills: &'a [SimSkill],
    toggles: Vec<String>,
    cfg: &'a RotationConfig,
    profile: ExecutionProfile,
    states: Vec<SimState>,
    actor_busy_until: f64,
    channeling: Option<usize>,
    channel_start: f64,
    actions: Vec<Action>,
    /// The default-attack filler plan: `Some` when idle-window
    /// weapon attacks are enabled and the build carries a non-weapon-pool
    /// main skill.
    filler: Option<FillerPlan>,
    /// Filler swings executed so far.
    filler_attacks: u64,
    /// Per-cast mode: the live energy pool. `pool` is the
    /// exact level at `pool_t`; between events it evolves analytically
    /// (`pool_at`), so no queue event is needed for regeneration or for
    /// the cap clamp.
    pool_cap: f64,
    pool: f64,
    pool_t: f64,
    first_dry_out: Option<f64>,
    /// Pool snapshot per action (aligned with `actions`); only meaningful
    /// in per-cast mode.
    action_pools: Vec<f64>,
    /// Seeded value source for the stochastic reset rolls. Same seed, same
    /// schedule bytes.
    rng: SplitMix64,
    last_press: f64,
    window: f64,
    available: f64,
    regen: f64,
    /// Shared per-character combo-charge state.
    combo_stacks: u32,
    combo_cap: u32,
    combo_expires_at: f64,
    combo_gate_ready_at: f64,
}

impl<'a> Simulator<'a> {
    fn new(
        skills: &'a [SimSkill],
        toggles: Vec<String>,
        cfg: &'a RotationConfig,
        max_energy: f32,
        reserved: f32,
        regen: f32,
        filler: Option<FillerPlan>,
    ) -> Self {
        let profile = cfg.effective_execution_profile();
        let states = skills
            .iter()
            .map(|ss| SimState {
                path: ss.path.clone(),
                ready_at: profile.ready_delay_seconds as f64,
                spent_charges: Vec::new(),
                buff_until: 0.0,
                buff_active: false,
                opportunity_ready_at: profile.ready_delay_seconds as f64,
                casts: 0,
                hold_seconds: 0.0,
            })
            .collect();
        let available = (max_energy.max(0.0) - reserved.max(0.0)).max(0.0) as f64;
        Self {
            skills,
            toggles,
            cfg,
            profile: profile.clone(),
            states,
            actor_busy_until: 0.0,
            channeling: None,
            channel_start: 0.0,
            actions: Vec::new(),
            filler,
            filler_attacks: 0,
            pool_cap: available,
            pool: available,
            pool_t: 0.0,
            first_dry_out: None,
            action_pools: Vec::new(),
            rng: SplitMix64::new(cfg.rng_seed),
            last_press: f64::NEG_INFINITY,
            window: profile.duration_seconds,
            available,
            regen: regen.max(0.0) as f64,
            combo_stacks: 0,
            combo_cap: {
                let mut caps = skills
                    .iter()
                    .filter_map(|s| (s.combo_generator_cap > 0).then_some(s.combo_generator_cap));
                let first = caps.next().unwrap_or(0);
                if caps.all(|cap| cap == first) {
                    first
                } else {
                    0
                }
            },
            combo_expires_at: 0.0,
            combo_gate_ready_at: 0.0,
        }
    }

    /// Whether the per-cast energy pass is active.
    fn per_cast_energy(&self) -> bool {
        self.cfg.energy_model == EnergyModel::PerCast
    }

    /// The exact pool level at `t` (>= the tracked `pool_t`):
    /// regeneration integrates continuously and clamps analytically at
    /// the cap, so no queue event is needed between consumptions.
    fn pool_at(&self, t: f64) -> f64 {
        debug_assert!(t >= self.pool_t - 1e-9);
        (self.pool + self.regen * (t - self.pool_t)).min(self.pool_cap)
    }

    /// Advance the tracked pool state to `t` without consumption.
    fn advance_pool(&mut self, t: f64) {
        self.pool = self.pool_at(t);
        self.pool_t = t;
    }

    /// Spend `amount` instantaneously at `t` (a press). A lump spend that
    /// crosses zero does so exactly at the press, which is the recorded
    /// dry-out instant.
    fn spend(&mut self, t: f64, amount: f64) {
        let p = self.pool_at(t) - amount;
        self.pool = p.max(0.0);
        self.pool_t = t;
        if p <= 0.0 && self.first_dry_out.is_none() {
            self.first_dry_out = Some(t);
        }
    }

    /// Integrate one channel's continuous drain over `[from, to]` and
    /// return the exact dry-out instant when the drain empties the pool
    /// before `to`. The pool evolves as `min(cap, p0 + regen·τ) − drain·τ`;
    /// both segments have closed-form crossings.
    fn integrate_drain(&mut self, from: f64, to: f64, drain: f64) -> Option<f64> {
        let delta = to - from;
        if delta <= 0.0 || drain <= 0.0 {
            self.advance_pool(to.max(from));
            return None;
        }
        let net = self.regen - drain;
        if net >= 0.0 {
            // Regeneration covers the drain: the pool never empties (it
            // may rise to the cap).
            self.advance_pool(to);
            return None;
        }
        // Time at which regeneration alone would reach the cap (`from`
        // when already capped, infinity without regeneration).
        let cap_time = if self.regen > 0.0 {
            if self.pool < self.pool_cap {
                from + (self.pool_cap - self.pool) / self.regen
            } else {
                from
            }
        } else {
            f64::INFINITY
        };
        let seg1_end = cap_time.min(to);
        let seg1_len = (seg1_end - from).max(0.0);
        let p_seg1_end = self.pool + net * seg1_len;
        if p_seg1_end <= 0.0 {
            // The pool empties before the cap is ever reached.
            let dry = from + self.pool / -net;
            debug_assert!(dry <= seg1_end + 1e-9);
            self.pool = 0.0;
            self.pool_t = dry;
            return Some(dry);
        }
        if seg1_end >= to {
            self.pool = p_seg1_end;
            self.pool_t = to;
            return None;
        }
        // Past the cap only the drain moves the pool.
        let p_at_cap = self.pool_cap - drain * (cap_time - from);
        debug_assert!(p_at_cap > 0.0);
        let dry = cap_time + p_at_cap / drain;
        if dry <= to {
            self.pool = 0.0;
            self.pool_t = dry;
            return Some(dry);
        }
        self.pool = p_at_cap - drain * (to - cap_time);
        self.pool_t = to;
        None
    }

    /// Push an action and record the pool snapshot aligned with it.
    fn push_action(&mut self, action: Action) {
        let snapshot = if self.per_cast_energy() {
            self.pool_at(action.t)
        } else {
            0.0
        };
        self.action_pools.push(snapshot);
        self.actions.push(action);
    }

    fn run(mut self) -> Simulation {
        let toggles = self.toggles.clone();
        for toggle in &toggles {
            self.push_action(Action {
                t: 0.0,
                skill: Some(toggle.clone()),
                kind: ActionKind::Toggle,
            });
        }
        let mut t = 0.0f64;
        let movement_len = if self.cfg.execution_profile.is_some() {
            1.0
        } else {
            self.cfg.movement_pause_seconds as f64
        };
        let mut movement_next: f64 = if self.profile.movement_loss > 0.0 {
            movement_len / self.profile.movement_loss as f64
        } else {
            f64::INFINITY
        };
        loop {
            if t >= self.window {
                break;
            }
            if t >= movement_next - movement_len && t < movement_next {
                // Inside a movement pause: no casts start; channels are
                // interrupted at the pause boundary.
                if self
                    .actions
                    .last()
                    .is_none_or(|a| a.kind != ActionKind::MovementPause)
                {
                    self.push_action(Action {
                        t,
                        skill: None,
                        kind: ActionKind::MovementPause,
                    });
                }
                t = movement_next;
                if let Some(ch) = self.channeling {
                    self.end_channel(ch, t);
                }
                movement_next += movement_len / self.profile.movement_loss as f64;
                continue;
            }
            if let Some(ch) = self.channeling {
                // The channel holds until a higher-priority skill becomes
                // ready (or a movement pause / the window end). Per-cast
                // energy: it also dies at the exact instant its continuous
                // drain empties the pool.
                let release = self.channel_release_time(ch);
                if release < self.window {
                    self.end_channel(ch, release);
                    t = release;
                } else {
                    self.end_channel(ch, self.window);
                    t = self.window;
                }
                continue;
            }
            if t < self.actor_busy_until {
                t = self.actor_busy_until;
                continue;
            }
            // The actor is free: run the priority scan.
            match self.scan(t) {
                ScanResult::Cast(si, start) => {
                    self.cast(si, start);
                    t = start;
                }
                ScanResult::Idle(next) => {
                    // Weave default-attack filler swings through
                    // the idle window. An attack is scheduled only when it
                    // fully fits before the next event (and before a
                    // movement pause), so no skill press is ever delayed.
                    let pause_start = self.pause_start_at(t, movement_next, movement_len);
                    self.weave_filler(&mut t, next, pause_start);
                    t = next;
                }
                ScanResult::Deferred(next) => {
                    // An APM-throttled wait is idle time too —
                    // the player attacks while the button rhythm catches
                    // up. Same fit rule: never delay the deferred press.
                    let pause_start = self.pause_start_at(t, movement_next, movement_len);
                    self.weave_filler(&mut t, next, pause_start);
                    t = next;
                }
            }
        }
        // Close any ongoing channel at the window end.
        if let Some(ch) = self.channeling {
            self.end_channel(ch, self.window);
        }
        let (dry_out, trace) = if self.per_cast_energy() {
            // The live pool already produced the schedule; the
            // dry-out is the first exact zero crossing it recorded.
            let dry_out = self.first_dry_out;
            if let Some(crossing) = dry_out {
                let pos = self
                    .actions
                    .iter()
                    .position(|a| a.t > crossing)
                    .unwrap_or(self.actions.len());
                self.actions.insert(
                    pos,
                    Action {
                        t: crossing,
                        skill: None,
                        kind: ActionKind::DryOut,
                    },
                );
                self.action_pools.insert(pos, 0.0);
            }
            let cost_per_sec = self.achieved_cost_per_sec();
            let trace = self
                .actions
                .iter()
                .zip(self.action_pools.drain(..))
                .map(|(a, pool)| EnergySample {
                    t: a.t,
                    pool,
                    cost_per_sec,
                })
                .collect();
            (dry_out, trace)
        } else {
            // The energy model, evaluated on the finished stream: the
            // cost is charged at the stream's average rate, so the pool is
            // the line `clamp(available + (regen - cost/sec) t)` and the
            // dry-out is its exact zero crossing — the burst_seconds
            // verdict.
            let cost_per_sec = self.achieved_cost_per_sec();
            let dry_out = if cost_per_sec > self.regen {
                let crossing = self.available / (cost_per_sec - self.regen);
                let pos = self
                    .actions
                    .iter()
                    .position(|a| a.t > crossing)
                    .unwrap_or(self.actions.len());
                self.actions.insert(
                    pos,
                    Action {
                        t: crossing,
                        skill: None,
                        kind: ActionKind::DryOut,
                    },
                );
                self.action_pools.insert(pos, 0.0);
                Some(crossing)
            } else {
                None
            };
            let trace = self
                .actions
                .iter()
                .zip(self.action_pools.drain(..))
                .map(|(a, _)| EnergySample {
                    t: a.t,
                    pool: (self.available + (self.regen - cost_per_sec) * a.t).max(0.0),
                    cost_per_sec,
                })
                .collect();
            (dry_out, trace)
        };
        let cost_per_sec = self.achieved_cost_per_sec();
        Simulation {
            states: self.states,
            actions: self.actions,
            trace,
            dry_out,
            cost_per_sec,
            window: self.window,
            filler: self
                .filler
                .as_ref()
                .map(|f| (f.interval, self.filler_attacks)),
        }
    }

    /// End the channel `ch` at `requested_at` (a higher-priority ready
    /// time, a movement pause boundary, or the window end). Per-cast
    /// energy: a channel drains continuously while it holds, so an empty
    /// pool kills it earlier — at the exact dry-out instant.
    fn end_channel(&mut self, ch: usize, requested_at: f64) {
        let at = if self.per_cast_energy() {
            let drain = self.skills[ch].energy_cost;
            // Regeneration up to the channel start, then the drain.
            self.advance_pool(self.channel_start);
            match self.integrate_drain(self.channel_start, requested_at, drain) {
                Some(dry) => {
                    if self.first_dry_out.is_none() {
                        self.first_dry_out = Some(dry);
                    }
                    dry
                }
                None => requested_at,
            }
        } else {
            requested_at
        };
        self.release_channel(ch, at);
    }

    /// The next event time a channel would be released: the earliest
    /// ready-time of a higher-priority wanted skill, else the window.
    fn channel_release_time(&self, ch: usize) -> f64 {
        // Keep the legacy path exact.  In particular, utilization 1.0 does
        // not use the opportunity or charge-aware projection below.
        if self.profile.cooldown_utilization >= 1.0 {
            let mut release = self.window;
            for (i, _) in self.skills.iter().enumerate() {
                if i == ch {
                    continue;
                }
                if self.skill_wanted(i, self.channel_start) && self.states[i].ready_at < release {
                    release = self.states[i].ready_at;
                }
            }
            return release;
        }

        let mut release = self.window;
        // Only a higher-priority skill can interrupt this channel.  The
        // projected time must satisfy every gate that `skill_castable` checks
        // at the eventual scan, including utilization opportunity and charge
        // availability.
        for i in 0..ch {
            let eligible = self.skill_eligible_at(i, self.channel_start);
            if eligible < release {
                release = eligible;
            }
        }
        release
    }

    /// Earliest time at which a skill can pass its non-actor gates.  This is
    /// deliberately a pure projection: the actual `skill_castable` check
    /// still runs after the channel releases and reaps expired charges.
    fn skill_eligible_at(&self, i: usize, not_before: f64) -> f64 {
        let ss = &self.skills[i];
        let st = &self.states[i];
        if self.profile.cooldown_utilization <= 0.0 {
            return self.window;
        }
        let mut ready = not_before.max(st.ready_at);
        ready = ready.max(st.opportunity_ready_at);
        if st.buff_active && st.buff_until > ready {
            ready = st.buff_until;
        }
        if st.spent_charges.len() >= ss.max_charges as usize
            && let Some(recharge) = st
                .spent_charges
                .iter()
                .copied()
                .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        {
            ready = ready.max(recharge);
        }
        if let Some(max_apm) = self.profile.max_apm {
            ready = ready.max(self.last_press + 60.0 / max_apm as f64);
        }
        ready
    }

    fn release_channel(&mut self, ch: usize, at: f64) {
        let st = &mut self.states[ch];
        st.hold_seconds += (at - self.channel_start).max(0.0);
        st.casts += 1;
        if self.profile.cooldown_utilization > 0.0
            && (self.profile.cooldown_utilization < 1.0 || self.profile.ready_delay_seconds > 0.0)
        {
            st.ready_at = at
                + self.skills[ch].interval / self.profile.cooldown_utilization as f64
                + self.profile.ready_delay_seconds as f64;
            st.opportunity_ready_at = at
                + self.skills[ch].mechanical_interval / self.profile.cooldown_utilization as f64
                + self.profile.ready_delay_seconds as f64;
        }
        self.channeling = None;
        self.actor_busy_until = at;
        let path = st.path.clone();
        self.push_action(Action {
            t: at,
            skill: Some(path),
            kind: ActionKind::ChannelRelease,
        });
    }

    /// Whether a skill is wanted by the priority list at time `t`: buff
    /// skills are not wanted while their buff window is active.
    fn skill_wanted(&self, i: usize, t: f64) -> bool {
        let st = &self.states[i];
        !(st.buff_active && st.buff_until > t)
    }

    /// Whether a skill can start casting at time `t` (wanted, cooldown,
    /// charge, and per-cast energy gates passed). Spent charges whose
    /// recharge completed at or before `t` are returned to the pool.
    fn skill_castable(&mut self, i: usize, t: f64) -> bool {
        let ss = &self.skills[i];
        if self.profile.cooldown_utilization <= 0.0 {
            return false;
        }
        if ss.channel && self.channeling == Some(i) {
            return false;
        }
        if !self.skill_wanted(i, t) {
            return false;
        }
        let st = &mut self.states[i];
        st.spent_charges.retain(|&c| c > t);
        if st.ready_at > t {
            return false;
        }
        if self.profile.cooldown_utilization < 1.0 && st.opportunity_ready_at > t {
            return false;
        }
        let available = ss.max_charges as i64 - st.spent_charges.len() as i64;
        if available <= 0 {
            return false;
        }
        // Per-cast energy: a press fires only when the pool
        // covers its cost. For a channel that is one held second of drain
        // (its per-second rate); it then drains continuously and dies at
        // the exact empty instant (`end_channel`).
        if self.per_cast_energy() && self.pool_at(t) + 1e-9 < ss.energy_cost {
            return false;
        }
        true
    }

    /// Priority scan at time `t` (the actor is free): pick the highest-
    /// priority castable skill. The button-rate limiter may defer the press.
    fn scan(&mut self, t: f64) -> ScanResult {
        let min_interval = self
            .profile
            .max_apm
            .map(|mapm| 60.0 / mapm as f64)
            .unwrap_or(0.0);
        let earliest_press = t.max(self.last_press + min_interval);
        for (i, _) in self.skills.iter().enumerate() {
            if !self.skill_castable(i, t) {
                continue;
            }
            if earliest_press > t + 1e-12 {
                return ScanResult::Deferred(earliest_press);
            }
            return ScanResult::Cast(i, earliest_press.max(t));
        }
        // Nothing castable now: advance to the next event that could make
        // something castable (a skill's ready/charge/buff-expiry time, or
        // — per-cast energy — the instant regeneration covers a ready
        // skill's cost: the stutter/recovery boundary).
        let mut next = self.window;
        for (i, st) in self.states.iter().enumerate() {
            if !self.skill_wanted(i, t) {
                if st.buff_until > t && st.buff_until < next {
                    next = st.buff_until;
                }
                continue;
            }
            if st.ready_at > t && st.ready_at < next {
                next = st.ready_at;
            }
            if self.profile.cooldown_utilization < 1.0
                && st.opportunity_ready_at > t
                && st.opportunity_ready_at < next
            {
                next = st.opportunity_ready_at;
            }
            if !st.spent_charges.is_empty() {
                let earliest = st
                    .spent_charges
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                if earliest > t && earliest < next {
                    next = earliest;
                }
            }
            // The pool cannot pay for this skill yet — schedule
            // the exact recovery moment. (Without regeneration there is no
            // recovery; the stream stays dry until the window ends.)
            if self.per_cast_energy()
                && self.regen > 0.0
                && self.pool_at(t) + 1e-9 < self.skills[i].energy_cost
            {
                let recover = t + (self.skills[i].energy_cost - self.pool_at(t)) / self.regen;
                if recover > t && recover < next {
                    next = recover;
                }
            }
        }
        ScanResult::Idle(next)
    }

    /// The start of the movement pause cycle that follows `t`:
    /// `Some(pause_start)` when that boundary sits between `t` and the
    /// window's next event, so filler swings must not straddle it.
    fn pause_start_at(&self, t: f64, mut movement_next: f64, movement_len: f64) -> Option<f64> {
        if self.profile.movement_loss <= 0.0 {
            return None;
        }
        let stride = movement_len / self.profile.movement_loss as f64;
        // Walk the pause schedule forward until its start passes `t`
        // (the schedule's first pause starts at `movement_len/loss`).
        loop {
            let pause_start = movement_next - movement_len;
            if pause_start > t {
                return Some(pause_start);
            }
            if movement_next > t {
                // `t` is inside this pause; no weaving happens here.
                return None;
            }
            movement_next += stride;
        }
    }

    /// Weave default-attack filler swings through `[t, limit)`
    /// — one swing per weapon interval, each fully contained so the next
    /// event (a skill press or a movement pause) is never delayed. A
    /// movement pause that starts inside the window caps the weaving.
    fn weave_filler(&mut self, t: &mut f64, next: f64, pause_start: Option<f64>) {
        if self.filler.is_none() {
            return;
        }
        let mut limit = next.min(self.window);
        if let Some(ps) = pause_start
            && ps > *t
            && ps < limit
        {
            limit = ps;
        }
        let interval = self
            .filler
            .as_ref()
            .map(|f| f.interval)
            .unwrap_or(f64::INFINITY);
        while *t + interval <= limit + 1e-9 && *t < self.window {
            self.push_action(Action {
                t: *t,
                skill: Some(FILLER_PATH.to_string()),
                kind: ActionKind::FillerAttack,
            });
            self.filler_attacks += 1;
            self.actor_busy_until = *t + interval;
            *t += interval;
        }
    }

    /// Fire one cast of skill `si` starting at `start` (the actor is free
    /// there; the priority scan has already run).
    fn cast(&mut self, si: usize, start: f64) {
        let ss = &self.skills[si];
        apply_combo_event(
            &mut self.combo_stacks,
            &mut self.combo_expires_at,
            &mut self.combo_gate_ready_at,
            self.combo_cap,
            ss.combo_generator_cap,
            ss.combo_duration,
            ss.combo_gate_delay,
            start,
        );
        self.last_press = start;
        // Per-cast energy: the press spends its cost from the
        // live pool. A lump spend crossing zero does so exactly here.
        if self.per_cast_energy() && !ss.channel {
            self.spend(start, ss.energy_cost);
        }
        {
            let st = &mut self.states[si];
            st.casts += 1;
            st.spent_charges.push(start + ss.recharge);
            if ss.buff_duration > 0.0 {
                st.buff_until = start + ss.buff_duration;
                st.buff_active = true;
            }
        }
        self.push_action(Action {
            t: start,
            skill: Some(ss.path.clone()),
            kind: ActionKind::Cast,
        });
        if ss.channel {
            self.channeling = Some(si);
            self.channel_start = start;
        } else if ss.reset_q > 0.0 {
            // Stochastic cooldown reset. One seeded roll per
            // cast; a success restarts the cooldown from zero, so the
            // next gate is the animation alone, and both gates scale the
            // realized interval. The closed-form expectation remains the
            // static path's default; this scheduler path simulates.
            let st = &mut self.states[si];
            let roll = Self::unit_roll(&mut self.rng);
            let gate = if roll < ss.reset_q {
                ss.cast_time
            } else {
                ss.interval
            };
            let scaled = gate / self.profile.cooldown_utilization as f64
                + self.profile.ready_delay_seconds as f64;
            st.ready_at = start + scaled;
            st.opportunity_ready_at = start + scaled;
            self.actor_busy_until = start + ss.cast_time;
        } else {
            let st = &mut self.states[si];
            let opportunity_interval = ss.interval / self.profile.cooldown_utilization as f64;
            st.ready_at = start + opportunity_interval + self.profile.ready_delay_seconds as f64;
            if self.profile.cooldown_utilization < 1.0 {
                st.opportunity_ready_at = start
                    + ss.mechanical_interval / self.profile.cooldown_utilization as f64
                    + self.profile.ready_delay_seconds as f64;
            }
            self.actor_busy_until = start + ss.cast_time;
        }
    }

    /// One uniform value in [0, 1) from the simulator's seeded stream.
    fn unit_roll(rng: &mut SplitMix64) -> f64 {
        (rng.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// The stream's sustained cost per second: `Σ casts_i × cost_i / window`
    /// plus channel drain `Σ hold_i × per-sec_i / window`.
    fn achieved_cost_per_sec(&self) -> f64 {
        let mut total = 0.0;
        for (i, ss) in self.skills.iter().enumerate() {
            let st = &self.states[i];
            if ss.channel {
                total += st.hold_seconds * ss.energy_cost;
            } else {
                total += st.casts as f64 * ss.energy_cost;
            }
        }
        total / self.window.max(1e-9)
    }
}

enum ScanResult {
    Cast(usize, f64),
    Idle(f64),
    Deferred(f64),
}

pub fn evaluate_rotation_targets(
    ev: &Evaluator<'_>,
    build: &Build,
    main_skill: Option<&str>,
    targets: &[TargetProfile],
    cfg: &CharConfig,
    rot: &RotationConfig,
) -> Vec<BuildResult> {
    ev.cache.record_rotation_evaluation();
    let _fold_timing = ev
        .cache
        .timing_guard(gd_evaluator::cache::TimingPhase::RotationFold);
    let execution = rot.effective_execution_profile();
    if let Err(error) = execution.validate() {
        eprintln!("warning: invalid execution profile: {error}");
    }
    let mut base = vec![0.0; ev.vocab.len()];
    let mut min_only = vec![0.0; ev.vocab.len()];
    gd_model::charsheet::fold_character(&mut base, ev.vocab, cfg);
    ev.fold_gear(&mut base, &mut min_only, build);
    ev.fold_sets(&mut base, &mut min_only, build);
    let skill_fold = ev.fold_skills_scoped(&mut base, &mut min_only, build);
    let skill_points = skill_fold.points_spent;
    let devotion_points = ev.fold_devotions(&mut base, &mut min_only, build);
    let mut sheet = gd_model::charsheet::compute_sheet_refs(&base, &ev.sheet_refs);
    ev.apply_attack_speed_display(&mut sheet, build);
    let energy_reserved = ev.toggle_reserved(build, &base);
    let resists_ok = gd_model::charsheet::CONSTRAINT_RESISTS
        .iter()
        .all(|&t| sheet.resists[t as usize] >= 80.0);
    let combat_stats = &skill_fold.combat_stats;
    drop(_fold_timing);

    // The rotation's skills: the explicit priority list (each path must
    // be an allocated castable active — unknown paths are dropped with
    // a warning), else the allocated castables with the main skill
    // first.
    let castables = rotation_castables(ev, build);
    let mut skills: Vec<&Skill> = if rot.priority.is_empty() {
        let mut skills = castables.clone();
        if let Some(main) = main_skill
            && let Some(pos) = skills.iter().position(|s| s.path == main)
        {
            let main_skill = skills.remove(pos);
            skills.insert(0, main_skill);
        }
        skills
    } else {
        let mut skills = Vec::new();
        for path in &rot.priority {
            match castables.iter().find(|s| s.path == *path) {
                Some(s) => skills.push(*s),
                None => eprintln!(
                    "warning: rotation priority {path} is not an allocated active skill; dropped"
                ),
            }
        }
        skills
    };
    if execution.isolated_main_skill {
        skills = main_skill
            .and_then(|main| castables.iter().find(|skill| skill.path == main).copied())
            .into_iter()
            .collect();
    }
    if skills.is_empty() {
        // No castable actives: rotation mode falls back to the static
        // evaluation (the idle sheet is the same either way).
        return ev.evaluate_targets(build, main_skill, targets, cfg);
    }
    // Rotation evaluation performs the full stat fold and score pipeline
    // below. Keep this broad request count separate from the rotation count.
    ev.cache.record_full_evaluator_request();

    let toggles: Vec<String> = ev
        .trees
        .iter()
        .flat_map(|t| &t.skills)
        .filter(|s| {
            build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                && skills::is_toggle_skill(&s.type_name)
        })
        .map(|s| s.path.clone())
        .collect();

    // Per-skill descriptors (target-independent).
    let mut sim_skills: Vec<SimSkill> = Vec::with_capacity(skills.len());
    for skill in &skills {
        let mut scratch = Vec::new();
        let inputs = ev.collect_skill_inputs(&base, build, skill, combat_stats, &mut scratch);
        sim_skills.push(sim_skill(
            ev, build, skill, &inputs, &base, &min_only, &sheet,
        ));
    }
    // Auto-priority: the first position (the main skill when one is
    // set) stays; the rest order by isolated DPS descending.
    if rot.priority.is_empty() && sim_skills.len() > 1 {
        let keep_first = main_skill.is_some();
        let first = sim_skills.remove(0);
        sim_skills.sort_by(|a, b| {
            b.isolated_dps
                .partial_cmp(&a.isolated_dps)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if keep_first {
            sim_skills.insert(0, first);
        } else {
            sim_skills.insert(0, first);
            // Without a main skill the first castable also leads (it
            // was already at the front of the castables list).
        }
    }

    // The default-attack filler plan. Enabled when configured
    // and the main skill is not itself a weapon-pool skill (a WPS main
    // already evaluates the pool inside its own attack-mix path). The
    // plan is target-independent: the cadence comes from the weapon rate
    // model and the mix rows from `default_attack_mix`.
    let filler_plan: Option<FillerPlan> = if rot.use_filler {
        let main_is_wps = main_skill
            .and_then(|p| ev.find_skill(p))
            .map(|s| {
                s.type_name.starts_with("Skill_WeaponPool")
                    || s.type_name.starts_with("Skill_WPAttack")
            })
            .unwrap_or(false);
        if main_skill.is_some() && !main_is_wps {
            let gear_convs = ev.gear_conversions(build, true);
            let mix = ev.default_attack_mix(&base, &min_only, build, combat_stats, &gear_convs);
            if !mix.is_empty() {
                Some(FillerPlan {
                    interval: ev.default_attack_interval(build, &sheet),
                    mix,
                })
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    // One deterministic stream per build (the stream is target-
    // independent: cast/cooldown/energy terms do not depend on the
    // profile; only damage and crit-gated proc rates do).
    let sim = Simulator::new(
        &sim_skills,
        toggles,
        rot,
        sheet.energy,
        energy_reserved,
        sheet.energy_regen,
        filler_plan.clone(),
    );
    let stream = sim.run();
    let cost_per_sec = stream.cost_per_sec;

    // The reset-bound skills' simulated accounting, reported
    // next to the closed-form expectation (target-independent).
    let reset_simulation: Vec<gd_model::rotation_report::ResetRateRow> = sim_skills
        .iter()
        .enumerate()
        .filter(|(_si, ss)| ss.reset_q > 0.0)
        .map(|(si, ss)| {
            let casts = stream.states[si].casts;
            gd_model::rotation_report::ResetRateRow {
                path: ss.path.clone(),
                reset_chance: ss.reset_q,
                expected_interval: ss.expected_interval,
                achieved_mean_interval: if casts > 0 {
                    stream.window / casts as f64
                } else {
                    stream.window
                },
                casts,
            }
        })
        .collect();

    // Per-target DPS on the stream.
    let mut per_target = Vec::with_capacity(targets.len());
    for target in targets {
        per_target.push(rotation_target_dps(
            ev,
            build,
            main_skill,
            target,
            &base,
            &min_only,
            &sheet,
            &sim_skills,
            &stream,
            combat_stats,
            cost_per_sec,
            energy_reserved,
            skill_points,
            devotion_points,
            resists_ok,
            filler_plan.as_ref(),
        ));
    }
    let per_target_dps: Vec<f32> = per_target.iter().map(|r| r.result.dps).collect();
    let procs_all: Vec<Vec<ProcBinding>> = per_target.iter().map(|r| r.procs.clone()).collect();
    let pet_all: Vec<f32> = per_target.iter().map(|r| r.pet_dps).collect();
    // Uptime provenance is target-independent; the first target's rows carry it.
    let pet_uptime: Vec<PetUptimeRow> = per_target
        .first()
        .map(|r| r.pet_uptime.clone())
        .unwrap_or_default();
    // The target-independent filler summary (the per-target DPS
    // terms live in each ledger under `FILLER_LABEL`). Presence means the
    // simulator had a valid filler plan, including a zero-swing stream.
    let filler_report = stream.filler.map(|(interval, attacks)| FillerStreamReport {
        attacks_per_sec: attacks as f64 / stream.window,
        attacks,
        filled_seconds: attacks as f64 * interval,
    });
    per_target
        .into_iter()
        .map(|mut r| {
            r.result.rotation = Some(RotationReport {
                execution_profile: execution.clone(),
                window: stream.window,
                per_target_dps: per_target_dps.clone(),
                actions: stream.actions.clone(),
                energy_trace: stream.trace.clone(),
                dry_out: stream.dry_out,
                energy_cost_per_sec: cost_per_sec,
                skills: r.skills_ledger,
                procs: procs_all.clone(),
                pet_dps: pet_all.clone(),
                pet_uptime: pet_uptime.clone(),
                reset_simulation: reset_simulation.clone(),
                filler: filler_report.clone(),
            });
            r.result
        })
        .collect()
}

/// Evaluate a target by execution matrix with the same scheduler for every
/// cell. The returned rows use target-major, execution-minor order.
pub fn evaluate_rotation_execution_matrix(
    ev: &Evaluator<'_>,
    build: &Build,
    main_skill: Option<&str>,
    targets: &[TargetProfile],
    executions: &[ExecutionProfile],
    cfg: &CharConfig,
    base_rotation: &RotationConfig,
) -> Vec<BuildResult> {
    let mut by_execution = Vec::with_capacity(targets.len() * executions.len());
    for profile in executions {
        let mut rotation = base_rotation.clone();
        rotation.execution_profile = Some(profile.clone());
        // Keep the compatibility fields aligned with the typed value. This
        // prevents a base legacy duration or APM override from changing a
        // burst, practical, or relaxed matrix cell.
        rotation.duration_seconds = profile.duration_seconds;
        rotation.movement_uptime_loss = profile.movement_loss;
        rotation.max_actions_per_minute = profile.max_apm;
        rotation.movement_pause_seconds = 1.0;
        let results = evaluate_rotation_targets(ev, build, main_skill, targets, cfg, &rotation);
        by_execution.push(results);
    }
    let mut out = Vec::with_capacity(targets.len() * executions.len());
    for target_index in 0..targets.len() {
        for results in &by_execution {
            if let Some(result) = results.get(target_index) {
                out.push(result.clone());
            }
        }
    }
    out
}

/// The castable rotation skills: allocated actives minus toggles. The
/// shared `is_active_skill` classifier is extended here with
/// `Skill_BuffSelfDuration` (a pressed duration buff such as Arcane
/// Shield/Ascension — the classifier predates the scheduler); the
/// classifier itself is untouched so actives counting is unchanged.
fn rotation_castables<'b>(ev: &Evaluator<'b>, build: &Build) -> Vec<&'b Skill> {
    let mut out: Vec<&'b Skill> = ev
        .trees
        .iter()
        .flat_map(|t| &t.skills)
        .filter(|s| {
            build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
                && (skills::is_active_skill(&s.type_name)
                    || s.type_name == "Skill_BuffSelfDuration")
                && !skills::is_toggle_skill(&s.type_name)
        })
        .collect();
    // Item-granted pressable actives (rune skills, component
    // attack-buffs) are buttons in-game and enter the same rotation
    // scheduling as native actives. The `Skill_BuffSelfDuration` special
    // case mirrors the native filter above: a granted duration buff is
    // scheduled exactly like the native one.
    for grant in ev.resolved_grants(build) {
        let Some(skill) = ev.items.grants.skill(&grant.skill) else {
            continue;
        };
        let scheduled = grant.class.is_pressable()
            || (grant.class.folds_into_base() && skill.type_name == "Skill_BuffSelfDuration");
        if !scheduled {
            continue;
        }
        if !out.iter().any(|s| s.path == skill.path) {
            out.push(skill);
        }
    }
    out
}

/// The scheduler's per-skill descriptor (all target-independent terms).
fn sim_skill(
    ev: &Evaluator<'_>,
    build: &Build,
    skill: &Skill,
    inputs: &SkillInputs<'_>,
    base: &[f32],
    min_only: &[f32],
    sheet: &gd_model::charsheet::Sheet,
) -> SimSkill {
    let r = &ev.refs;
    let stats = &inputs.stats;
    let raw_cooldown: f32 = stats
        .iter()
        .filter(|(i, _)| *i == r.cooldown)
        .map(|(_, v)| *v)
        .sum::<f32>()
        .max(0.0);
    let local_cdr: f32 = stats
        .iter()
        .filter(|(i, _)| *i == r.cooldown_reduction || *i == r.cooldown_reduction_modifier)
        .map(|(_, v)| *v)
        .sum();
    let global_cdr = if r.cooldown_reduction == u16::MAX {
        0.0
    } else {
        base[r.cooldown_reduction as usize]
    };
    let cooldown = (raw_cooldown
        * (1.0 - local_cdr.clamp(0.0, 100.0) / 100.0)
        * (1.0 - global_cdr.clamp(0.0, 100.0) / 100.0)) as f64;

    // Cast/animation time: the `a` (cast-speed scaled). Weapon
    // skills (default-attack replacers) attack at the weapon APS.
    let cast_time = if Evaluator::is_channeled_skill(skill) {
        0.0
    } else if let Some(aps) = weapon_aps(ev, build, skill, sheet) {
        aps
    } else if skill.cast_time_seconds > 0.0 {
        skill.cast_time_seconds as f64 * 100.0 / sheet.cast_speed_pct.max(1.0) as f64
    } else {
        0.0
    };

    // Charges: every skill has 1 charge by default; authored
    // `cooldownCharges` values in the skill's stat pool (own + tree
    // modifiers + item modifiers, all in `stats`) and in every allocated
    // `skillDependancy` contributor ADD to that base (pinned: Grenado 1,
    // +Ulzuin rank 1..14 = 2, +Ulzuin rank 15 = 3). The per-charge recharge
    // time is `cooldownChargeRechargeTime` where authored, else the
    // cooldown.
    let at = |idx: u16| -> f32 {
        if idx == u16::MAX {
            0.0
        } else {
            stats
                .iter()
                .filter(|(i, _)| *i == idx)
                .map(|(_, v)| *v)
                .sum()
        }
    };
    let charge_idx = ev.vocab.get("cooldownCharges");
    let recharge_idx = ev.vocab.get("cooldownChargeRechargeTime");
    let own_pool = charge_idx.map(at).unwrap_or(0.0);
    let max_charges = (1.0 + own_pool + ev.dependency_charge_bonus(build, skill))
        .round()
        .max(1.0) as u32;

    // Per-cast reset chance: any allocated non-exclusive passive
    // with `skillCooldownReduction >= 100` and a paired chance applies
    // to this skill's casts (the isolated model's q, capped 0.95).
    // Single-charge skills with a real gate simulate the roll
    // per cast on the seeded stream; charge pools bypass resets exactly
    // like the static path, and an instant/no-gate skill has nothing for
    // a reset to shorten.
    let reset_chance_raw = (reset_chance_total(ev, build).min(95.0) / 100.0) as f64;
    let reset_simulated =
        reset_chance_raw > 0.0 && max_charges == 1 && (cooldown > 0.0 || cast_time > 0.0);
    let reset_q = if reset_simulated {
        reset_chance_raw
    } else {
        0.0
    };
    let base_interval = if cooldown > 0.0 || cast_time > 0.0 {
        cooldown.max(cast_time)
    } else {
        // Instant, no-cooldown: the default-animation fallback of the
        // static model (rate = cast speed / 100).
        100.0 / sheet.cast_speed_pct.max(1.0) as f64
    };
    // The closed-form expectation (the static-path default).
    let expected_interval = if reset_chance_raw > 0.0 {
        reset_chance_raw * cast_time + (1.0 - reset_chance_raw) * base_interval
    } else {
        base_interval
    };
    // The scheduler's deterministic gate: the rolled branch replaces this
    // per cast when resets simulate; otherwise it is the expectation.
    let interval = if reset_simulated {
        base_interval
    } else {
        expected_interval
    };
    let interval = interval.max(1e-9);
    let buff_duration = at(r.skill_active_duration).max(0.0) as f64;
    let channel = Evaluator::is_channeled_skill(skill);
    let energy_cost = skill_energy_cost(ev, skill, stats, base, channel);

    // Only weapon-pool skills with combo fields add stacks.
    let combo_duration = ev
        .vocab
        .get("skillComboChargeDuration")
        .map(at)
        .unwrap_or(0.0)
        .max(0.0) as f64;
    let combo_level = ev
        .vocab
        .get("skillComboChargeLevel")
        .map(at)
        .unwrap_or(0.0)
        .max(0.0)
        .round() as u32;
    let combo_generator_cap = if combo_level > 0
        && (skill.type_name.starts_with("Skill_WeaponPool")
            || skill.type_name.starts_with("Skill_WPAttack"))
    {
        ev.combo_generator_cap(build, skill, inputs.level)
    } else {
        0
    };
    let combo_gate_delay = (combo_generator_cap > 0)
        .then(|| combo_gate_delay(ev, build, skill, sheet))
        .flatten();

    // The ready-time policy after a cast:
    // - multi-charge skills (max_charges > 1) can chain casts back to
    //   back through their charge pool: the animation is the only gate,
    //   and each spent charge recharges `recharge` later (the data's
    //   `cooldownChargeRechargeTime`, else the cooldown).
    // - single-charge skills are gated by the full interval (cooldown
    //   or reset expectation); their charge returns exactly when the
    //   next cast may start.
    let recharge = match recharge_idx {
        Some(idx) => at(idx),
        None => 0.0,
    };
    let (recharge, ready_policy) = if reset_simulated {
        // A successful reset restarts the cooldown from zero, i.e. the
        // single charge is back immediately: the pool must never veto a
        // rolled success, so its return time is the animation itself
        // (the earliest possible recast).
        (cast_time.max(1e-9), base_interval)
    } else if max_charges > 1 {
        let r = if recharge > 0.0 {
            recharge as f64
        } else {
            cooldown
        };
        (r, cast_time)
    } else {
        let r = if recharge > 0.0 {
            recharge as f64
        } else {
            interval
        };
        (r, interval)
    };
    // The static evaluator's charge-cycle identity is
    // `charges / (charges * animation + displayed_recharge)`. Therefore a
    // sub-perfect profile must gate the skill at
    // `animation + recharge / charges`, before actor contention. The legacy
    // interval remains unchanged for u=1 so old schedules stay exact.
    let mechanical_interval = if max_charges > 1 {
        cast_time + recharge / max_charges as f64
    } else {
        ready_policy
    };

    // Isolated DPS against a reference profile: only the relative
    // ordering matters for auto-priority.
    let isolated_dps = isolated_skill_dps(ev, base, min_only, build, skill);

    SimSkill {
        path: skill.path.clone(),
        skill: skill.clone(),
        cast_time,
        interval: ready_policy,
        max_charges,
        recharge,
        mechanical_interval,
        energy_cost,
        buff_duration,
        channel,
        reset_q,
        expected_interval: expected_interval.max(1e-9),
        isolated_dps,
        inputs: OwnedInputs::from(inputs),
        combo_generator_cap,
        combo_duration,
        combo_gate_delay,
    }
}

/// The per-attack interval of a weapon skill (attack-speed scaled APS);
/// `None` for non-weapon skills.
fn weapon_aps(
    ev: &Evaluator<'_>,
    build: &Build,
    skill: &Skill,
    sheet: &gd_model::charsheet::Sheet,
) -> Option<f64> {
    let is_weapon = skill.type_name.starts_with("Skill_WeaponPool")
        || skill.type_name.starts_with("Skill_AttackWeapon")
        || skill.type_name.starts_with("Skill_AttackWave")
        || skill.type_name.starts_with("Skill_MeleeAttack")
        || skill.type_name.starts_with("Skill_Targeted");
    if !is_weapon {
        return None;
    }
    let aps = ev.main_hand_base_aps(build) * sheet.attack_speed_pct / 100.0;
    Some((1.0 / aps.max(0.001)) as f64)
}

/// Return the delay between weapon-pool combo increments.
fn combo_gate_delay(
    ev: &Evaluator<'_>,
    build: &Build,
    skill: &Skill,
    sheet: &gd_model::charsheet::Sheet,
) -> Option<f64> {
    if !(skill.type_name.starts_with("Skill_WeaponPool")
        || skill.type_name.starts_with("Skill_WPAttack"))
    {
        return None;
    }
    let item = build
        .gear
        .items
        .get(&gd_model::items::Slot::MainHand)
        .and_then(|path| ev.items.by_path.get(path))
        .and_then(|&id| ev.items.items.get(id as usize))?;
    let authored_time: f64 = if item.type_name.starts_with("WeaponHunting_Ranged") {
        COMBO_CHARGE_TIME_RANGED
    } else if item.type_name.starts_with("WeaponMelee_") {
        COMBO_CHARGE_TIME
    } else {
        return None;
    };
    let aps = (ev.main_hand_base_aps(build) * sheet.attack_speed_pct / 100.0) as f64;
    (aps > 0.0).then_some(authored_time / aps)
}

/// The build-wide reset chance sum: every allocated non-exclusive
/// skill with `skillCooldownReduction >= 100` and a paired chance.
fn reset_chance_total(ev: &Evaluator<'_>, build: &Build) -> f32 {
    // Prepared-snapshot boundary: this is the only rotation site with a
    // repeated gear-bonus query loop, so only it resolves one snapshot per
    // call. Other rotation entry points (priority skill levels, energy,
    // cadence) prepare their own snapshots per operation through the public
    // evaluator wrappers — the whole rotation does not share one snapshot.
    // A rotation-wide context would be a cross-crate rewrite outside M39's
    // reviewed scope.
    let prepared = ev.prepare_gear_bonuses(build);
    let r = &ev.refs;
    let mut reset_chance = 0.0f32;
    for (path, &pts) in &build.skills.points {
        if pts == 0 {
            continue;
        }
        let Some(s) = ev.find_skill(path) else {
            continue;
        };
        if s.exclusive {
            continue;
        }
        let level = (pts + prepared.skill_bonus(&s.path)).min(s.ultimate);
        let mut chance = 0.0f32;
        let mut reduction = 0.0f32;
        for &(i, v) in ev.skill_at(s, level) {
            if i == r.cooldown_reduction {
                reduction = v;
            } else if ev.vocab.name(i) == "skillCooldownReductionChance" {
                chance = v;
            }
        }
        if chance > 0.0 && reduction >= 100.0 {
            reset_chance += chance;
        }
    }
    reset_chance
}

/// Per-use energy cost mirroring `main_skill_dps_inner`: local + global
/// mana-cost reduction, charge-skill normalization by the base cooldown.
/// For channeled skills the per-second drain is returned (the scheduler
/// charges it over hold time).
fn skill_energy_cost(
    ev: &Evaluator<'_>,
    skill: &Skill,
    stats: &[SparseStat],
    base: &[f32],
    channeled: bool,
) -> f64 {
    let r = &ev.refs;
    let base_skill_cost: f32 = stats
        .iter()
        .filter(|(i, _)| *i == r.mana_cost)
        .map(|(_, v)| *v)
        .sum::<f32>()
        .max(0.0);
    let local_reduction: f32 = stats
        .iter()
        .filter(|(i, _)| *i == r.mana_cost_reduction || *i == r.mana_cost_reduction_modifier)
        .map(|(_, v)| *v)
        .sum();
    let global_reduction = if r.mana_cost_reduction == u16::MAX {
        0.0
    } else {
        base[r.mana_cost_reduction as usize]
    };
    let reduced_cost = |cost: f32| {
        cost * (1.0 - local_reduction.clamp(0.0, 100.0) / 100.0)
            * (1.0 - global_reduction.clamp(0.0, 100.0) / 100.0)
    };
    if channeled {
        return reduced_cost(base_skill_cost) as f64;
    }
    if skill.is_charge_skill {
        let base_cooldown: f32 = stats
            .iter()
            .filter(|(i, _)| *i == r.cooldown)
            .map(|(_, v)| *v)
            .sum::<f32>()
            .max(0.001);
        return gd_evaluator::build::charge_skill_cost(base_skill_cost, base_cooldown) as f64;
    }
    reduced_cost(base_skill_cost) as f64
}

/// The isolated DPS of one skill against a reference profile — only its
/// relative ordering is used (auto-priority).
fn isolated_skill_dps(
    ev: &Evaluator<'_>,
    base: &[f32],
    min_only: &[f32],
    build: &Build,
    skill: &Skill,
) -> f32 {
    let target = TargetProfile::default();
    let context = DpsContext {
        target: &target,
        include_set_bonuses: true,
    };
    let sheet = gd_model::charsheet::compute_sheet_refs(base, &ev.sheet_refs);
    let mut scratch = Vec::new();
    ev.main_skill_dps_inner(
        base,
        min_only,
        &sheet,
        build,
        skill,
        &[],
        context,
        &mut scratch,
    )
    .dps
}

/// One target's rotation-mode result (DPS, ledger, bindings, pets).
/// `result.dps` is the rotation stream DPS (skills + bound procs); the
/// pet terms live in `result.pets` and fold in via `dps_total`, exactly
/// like the static mode.
#[allow(clippy::too_many_arguments)]
fn rotation_target_dps(
    ev: &Evaluator<'_>,
    build: &Build,
    main_skill: Option<&str>,
    target: &TargetProfile,
    base: &[f32],
    min_only: &[f32],
    sheet: &gd_model::charsheet::Sheet,
    sim_skills: &[SimSkill],
    stream: &Simulation,
    combat_stats: &[SparseStat],
    cost_per_sec: f64,
    energy_reserved: f32,
    skill_points: u32,
    devotion_points: u32,
    resists_ok: bool,
    filler_plan: Option<&FillerPlan>,
) -> TargetDpsResult {
    // Rotation score timing is intentionally end-to-end for this target.
    // The target-specific fold below is also measured separately, so the
    // two snapshots are not additive.
    let _score_timing = ev
        .cache
        .timing_guard(gd_evaluator::cache::TimingPhase::RotationScore);
    // Bind the procs first so their ledger uptimes
    // weight the payload folds, then run every DPS term on the buff-weighted
    // combat base. The bindings' own damage payloads stay evaluated on the
    // raw base (their per-trigger hits are the ledger's existing terms; the
    // fold consumes the complementary stat fields — dedupe by construction).
    let filler_rate: f64 = match (filler_plan, stream.filler) {
        (Some(_), Some((_interval, attacks))) if attacks > 0 => attacks as f64 / stream.window,
        _ => 0.0,
    };
    let bindings = bind_procs(
        ev,
        build,
        target,
        stream,
        sim_skills,
        base,
        min_only,
        sheet,
        filler_rate,
    );
    let uptimes: Vec<(gd_model::procs::ProcSkill, f64, &'static str)> = bindings
        .iter()
        .filter(|b| b.uptime > 0.0)
        .filter_map(|b| {
            Some((
                proc_by_path(ev, build, &b.skill)?,
                b.uptime,
                b.uptime_formula,
            ))
        })
        .collect();
    let _fold_timing = ev
        .cache
        .timing_guard(gd_evaluator::cache::TimingPhase::RotationFold);
    let fold = ev.fold_proc_payloads(&uptimes);
    // The sheet fold skips timed self-buffs, so their
    // expected-uptime contribution merges here. The scheduler realizes the
    // same duty cycle deterministically (it re-presses each buff when its
    // window expires and the skill is ready), so static mode, delta mode,
    // and rotation mode weight identical records with identical factors —
    // one fold per record on every path.
    let timed_fold_owned = if ev.has_timed_buffs(build) {
        let fold = ev.timed_buff_fold(build);
        fold.has_stats().then_some(fold)
    } else {
        None
    };
    let mut combat_owned: Option<(Vec<f32>, Vec<f32>)> = None;
    if let Some(timed) = &timed_fold_owned {
        let mut b = base.to_vec();
        let mut m = min_only.to_vec();
        ev.apply_timed_buff_fold(timed, &mut b, &mut m);
        combat_owned = Some((b, m));
    }
    if fold.has_stats() {
        let (b, m) = match &combat_owned {
            Some((b, m)) => fold.combat_vectors(b, m),
            None => fold.combat_vectors(base, min_only),
        };
        combat_owned = Some((b, m));
    }
    drop(_fold_timing);
    let (combat_base_ref, combat_min_ref): (&[f32], &[f32]) = match &combat_owned {
        Some((b, m)) => (b.as_slice(), m.as_slice()),
        None => (base, min_only),
    };

    let rr = ev.compute_rr(combat_base_ref, build, target.freeze_eligible);
    let mut dmg = [0.0f32; N_TYPES];
    let mut dot = [0.0f32; N_TYPES];
    let mut dps = 0.0f32;
    let mut leech = LeechReport::default();
    for binding in &bindings {
        leech.merge(binding.leech.clone());
    }
    let mut skills_ledger = Vec::with_capacity(sim_skills.len());
    let mut scratch = Vec::new();
    // The main skill's position in the rotation (None when unset or not
    // allocated): its sheet-mode terms feed the diagnostic SHEET-MODE line
    // exactly like the static path's isolated evaluation.
    let main_path: Option<String> = main_skill
        .map(str::to_string)
        .or_else(|| sim_skills.first().map(|s| s.path.clone()));
    let main_si = main_path
        .as_deref()
        .and_then(|p| sim_skills.iter().position(|s| s.skill.path == p));
    let mut main_sheet: Option<(f32, f32, f32)> = None;
    for (si, ss) in sim_skills.iter().enumerate() {
        let state = &stream.states[si];
        let m = ev.main_skill_dps_inner(
            combat_base_ref,
            combat_min_ref,
            sheet,
            build,
            &ss.skill,
            combat_stats,
            DpsContext {
                target,
                include_set_bonuses: true,
            },
            &mut scratch,
        );
        if Some(si) == main_si {
            main_sheet = Some((m.sheet_dps, m.sheet_per_hit, m.rate));
        }
        let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
        let stream_rate = if ss.channel {
            state.hold_seconds / stream.window
        } else {
            state.casts as f64 / stream.window
        };
        let ticks_per_sec = m.ticks_per_sec.max(0.0) as f64;
        let application_rate = if ss.channel {
            stream_rate * ticks_per_sec
        } else {
            stream_rate
        };
        let per_application = m.dmg_breakdown.iter().sum::<f32>() as f64;
        let hit_dps = application_rate * per_application * crit;
        let inputs = ss.inputs.borrow();
        let dot_per_type = ev.compute_dot(
            combat_base_ref,
            &inputs,
            application_rate as f32,
            target,
            &rr,
        );
        let dot_total: f32 = dot_per_type.iter().sum();
        let dot_dps = dot_total as f64 * crit;
        let contribution = (hit_dps + dot_dps) as f32;
        let direct_factor = if m.leech.direct_damage_per_second > 0.0 {
            hit_dps as f32 / m.leech.direct_damage_per_second
        } else {
            0.0
        };
        let mut skill_leech = m.leech.direct_scaled(direct_factor);
        if dot_dps > 0.0 {
            skill_leech.add_exclusion(
                &ss.path,
                LeechDamageKind::DamageOverTime,
                dot_dps as f32,
                "damage over time cannot trigger ADCTH",
            );
        }
        let skill_leech_per_sec = skill_leech.health_per_second;
        leech.merge(skill_leech);
        for t in 0..N_TYPES {
            dmg[t] += m.dmg_breakdown[t] * application_rate as f32;
            dot[t] += dot_per_type[t];
        }
        dps += contribution;
        skills_ledger.push(SkillDpsTerm {
            path: ss.path.clone(),
            rate: stream_rate,
            per_cast: if ss.channel {
                per_application * ticks_per_sec * crit
            } else {
                per_application * crit
            },
            dot: dot_dps,
            dps: contribution as f64,
            leech_per_sec: skill_leech_per_sec as f64,
        });
    }

    // The default-attack filler's per-target DPS:
    // each woven swing rolls the weapon-pool mix rows (granted WPS
    // chances, basic attack). Per row: post-resist/armor direct damage at
    // its mix weight x crit, plus the row's own ADCTH. The achieved rate
    // is the stream's filler swings over the window.
    let mut filler_rows: Vec<(String, f64)> = Vec::new(); // (row path, post-target direct)
    if let Some(plan) = filler_plan
        && filler_rate > 0.0
    {
        let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
        let mut filler_dps = 0.0f64;
        let mut filler_leech = LeechReport::default();
        for row in &plan.mix {
            let mut pre = row.hit;
            if row.rata_pct > 0.0 {
                let retal = ev.compute_retaliation(base, build);
                for t in 0..N_TYPES {
                    pre[t] += retal[t] * row.rata_pct / 100.0;
                }
            }
            let mut row_direct = 0.0f32;
            for t in 0..N_TYPES {
                let resist = damage::effective_resist(
                    target.resists[t],
                    rr.stack[t],
                    rr.reduced[t],
                    rr.flat[t],
                );
                let post_resist = pre[t] * (1.0 - resist);
                let mut d = post_resist * row.weight;
                if t as u8 == damage::PHYS {
                    d *= damage::armor_factor_post_resist(
                        target.armor,
                        target.absorption / 100.0,
                        post_resist,
                    );
                }
                dmg[t] += d * filler_rate as f32;
                row_direct += d;
            }
            let row_dps = row_direct as f64 * crit * filler_rate;
            filler_dps += row_dps;
            filler_rows.push((row.path.clone(), row_direct as f64));
            let row_report = ev.leech_report_for_direct(
                base,
                build,
                &row.path,
                LeechDamageKind::WeaponPoolSkill,
                (row_direct as f64 * crit * filler_rate) as f32,
                row.weapon_effect_scale,
                &row.leech_sources,
            );
            filler_leech.merge(row_report);
        }
        if filler_dps > 0.0 {
            dps += filler_dps as f32;
            let filler_leech_per_sec = filler_leech.health_per_second;
            leech.merge(filler_leech);
            skills_ledger.push(SkillDpsTerm {
                path: FILLER_LABEL.into(),
                rate: filler_rate,
                per_cast: filler_dps / filler_rate,
                dot: 0.0,
                dps: filler_dps,
                leech_per_sec: filler_leech_per_sec as f64,
            });
        }
    }

    // Rotation-aware proc binding ran above,
    // with the filler swing rate feeding filler-bound triggers; its damage
    // terms join the stream DPS here. The bindings' payloads were
    // evaluated on the raw base; the fold owns their stat fields.
    let proc_dps: f64 = bindings.iter().map(|b| b.damage_dps).sum();
    if proc_dps > 0.0 {
        dps += proc_dps as f32;
        skills_ledger.push(SkillDpsTerm {
            path: "auto-cast trigger streams".into(),
            rate: 0.0,
            per_cast: 0.0,
            dot: 0.0,
            dps: proc_dps,
            leech_per_sec: bindings
                .iter()
                .map(|b| b.leech.health_per_second as f64)
                .sum(),
        });
    }

    // Summon resummon cadence observed in this stream (casts per second of
    // each simulated summon skill). A temporary pet's uptime derives from
    // this ledger cadence instead of the static default assumption.
    let mut pet_cadence: HashMap<String, f64> = HashMap::new();
    for (si, ss) in sim_skills.iter().enumerate() {
        if ss.skill.pet_spawn.is_some() {
            pet_cadence.insert(
                ss.path.clone(),
                stream.states[si].casts as f64 / stream.window,
            );
        }
    }
    let pets = if ev.has_allocated_pets(build) {
        ev.pet_dps_with_cadence(build, target, &rr, &pet_cadence)
    } else {
        Vec::new()
    };
    let pet_dps: f32 = pets.iter().map(|p| p.dps).sum();
    if pet_dps > 0.0 {
        // The pets term stays out of `dps` (the rotation stream DPS) so
        // `BuildResult::dps_total` folds it exactly like the static
        // mode: `dps + sum(pets)`. The ledger entry keeps the term
        // attributable; uptime provenance rides in `pet_uptime`.
        skills_ledger.push(SkillDpsTerm {
            path: "pets".into(),
            rate: 0.0,
            per_cast: 0.0,
            dot: 0.0,
            dps: pet_dps as f64,
            leech_per_sec: 0.0,
        });
        for pet in &pets {
            leech.add_exclusion(
                &pet.path,
                LeechDamageKind::Pet,
                pet.dps,
                "pet damage heals the pet, not the player",
            );
        }
    }
    // The filler outcomes ride alongside — each granted WPS in
    // the mix reports its DPS share, including an explicit zero when the
    // valid simulator stream executed no swings. The same outcomes drive
    // the leech-exclusion pass below.
    let mut grant_outcomes = proc_outcomes_from_bindings(&bindings);
    if let (Some(plan), Some((_, attacks))) = (filler_plan, stream.filler) {
        let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
        let mut filler_outcomes = std::collections::HashMap::new();
        for grant in ev.resolved_grants(build) {
            if !matches!(grant.class, gd_model::procs::GrantClass::Wps) {
                continue;
            }
            if !plan.mix.iter().any(|row| row.path == grant.skill) {
                continue;
            }
            let dps = if attacks == 0 {
                0.0
            } else if let Some((_, direct)) = filler_rows.iter().find(|(p, _)| *p == grant.skill) {
                direct * crit * filler_rate
            } else {
                continue;
            };
            filler_outcomes.insert(grant.skill.clone(), dps);
        }
        if !filler_outcomes.is_empty() {
            grant_outcomes.set_filler(gd_evaluator::procstream::FillerStreamOutcomes {
                attacks_per_sec: filler_rate,
                dps_by_grant: filler_outcomes,
                assumption: if attacks == 0 {
                    "valid filler plan; the simulator executed zero idle-window attacks".into()
                } else {
                    format!(
                        "the player fills every simulated idle window with weapon attacks \
                         at the {:.3}/s default-attack cadence",
                        filler_rate
                    )
                },
            });
        }
    }
    ev.add_unmodeled_item_skill_leech_exclusions(build, &mut leech, true, &grant_outcomes);

    // The main skill's static terms for the result's informational
    // fields (rate is the achieved rotation rate).
    let main = main_path.as_deref().and_then(|p| ev.find_skill(p));
    let (m_cooldown, m_reset, m_cast_time, m_chain) = match (main, main_si) {
        (Some(skill), Some(si)) => {
            let stats = sim_skills[si].inputs.borrow().stats;
            let rt = ev.compute_rate(sheet, &stats, build, skill, false, 1.5, 0.0);
            (
                rt.cooldown,
                rt.reset_chance,
                rt.cast_time,
                rt.reset_chain_casts,
            )
        }
        _ => (0.0, 0.0, 0.0, 0.0),
    };
    let main_rate = main_si
        .map(|si| stream.states[si].casts as f64 / stream.window)
        .unwrap_or(0.0) as f32;
    let main_energy_per_use = main_si
        .map(|si| sim_skills[si].energy_cost as f32)
        .unwrap_or(0.0);
    let main_charges = main_si
        .map(|si| sim_skills[si].max_charges as f32)
        .unwrap_or(0.0);

    let clear = main
        .map(|m| {
            gd_model::clear::clear_score(
                &ev.combined_clear_meta(m),
                &gd_model::clear::Pack::from_target(target),
            )
        })
        .unwrap_or_default();

    // The metrics block (the achieved rotation rate stands in for the
    // static rate model's APM term).
    let metrics =
        gd_model::skills::count_button_metrics(build, ev.trees, main.map(|m| (m, main_rate)))
            .merged_with(&ev.grant_button_metrics(build));
    // The grant report: rotation mode fills the modeled procs' DPS
    // (with the rate assumption behind every defensive-family number) and
    // The filler outcomes.
    let grants = ev.grant_reports(build, true, &grant_outcomes);

    // The main skill's static sheet-mode terms (per-hit x isolated rate),
    // mirroring the static path exactly. When the main skill is allocated
    // the loop above already computed them; a main skill outside the
    // rotation (unallocated or not castable) falls back to one isolated
    // evaluation so the SHEET-MODE diagnostic never prints 0.
    let (sheet_dps, sheet_per_hit, sheet_rate) = match (main, main_sheet) {
        (Some(_), Some((dps, per_hit, rate))) => (dps, per_hit, rate),
        (Some(skill), None) => {
            let m = ev.main_skill_dps(
                base,
                min_only,
                sheet,
                build,
                skill,
                combat_stats,
                DpsContext {
                    target,
                    include_set_bonuses: true,
                },
            );
            (m.sheet_dps, m.sheet_per_hit, m.rate)
        }
        _ => (0.0, 0.0, 0.0),
    };

    // The uptime provenance rows are extracted before `pets` moves into the
    // result (target-independent).
    let pet_uptime: Vec<PetUptimeRow> = pets
        .iter()
        .map(|p| PetUptimeRow {
            path: p.path.clone(),
            uptime: p.uptime,
            source: p.uptime_source,
        })
        .collect();

    // Provenance rows: every folded (or explicitly
    // skipped) payload term with its ledger-derived uptime. Action-bound
    // streams are data-driven (Modeled); defensive side streams ride the
    // documented encounter assumptions (Approximate).
    let proc_buffs_rows: Vec<gd_evaluator::procstream::ProcBuffTermReport> = fold
        .terms
        .iter()
        .map(|t| {
            let (modeled, rate_note) = bindings
                .iter()
                .find(|b| b.skill == t.skill)
                .map(|b| {
                    (
                        b.bound_to.is_some(),
                        format!("{:.3} triggers/s", b.trigger_rate),
                    )
                })
                .unwrap_or((false, "no modeled stream".to_string()));
            let note = if modeled {
                format!("rotation ledger uptime: bound stream at {rate_note}")
            } else {
                format!(
                    "rotation side stream at {rate_note} from the documented \
                     default encounter"
                )
            };
            gd_evaluator::procstream::ProcBuffTermReport {
                stats: t
                    .stats
                    .iter()
                    .map(|&(i, v)| (ev.vocab.name(i).to_string(), v))
                    .collect(),
                skill: t.skill.clone(),
                trigger: t.trigger,
                kind: t.kind,
                uptime: t.uptime,
                formula: t.formula,
                modeled,
                note,
                skipped_reason: t.skipped_reason.clone(),
            }
        })
        .collect();
    let result = BuildResult {
        sheet: sheet.clone(),
        dps,
        sheet_dps,
        rate: main_rate,
        sheet_rate,
        charges: main_charges,
        sheet_per_hit,
        dmg_breakdown: dmg,
        dot_breakdown: dot,
        dot_dps: dot.iter().sum(),
        per_hit: dmg,
        ticks_per_sec: 0.0,
        rata_damage: 0.0,
        pets,
        skill_points,
        devotion_points,
        energy_cost_per_use: main_energy_per_use,
        energy_cost_per_sec: cost_per_sec as f32,
        energy_reserved,
        main_skill_cooldown: m_cooldown,
        reset_chance: m_reset,
        cast_time: m_cast_time,
        reset_chain_casts: m_chain,
        active_skills: metrics.legacy_active_count,
        metrics,
        resists_ok,
        clear,
        rotation: None,
        leech,
        grants,
        proc_buffs: proc_buffs_rows,
        timed_buffs: timed_fold_owned.map(|f| f.rows).unwrap_or_default(),
    };
    TargetDpsResult {
        result,
        skills_ledger,
        procs: bindings,
        pet_dps,
        pet_uptime,
    }
}
/// Resolve one proc by record path: an allocated devotion star or an
/// item-granted auto-cast skill (the fold input).
fn proc_by_path(
    ev: &Evaluator<'_>,
    build: &Build,
    path: &str,
) -> Option<gd_model::procs::ProcSkill> {
    if let Some(p) = ev.procs.get(path) {
        return Some(p.clone());
    }
    ev.resolved_grants(build)
        .into_iter()
        .find(|g| g.skill == path && matches!(g.class, gd_model::procs::GrantClass::AutoProc))
        .and_then(|g| ev.grant_proc(&g))
}

/// Rotation-aware proc binding: for every
/// allocated devotion star and every item-granted auto-cast skill, compute
/// the expected trigger rate and schedule the modeled streams. Action
/// triggers (attack, crit, buff cast) bind to the rotation skill
/// maximizing that rate off the simulated stream — with the default-attack
/// filler stream as an additional attack/crit candidate;
/// defensive families (when-hit, melee/projectile-hit taken, crit-hit
/// taken, block, on-kill) schedule as expected-frequency side streams on
/// the documented encounter assumptions rolled against this character's
/// sheet (APPROXIMATE); threshold/equip triggers stay unmodeled with their
/// precise reasons. Every decision is ledger-attributable.
#[allow(clippy::too_many_arguments)]
fn bind_procs(
    ev: &Evaluator<'_>,
    build: &Build,
    target: &TargetProfile,
    stream: &Simulation,
    sim_skills: &[SimSkill],
    base: &[f32],
    min_only: &[f32],
    sheet: &gd_model::charsheet::Sheet,
    filler_rate: f64,
) -> Vec<ProcBinding> {
    // The defensive-stream rate table: encounter assumptions x this
    // character's sheet DA/dodge/block state. Buff-cast rate comes from the
    // stream below (CastBuff is action-bound).
    let rates = gd_evaluator::procstream::trigger_rates(sheet, target, 0.0, 0.0);
    let allocated_stars: Vec<String> = if build.devotions.stars.is_empty() {
        build
            .devotions
            .constellations
            .iter()
            .flat_map(|c| {
                ev.constellations
                    .get(c)
                    .map(|s| s.iter())
                    .into_iter()
                    .flatten()
            })
            .cloned()
            .collect()
    } else {
        build.devotions.stars.clone()
    };
    let mut out = Vec::new();
    for star in allocated_stars {
        let Some(proc) = ev.procs.get(&star).cloned() else {
            continue;
        };
        out.push(bind_proc(
            ev,
            build,
            target,
            stream,
            sim_skills,
            base,
            min_only,
            sheet,
            &proc,
            &rates,
            filler_rate,
        ));
    }
    // Item-granted auto-cast skills bind through the same machinery.
    for grant in ev.resolved_grants(build) {
        if !matches!(grant.class, gd_model::procs::GrantClass::AutoProc) {
            continue;
        }
        let Some(proc) = ev.grant_proc(&grant) else {
            continue;
        };
        out.push(bind_proc(
            ev,
            build,
            target,
            stream,
            sim_skills,
            base,
            min_only,
            sheet,
            &proc,
            &rates,
            filler_rate,
        ));
    }
    out
}

/// The grant-report outcomes of one target's binding table: every modeled
/// binding carries its DPS, and every defensive-family binding carries the
/// rate assumption text that produced it.
pub fn proc_outcomes_from_bindings(
    bindings: &[ProcBinding],
) -> gd_evaluator::procstream::ProcStreamOutcomes {
    use gd_evaluator::procstream::ProcStreamOutcomes;
    let mut out = ProcStreamOutcomes::none();
    for b in bindings {
        if !b.trigger.is_modeled() || b.damage_dps <= 0.0 && b.uptime <= 0.0 && b.lambda <= 0.0 {
            continue;
        }
        let assumption = if b.bound_to.as_deref() == Some(FILLER_LABEL) {
            // The binding rides the default-attack filler
            // stream, whose cadence rests on the idle-window assumption.
            Some(format!(
                "cadence assumption: {} events at {:.3}/s ride the \
                 default-attack filler stream (the player fills every \
                 simulated idle window with weapon attacks)",
                b.trigger.label(),
                b.lambda
            ))
        } else if b.bound_to.is_none() {
            Some(format!(
                "rate assumption: {} at {:.3}/s from the documented default \
                 encounter (attacker OA {}, {:.2} attacks/s, {:.0}% projectiles)",
                b.trigger.label(),
                b.lambda,
                gd_model::procs::EncounterAssumptions::default().attacker_oa,
                gd_model::procs::EncounterAssumptions::default().attacker_attacks_per_sec,
                gd_model::procs::EncounterAssumptions::default().projectile_hit_share * 100.0,
            ))
        } else {
            None
        };
        out.insert(&b.skill.clone(), b.damage_dps, assumption);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn bind_proc(
    ev: &Evaluator<'_>,
    build: &Build,
    target: &TargetProfile,
    stream: &Simulation,
    sim_skills: &[SimSkill],
    base: &[f32],
    min_only: &[f32],
    sheet: &gd_model::charsheet::Sheet,
    proc: &gd_model::procs::ProcSkill,
    rates: &gd_model::procs::TriggerRates,
    filler_rate: f64,
) -> ProcBinding {
    let p = proc.chance as f64 / 100.0;
    let c = proc.icd as f64;
    let d = proc.duration as f64;
    let crit_chance = damage::crit_chance(sheet.oa, target.da) as f64;
    // Candidate bindings per trigger family:
    // - attack/crit: each non-channel rotation skill's achieved rate,
    //   plus the default-attack filler stream;
    // - buff cast: each scheduled buff-casting skill's rate (the proc
    //   fires when any of them casts; the binder keeps the maximizing
    //   candidate like the attack families do);
    // - defensive families: no skill binding — the side-stream lambda from
    //   the encounter-rate table.
    let mut best: Option<(usize, f64)> = None;
    // The filler candidate's renewal rate; `None` when the
    // trigger is not attack/crit or the stream wove no swings.
    let mut filler_best: Option<f64> = None;
    let mut ledger: Vec<(String, f64)> = Vec::new();
    let mut side_lambda: Option<f64> = None;
    match proc.trigger {
        ProcTrigger::OnAttack | ProcTrigger::OnCrit | ProcTrigger::OnCastBuff => {
            for (si, ss) in sim_skills.iter().enumerate() {
                if ss.channel {
                    continue;
                }
                let is_buff_candidate =
                    proc.trigger == ProcTrigger::OnCastBuff && ss.buff_duration > 0.0;
                let is_attack_candidate =
                    matches!(proc.trigger, ProcTrigger::OnAttack | ProcTrigger::OnCrit);
                if !(is_attack_candidate || is_buff_candidate) {
                    continue;
                }
                let casts = stream.states[si].casts as f64 / stream.window;
                let lambda = match proc.trigger {
                    ProcTrigger::OnCrit => casts * crit_chance,
                    _ => casts,
                };
                if lambda <= 0.0 {
                    continue;
                }
                let rate = gd_model::procs::renewal_trigger_rate(p, lambda, c);
                ledger.push((ss.path.clone(), rate));
                if best.as_ref().is_none_or(|(_, r)| rate > *r) {
                    best = Some((si, rate));
                }
            }
            if matches!(proc.trigger, ProcTrigger::OnAttack | ProcTrigger::OnCrit)
                && filler_rate > 0.0
            {
                let lambda = match proc.trigger {
                    ProcTrigger::OnCrit => filler_rate * crit_chance,
                    _ => filler_rate,
                };
                let rate = gd_model::procs::renewal_trigger_rate(p, lambda, c);
                ledger.push((format!("({FILLER_LABEL})"), rate));
                filler_best = Some(rate);
            }
        }
        t if t.is_modeled_defensive() => {
            if let Some(lambda) = t.event_rate(rates).filter(|&l| l > 0.0) {
                let rate = gd_model::procs::renewal_trigger_rate(p, lambda, c);
                ledger.push((format!("(encounter stream: {})", t.label()), rate));
                side_lambda = Some(lambda);
            }
        }
        _ => {}
    }

    // Resolve (bound_to, raw lambda, trigger rate): an action binding wins
    // (the filler candidate included); otherwise a defensive side stream;
    // otherwise unmodeled.
    let resolved: Option<(Option<String>, f64, f64)> = match best {
        Some((si, skill_rate)) if filler_best.is_none_or(|r| skill_rate >= r) => {
            let lambda = match proc.trigger {
                ProcTrigger::OnCrit => stream.states[si].casts as f64 / stream.window * crit_chance,
                _ => stream.states[si].casts as f64 / stream.window,
            };
            Some((Some(sim_skills[si].path.clone()), lambda, skill_rate))
        }
        _ => {
            if let Some(filler_trigger_rate) = filler_best {
                let lambda = match proc.trigger {
                    ProcTrigger::OnCrit => filler_rate * crit_chance,
                    _ => filler_rate,
                };
                Some((Some(FILLER_LABEL.to_string()), lambda, filler_trigger_rate))
            } else {
                side_lambda.map(|lambda| {
                    (
                        None,
                        lambda,
                        gd_model::procs::renewal_trigger_rate(p, lambda, c),
                    )
                })
            }
        }
    };

    let Some((bound_to, lambda, trigger_rate)) = resolved else {
        let mut leech = LeechReport::default();
        if proc.has_damage {
            let reason = proc
                .trigger
                .unsupported_reason()
                .map(str::to_string)
                .unwrap_or_else(|| {
                    format!("{} trigger: no scheduled stream", proc.trigger.label())
                });
            leech.add_exclusion(&proc.skill, LeechDamageKind::Unknown, 0.0, reason);
        }
        return ProcBinding {
            skill: proc.skill.clone(),
            trigger: proc.trigger,
            chance: proc.chance as f64,
            icd: c,
            duration: d,
            bound_to: None,
            lambda: 0.0,
            trigger_rate: 0.0,
            uptime: 0.0,
            uptime_formula: "no modeled stream for this trigger",
            damage_dps: 0.0,
            leech,
            ledger,
        };
    };

    let (uptime_formula, uptime) = gd_model::procs::proc_uptime(p, lambda, c, d);
    let mut leech = LeechReport::default();
    let damage_dps = if proc.has_damage && trigger_rate > 0.0 {
        let (per_trigger, weapon_effect_scale, local_sources) =
            proc_payload(ev, build, target, base, min_only, sheet, proc);
        let direct_dps = (trigger_rate * per_trigger) as f32;
        leech = ev.leech_report_for_direct(
            base,
            build,
            &proc.skill,
            LeechDamageKind::DevotionProc,
            direct_dps,
            weapon_effect_scale,
            &local_sources,
        );
        let dot = proc_dot_dps(ev, build, target, base, proc, trigger_rate) as f32;
        if dot > 0.0 {
            leech.add_exclusion(
                &proc.skill,
                LeechDamageKind::DamageOverTime,
                dot,
                "damage over time cannot trigger ADCTH",
            );
        }
        direct_dps as f64 + dot as f64
    } else {
        0.0
    };
    ProcBinding {
        skill: proc.skill.clone(),
        trigger: proc.trigger,
        chance: proc.chance as f64,
        icd: c,
        duration: d,
        bound_to,
        lambda,
        trigger_rate,
        uptime,
        uptime_formula,
        damage_dps,
        leech,
        ledger,
    }
}

/// One target's rotation-mode intermediate result (the report fields are
/// assembled across targets afterwards).
struct TargetDpsResult {
    result: BuildResult,
    skills_ledger: Vec<SkillDpsTerm>,
    procs: Vec<ProcBinding>,
    pet_dps: f32,
    /// Uptime provenance of each modeled pet (target-independent).
    pet_uptime: Vec<PetUptimeRow>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_evaluator::build::Evaluator;
    use gd_model::build_spec::Build;
    use gd_model::charsheet;
    use gd_model::items::{ItemDb, SetRecord};
    use gd_model::procs::ProcSkill;
    use gd_model::skills::ClassTree;
    use gd_model::vocab::StatVocab;
    use std::collections::HashMap;

    #[test]
    fn combo_pool_generates_with_gate_caps_and_expiry() {
        let mut stacks = 0;
        let mut expires = 0.0;
        let mut gate_ready = 0.0;
        assert!(apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            0.0
        ));
        assert_eq!(stacks, 1);
        assert!(!apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            0.5
        ));
        apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            1.0,
        );
        apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            2.0,
        );
        assert_eq!(stacks, 3);
        apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            3.0,
        );
        assert_eq!(stacks, 3);
        assert!(apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            4.0
        ));
        assert_eq!(stacks, 3);
        assert!(apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            3,
            3,
            5.0,
            Some(1.0),
            5.0
        ));
        assert_eq!(stacks, 3);

        let mut expired_stacks = 1;
        let mut expired_at = 5.0;
        let mut delayed_gate = 10.0;
        assert!(!apply_combo_event(
            &mut expired_stacks,
            &mut expired_at,
            &mut delayed_gate,
            3,
            3,
            5.0,
            Some(1.0),
            5.0
        ));
        assert_eq!(expired_stacks, 0);

        assert!(!apply_combo_event(
            &mut stacks,
            &mut expires,
            &mut gate_ready,
            0,
            3,
            5.0,
            Some(1.0),
            6.0
        ));
    }

    fn empty_item_db() -> ItemDb {
        ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            ascended_tables: HashMap::new(),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
        }
    }

    /// The field names the scheduler pipeline reads, interned so
    /// `build_index` and `sheet_refs` resolve them.
    fn test_vocab() -> StatVocab {
        let mut v = StatVocab::new();
        for name in [
            "skillCooldownTime",
            "skillCooldownReduction",
            "skillCooldownReductionModifier",
            "skillCooldownReductionChance",
            "skillManaCost",
            "skillManaCostReduction",
            "skillManaCostReductionModifier",
            "skillActiveDuration",
            "cooldownCharges",
            "cooldownChargeRechargeTime",
            "characterMana",
            "characterManaModifier",
            "characterManaRegen",
            "characterManaRegenModifier",
            "characterManaLimitReserve",
            "characterManaLimitReserveModifier",
            "characterManaLimitReserveReduction",
            "characterManaLimitReserveReductionModifier",
            "characterStrength",
            "characterStrengthModifier",
            "characterDexterity",
            "characterDexterityModifier",
            "characterIntelligence",
            "characterIntelligenceModifier",
            "characterLife",
            "characterLifeModifier",
            "characterOffensiveAbility",
            "characterOffensiveAbilityModifier",
            "characterDefensiveAbility",
            "characterDefensiveAbilityModifier",
            "characterAttackSpeedModifier",
            "characterTotalSpeedModifier",
            "characterSpellCastSpeedModifier",
            "characterRunSpeedModifier",
            "characterAttackSpeedMaxModifier",
            "characterSpellCastSpeedMaxModifier",
            "characterRunSpeedMaxModifier",
            "offensiveCritDamageModifier",
            "offensiveLifeLeechMin",
            "offensiveLifeLeechMax",
            "offensiveLifeLeechChance",
            "offensiveFire",
            "offensiveFireMin",
            "offensiveFireMax",
            "offensiveFireModifier",
            "offensiveDamageMultModifier",
            "offensiveTotalDamageModifier",
            "offensiveElementalModifier",
            "weaponDamagePct",
            "weaponDamageMultiplier",
            "2hWeaponDamageFactor",
            "defensiveProtection",
            "defensiveProtectionModifier",
            "defensiveAbsorption",
            "defensiveAbsorptionModifier",
            "defensiveAllMaxResist",
            "duration",
            "timeBetweenAttacks",
            "skillChanceWeight",
            "retaliationDamagePct",
            "retaliationTotalDamageModifier",
            "retaliationDamageMultModifier",
            "retaliationGlobalChance",
            "onHitActivationChance",
            "skillChargeLevel",
            "skillChargeDuration",
            "offensiveSlowFireMin",
            "offensiveSlowFireMax",
            "offensiveSlowFireModifier",
            "offensiveSlowFireDurationMin",
            "offensiveSlowFireDurationModifier",
            "offensivePhysicalMin",
            "offensivePhysicalMax",
            "offensivePhysicalModifier",
        ] {
            v.intern(name);
        }
        v
    }

    fn empty_skill(path: &str) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: String::new(),
            name: String::new(),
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
            is_charge_skill: false,
        }
    }

    /// A castable damage skill with a cooldown, cast time, and flat fire
    /// damage at level 1 (the scheduler fixture's building block).
    fn dmg_skill(
        path: &str,
        type_name: &str,
        flat: f32,
        cooldown: f32,
        cast_time: f32,
        mana_cost: f32,
        vocab: &StatVocab,
    ) -> Skill {
        let mut s = empty_skill(path);
        s.type_name = type_name.to_string();
        s.max_level = 1;
        s.ultimate = 1;
        s.cast_time_seconds = cast_time;
        let cd = vocab.get("skillCooldownTime").unwrap();
        let cost = vocab.get("skillManaCost").unwrap();
        let fmin = vocab.get("offensiveFireMin").unwrap();
        let fmax = vocab.get("offensiveFireMax").unwrap();
        s.level_stats = vec![vec![
            (fmin, flat),
            (fmax, flat),
            (cd, cooldown),
            (cost, mana_cost),
        ]];
        s
    }

    fn channel_dot_skill(
        path: &str,
        direct: f32,
        dot: f32,
        tick: f32,
        dot_duration: f32,
        vocab: &StatVocab,
    ) -> Skill {
        let mut skill = dmg_skill(path, "Skill_AttackSpellBeam", direct, 0.0, 0.0, 0.0, vocab);
        skill.level_stats[0].extend([
            (vocab.get("duration").unwrap(), tick),
            (vocab.get("offensiveSlowFireMin").unwrap(), dot),
            (vocab.get("offensiveSlowFireMax").unwrap(), dot),
            (
                vocab.get("offensiveSlowFireDurationMin").unwrap(),
                dot_duration,
            ),
        ]);
        skill
    }

    /// A castable pet-scaling summon: the spawn skill casts (cooldown 3 s,
    /// 0.5 s cast, no direct damage) and its pet attacks for 100 physical
    /// at the summon level.
    fn spawn_skill(path: &str, vocab: &StatVocab) -> Skill {
        let mut s = dmg_skill(path, "Skill_TargetedSpawnPet", 0.0, 3.0, 0.5, 10.0, vocab);
        s.type_name = "Skill_TargetedSpawnPet".to_string();
        let phys_min = vocab.get("offensivePhysicalMin").unwrap();
        let phys_max = vocab.get("offensivePhysicalMax").unwrap();
        let mut attack = empty_skill("skills/pet_attack.dbr");
        attack.type_name = "Skill_AttackWeapon".to_string();
        attack.max_level = 1;
        attack.ultimate = 1;
        attack.level_stats = vec![vec![(phys_min, 100.0), (phys_max, 100.0)]];
        s.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: None,
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: None,
        });
        s
    }

    /// The test evaluator over two empty trees with the given skills.
    fn test_evaluator<'a>(
        vocab: &'a StatVocab,
        skills: Vec<Skill>,
        procs: &'a HashMap<String, ProcSkill>,
    ) -> Evaluator<'a> {
        let tree = ClassTree {
            id: 0,
            name: "T0".to_string(),
            mastery: empty_skill("mastery0"),
            skills,
        };
        let empty = ClassTree {
            id: 1,
            name: "T1".to_string(),
            mastery: empty_skill("mastery1"),
            skills: Vec::new(),
        };
        let mut ev = Evaluator {
            trees: Box::leak(Box::new(vec![tree, empty])),
            items: Box::leak(Box::new(empty_item_db())),
            vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs,
            sets: Box::leak(Box::new(HashMap::<String, SetRecord>::new())),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: gd_evaluator::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    fn build_with(skills: &[&str]) -> Build {
        let mut b = Build {
            classes: [0, 1],
            ..Build::default()
        };
        for s in skills {
            b.skills.points.insert(s.to_string(), 1);
        }
        b
    }

    /// Evaluate a rotation against the default target and return the report.
    fn run_rotation(
        ev: &Evaluator<'_>,
        build: &Build,
        main: &str,
        rot: &RotationConfig,
    ) -> RotationReport {
        let cfg = CharConfig::default();
        let mut results = evaluate_rotation_targets(
            ev,
            build,
            Some(main),
            &[TargetProfile::default()],
            &cfg,
            rot,
        );
        results.pop().unwrap().rotation.expect("rotation report")
    }

    fn run_rotation_result(
        ev: &Evaluator<'_>,
        build: &Build,
        main: &str,
        rot: &RotationConfig,
    ) -> BuildResult {
        let cfg = CharConfig::default();
        let mut results = evaluate_rotation_targets(
            ev,
            build,
            Some(main),
            &[TargetProfile::default()],
            &cfg,
            rot,
        );
        results.pop().unwrap()
    }

    #[test]
    fn channel_dot_application_rate_is_independent_of_direct_damage() {
        fn dot_dps(direct: f32) -> f32 {
            let vocab = test_vocab();
            let path = "skills/channel.dbr";
            let channel = channel_dot_skill(path, direct, 100.0, 0.25, 0.1, &vocab);
            let procs = HashMap::new();
            let ev = test_evaluator(&vocab, vec![channel], &procs);
            let build = build_with(&[path]);
            run_rotation_result(
                &ev,
                &build,
                path,
                &RotationConfig {
                    duration_seconds: 10.0,
                    ..RotationConfig::default()
                },
            )
            .dot_dps
        }

        let no_direct = dot_dps(0.0);
        let large_direct = dot_dps(10_000.0);
        assert!((no_direct - 40.0).abs() < 1e-3, "got {no_direct}");
        assert!(
            (large_direct - no_direct).abs() < 1e-3,
            "DoT changed from {no_direct} to {large_direct} with direct magnitude"
        );
    }

    #[test]
    fn channel_dot_uses_hold_fraction_times_ticks_per_second() {
        let vocab = test_vocab();
        let path = "skills/channel.dbr";
        let channel = channel_dot_skill(path, 25.0, 100.0, 0.25, 0.25, &vocab);
        let interrupter = dmg_skill(
            "skills/interrupter.dbr",
            "Skill_AttackProjectile",
            0.0,
            2.0,
            1.0,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![channel, interrupter], &procs);
        let build = build_with(&[path, "skills/interrupter.dbr"]);
        let result = run_rotation_result(
            &ev,
            &build,
            path,
            &RotationConfig {
                duration_seconds: 10.0,
                priority: vec!["skills/interrupter.dbr".to_string(), path.to_string()],
                ..RotationConfig::default()
            },
        );

        // Five held seconds in a ten-second window at four ticks per second
        // gives two applications per second. A 0.25-second DoT therefore
        // reaches 50% saturation, independent of the 25 direct damage/tick.
        assert!(
            (result.dot_dps - 50.0).abs() < 1e-3,
            "got {}",
            result.dot_dps
        );
        assert!(
            (result.dmg_breakdown[damage::FIRE as usize] - 50.0).abs() < 1e-3,
            "direct per-type rate must be hold fraction x tick rate"
        );
    }

    #[test]
    fn fully_held_single_channel_matches_static_dps() {
        let vocab = test_vocab();
        let path = "skills/channel.dbr";
        let channel = channel_dot_skill(path, 25.0, 100.0, 0.25, 0.25, &vocab);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![channel], &procs);
        let build = build_with(&[path]);
        let target = TargetProfile::default();
        let cfg = CharConfig::default();
        let static_result = ev.evaluate_target(&build, Some(path), &target, &cfg);
        let rotation_result = run_rotation_result(
            &ev,
            &build,
            path,
            &RotationConfig {
                duration_seconds: 10.0,
                ..RotationConfig::default()
            },
        );

        assert!((rotation_result.dot_dps - static_result.dot_dps).abs() < 1e-3);
        assert!((rotation_result.dps - static_result.dps).abs() < 1e-3);
        assert!(
            (rotation_result.dmg_breakdown[damage::FIRE as usize]
                - static_result.dmg_breakdown[damage::FIRE as usize] * static_result.ticks_per_sec)
                .abs()
                < 1e-3
        );
    }

    #[test]
    fn subperfect_channel_waits_for_higher_priority_charge_opportunity() {
        let vocab = test_vocab();
        let high_path = "skills/charged_interrupt.dbr";
        let channel_path = "skills/lower_channel.dbr";
        let mut high = dmg_skill(
            high_path,
            "Skill_AttackProjectile",
            100.0,
            3.0,
            0.1,
            10.0,
            &vocab,
        );
        high.level_stats[0].extend([
            (vocab.get("cooldownCharges").unwrap(), 1.0),
            (vocab.get("cooldownChargeRechargeTime").unwrap(), 5.0),
        ]);
        let mut channel = channel_dot_skill(channel_path, 10.0, 20.0, 0.25, 0.25, &vocab);
        channel.level_stats[0].push((vocab.get("skillManaCost").unwrap(), 3.0));
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![high, channel], &procs);
        let mut build = build_with(&[high_path, channel_path]);
        build.main_skill = Some(high_path.to_string());
        let profile = ExecutionProfile {
            duration_seconds: 12.0,
            cooldown_utilization: 0.5,
            ..ExecutionProfile::default()
        };
        let report = run_rotation(
            &ev,
            &build,
            high_path,
            &RotationConfig::for_profile(profile),
        );
        let high_casts: Vec<f64> = report
            .actions
            .iter()
            .filter(|action| {
                action.kind == ActionKind::Cast && action.skill.as_deref() == Some(high_path)
            })
            .map(|action| action.t)
            .collect();
        let channel_casts: Vec<f64> = report
            .actions
            .iter()
            .filter(|action| {
                action.kind == ActionKind::Cast && action.skill.as_deref() == Some(channel_path)
            })
            .map(|action| action.t)
            .collect();
        let channel_releases: Vec<f64> = report
            .actions
            .iter()
            .filter(|action| {
                action.kind == ActionKind::ChannelRelease
                    && action.skill.as_deref() == Some(channel_path)
            })
            .map(|action| action.t)
            .collect();

        // The higher-priority skill's legacy ready gate is 0.2 s after its
        // first cast, but its 50% opportunity gate and charge pool are not
        // available until 5.2 s. The channel must remain active until then.
        let assert_times = |actual: &[f64], expected: &[f64]| {
            assert_eq!(actual.len(), expected.len());
            for (actual, expected) in actual.iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
            }
        };
        assert_times(&high_casts, &[0.0, 5.2, 10.4]);
        assert_times(&channel_casts, &[0.1, 7.2]);
        assert_times(&channel_releases, &[5.2, 10.4]);
        let held: f64 = channel_casts
            .iter()
            .zip(channel_releases.iter())
            .map(|(start, end)| end - start)
            .sum();
        assert!((held - 8.3).abs() < 1e-6, "held for {held} seconds");
        assert!(report.energy_cost_per_sec > 0.0);
        assert!(
            report.energy_cost_per_sec > high_casts.len() as f64 * 10.0 / 12.0,
            "channel drain must contribute to energy cost"
        );
    }

    #[test]
    fn single_non_channel_dot_rotation_matches_static_dps() {
        let vocab = test_vocab();
        let path = "skills/projectile.dbr";
        let mut skill = dmg_skill(path, "Skill_AttackProjectile", 25.0, 1.0, 0.1, 0.0, &vocab);
        skill.level_stats[0].extend([
            (vocab.get("offensiveSlowFireMin").unwrap(), 100.0),
            (vocab.get("offensiveSlowFireMax").unwrap(), 100.0),
            (vocab.get("offensiveSlowFireDurationMin").unwrap(), 1.0),
        ]);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![skill], &procs);
        let build = build_with(&[path]);
        let target = TargetProfile::default();
        let cfg = CharConfig::default();
        let static_result = ev.evaluate_target(&build, Some(path), &target, &cfg);
        let rotation_result = run_rotation_result(
            &ev,
            &build,
            path,
            &RotationConfig {
                duration_seconds: 10.0,
                ..RotationConfig::default()
            },
        );

        assert!((rotation_result.dot_dps - static_result.dot_dps).abs() < 1e-3);
        assert!((rotation_result.dps - static_result.dps).abs() < 1e-3);
    }

    #[test]
    fn relaxed_scheduler_keeps_filler_dot_proc_and_energy_ledgers() {
        let vocab = test_vocab();
        let main_path = "skills/cooldown_dot.dbr";
        let filler_path = "skills/filler.dbr";
        let mut main = dmg_skill(
            main_path,
            "Skill_AttackProjectile",
            80.0,
            2.0,
            0.2,
            20.0,
            &vocab,
        );
        main.level_stats[0].extend([
            (vocab.get("offensiveSlowFireMin").unwrap(), 60.0),
            (vocab.get("offensiveSlowFireMax").unwrap(), 60.0),
            (vocab.get("offensiveSlowFireDurationMin").unwrap(), 1.0),
        ]);
        let filler = dmg_skill(
            filler_path,
            "Skill_AttackProjectile",
            10.0,
            0.0,
            0.1,
            5.0,
            &vocab,
        );
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let mut procs = HashMap::new();
        procs.insert(
            "devotion/relaxed_proc.dbr".to_string(),
            ProcSkill {
                skill: "devotion/relaxed_proc.dbr".to_string(),
                trigger: ProcTrigger::OnAttack,
                chance: 50.0,
                icd: 0.0,
                duration: 1.0,
                buff_stats: Vec::new(),
                damage_stats: vec![(fire_min, 25.0), (fire_max, 25.0)],
                type_name: "Skill_AttackProjectile".to_string(),
                has_damage: true,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![main, filler], &procs);
        let mut build = build_with(&[main_path, filler_path]);
        build.main_skill = Some(main_path.to_string());
        build.devotions.stars = vec!["devotion/relaxed_proc.dbr".to_string()];
        let profile = ExecutionProfile::preset("relaxed").unwrap();
        let report = run_rotation(
            &ev,
            &build,
            main_path,
            &RotationConfig::for_profile(profile),
        );
        let main_casts = report
            .actions
            .iter()
            .filter(|action| {
                action.kind == ActionKind::Cast && action.skill.as_deref() == Some(main_path)
            })
            .count();
        let filler_casts = report
            .actions
            .iter()
            .filter(|action| {
                action.kind == ActionKind::Cast && action.skill.as_deref() == Some(filler_path)
            })
            .count();
        assert!(main_casts > 0, "the cooldown skill must cast");
        assert!(filler_casts > 0, "the filler must use ready opportunities");
        let main_ledger = report
            .skills
            .iter()
            .find(|skill| skill.path == main_path)
            .unwrap();
        assert!(main_ledger.rate > 0.0);
        assert!(main_ledger.dot > 0.0, "the DoT ledger must be populated");
        let proc = report.procs[0]
            .iter()
            .find(|binding| binding.skill == "devotion/relaxed_proc.dbr")
            .unwrap();
        assert!(proc.trigger_rate > 0.0, "the proc must see stream attacks");
        assert!(proc.damage_dps > 0.0, "the proc ledger must record damage");
        assert!(
            report.energy_cost_per_sec > 0.0,
            "the stream must charge energy"
        );
    }

    /// The two-skill hand-computed fixture:
    /// - A: cooldown 2.0s, cast 0.5s, 200 fire per hit, priority 1.
    /// - B: cooldown 1.5s, cast 0.9s, 100 fire per hit, priority 2.
    ///
    /// Priority [A, B], window 12s. Hand schedule (both skills ready at
    /// t=0; A wins the tie, then they interleave cleanly):
    ///
    /// - A at 0, 2, 4, 6, 8, 10 (6 casts; busy 0.5s each)
    /// - B at 0.5, 2.5, 4.5, 6.5, 8.5, 10.5 (6 casts; busy 0.9s each)
    ///
    /// The actor idles in the 0.4s/0.5s gaps; B's isolated rate (1/1.5)
    /// is unreachable — the actor is occupied every 2.0s — so the
    /// rotation DPS (150 x crit) is below the static sum (200 + 66.7)
    /// of the isolated rates: the occupancy loss is the point of the
    /// scheduler.
    #[test]
    fn two_skill_rotation_matches_hand_computed_schedule() {
        let vocab = test_vocab();
        // Zero mana costs: this fixture pins occupancy interleaving, so
        // energy must never bind under any accounting mode.
        let a = dmg_skill(
            "skills/a.dbr",
            "Skill_AttackProjectile",
            200.0,
            2.0,
            0.5,
            0.0,
            &vocab,
        );
        let b = dmg_skill(
            "skills/b.dbr",
            "Skill_AttackProjectile",
            100.0,
            1.5,
            0.9,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![a, b], &procs);
        let mut build = build_with(&["skills/a.dbr", "skills/b.dbr"]);
        build.main_skill = Some("skills/a.dbr".to_string());
        let rot = RotationConfig {
            duration_seconds: 12.0,
            priority: vec!["skills/a.dbr".to_string(), "skills/b.dbr".to_string()],
            ..RotationConfig::default()
        };
        let report = run_rotation(&ev, &build, "skills/a.dbr", &rot);

        // The hand-computed schedule: exact cast counts and times.
        let casts_a = report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast && a.skill.as_deref() == Some("skills/a.dbr"))
            .count();
        let casts_b = report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast && a.skill.as_deref() == Some("skills/b.dbr"))
            .count();
        assert_eq!(casts_a, 6, "A casts at 0,2,4,6,8,10");
        assert_eq!(casts_b, 6, "B casts at 0.5,2.5,...,10.5");
        for (i, a) in report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast && a.skill.as_deref() == Some("skills/a.dbr"))
            .enumerate()
        {
            assert!((a.t - (i as f64 * 2.0)).abs() < 1e-9, "A at t={}", a.t);
        }

        // Hand-computed DPS: (6 x 200 + 6 x 100) x crit_mult / 12s. The
        // crit multiplier is the standard OA-vs-target-DA formula against
        // the default (zero-DA) target.
        let result = ev.evaluate_target(
            &build,
            Some("skills/a.dbr"),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let crit = damage::crit_mult(result.sheet.oa, 0.0, result.sheet.crit_damage_pct) as f64;
        let expected = (6.0 * 200.0 + 6.0 * 100.0) * crit / 12.0;
        assert!(
            (report.per_target_dps[0] as f64 - expected).abs() < 1e-3,
            "rotation DPS {} vs hand-computed {expected}",
            report.per_target_dps[0]
        );

        // The occupancy loss vs the static sum: A contributes 200 x rate at
        // its isolated rate; B cannot reach 1/1.5 because the actor is
        // busy. The rotation DPS must be strictly below the static sum.
        let static_a = ev.evaluate_target(
            &build,
            Some("skills/a.dbr"),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let static_b = ev.evaluate_target(
            &build,
            Some("skills/b.dbr"),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let static_sum = static_a.dps + static_b.dps;
        assert!(
            report.per_target_dps[0] < static_sum,
            "rotation {} must be below the static isolated-rate sum {static_sum}",
            report.per_target_dps[0]
        );
    }

    #[test]
    fn isolated_perfect_schedules_only_the_selected_main_skill() {
        let vocab = test_vocab();
        let a = dmg_skill(
            "skills/a.dbr",
            "Skill_AttackProjectile",
            200.0,
            2.0,
            0.5,
            0.0,
            &vocab,
        );
        let b = dmg_skill(
            "skills/b.dbr",
            "Skill_AttackProjectile",
            100.0,
            1.5,
            0.5,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![a, b], &procs);
        let mut build = build_with(&["skills/a.dbr", "skills/b.dbr"]);
        build.main_skill = Some("skills/a.dbr".to_string());
        let report = run_rotation(
            &ev,
            &build,
            "skills/a.dbr",
            &RotationConfig::for_profile(ExecutionProfile::preset("isolated-perfect").unwrap()),
        );
        assert!(report.actions.iter().all(|action| {
            action
                .skill
                .as_deref()
                .is_none_or(|skill| skill == "skills/a.dbr")
                || action.kind == ActionKind::FillerAttack
        }));
        // Filler swings are not casts — the isolated profile
        // still schedules only the selected main skill's casts.
        assert!(
            report
                .actions
                .iter()
                .filter(|action| action.kind == ActionKind::Cast)
                .all(|action| action.skill.as_deref() == Some("skills/a.dbr"))
        );
    }

    /// The search-coverage fix ( pet gap): rotation mode keeps the pet
    /// terms out of `result.dps` (the rotation stream DPS) and folds them
    /// into `dps_total` exactly once — the same invariant as the static
    /// mode — so the search-visible objective never drops or double-counts
    /// the summon.
    #[test]
    fn rotation_mode_folds_pet_dps_exactly_once_in_dps_total() {
        let vocab = test_vocab();
        let a = dmg_skill(
            "skills/a.dbr",
            "Skill_AttackProjectile",
            200.0,
            2.0,
            0.5,
            40.0,
            &vocab,
        );
        let spawn = spawn_skill("skills/spawn.dbr", &vocab);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![a, spawn], &procs);
        let mut build = build_with(&["skills/a.dbr", "skills/spawn.dbr"]);
        build.main_skill = Some("skills/a.dbr".to_string());
        let rot = RotationConfig {
            duration_seconds: 12.0,
            priority: vec!["skills/a.dbr".to_string(), "skills/spawn.dbr".to_string()],
            ..RotationConfig::default()
        };
        let cfg = CharConfig::default();
        let mut results = evaluate_rotation_targets(
            &ev,
            &build,
            Some("skills/a.dbr"),
            &[TargetProfile::default()],
            &cfg,
            &rot,
        );
        let result = results.pop().unwrap();
        let pet_sum: f32 = result.pets.iter().map(|p| p.dps).sum();
        assert!(pet_sum > 0.0, "the summon must contribute pet DPS");
        // The rotation stream DPS excludes the pets; dps_total is the
        // rotation DPS plus the pet term exactly once.
        assert!(
            (result.dps_total() - (result.dps + pet_sum)).abs() < 1e-2,
            "dps_total {} must equal rotation dps {} + pets {}",
            result.dps_total(),
            result.dps,
            pet_sum
        );
        let report = result.rotation.expect("rotation report");
        assert!(
            (report.pet_dps[0] - pet_sum).abs() < 1e-2,
            "report pet dps {} must match the pets field {}",
            report.pet_dps[0],
            pet_sum
        );
        // The stream itself carries the summon casts (a cooldown skill), so
        // the rotation is well-formed even though its own damage is zero.
        assert!(
            report.actions.iter().any(|a| {
                a.kind == ActionKind::Cast && a.skill.as_deref() == Some("skills/spawn.dbr")
            }),
            "the rotation must cast the summon"
        );
    }

    /// A single reset skill (q = 0.27, C = 3.0,
    /// a = 0.5758) now rolls its resets per cast on the seeded stream
    /// instead of charging the closed-form interval. The scheduler path
    /// therefore reproduces the isolated model *in distribution*: over
    /// many seeds the achieved mean interval converges to
    /// `q·a + (1-q)·C`, and any single seed is exactly reproducible.
    /// The closed-form remains the static path's default (pinned by the
    /// evaluator's own tests).
    #[test]
    fn reset_rolls_converge_to_the_closed_form_expectation_over_seeds() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            100.0,
            3.0,
            0.5758,
            0.0,
            &vocab,
        );
        let mut passive = empty_skill("skills/passive.dbr");
        passive.type_name = "Skill_Modifier".to_string();
        passive.max_level = 1;
        passive.ultimate = 1;
        let cd_red = vocab.get("skillCooldownReduction").unwrap();
        let chance = vocab.get("skillCooldownReductionChance").unwrap();
        passive.level_stats = vec![vec![(cd_red, 100.0), (chance, 27.0)]];
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main, passive], &procs);
        let mut build = build_with(&["skills/main.dbr", "skills/passive.dbr"]);
        build.main_skill = Some("skills/main.dbr".to_string());

        // The sim derives q from a 27.0 f32 percent and a from the skill's
        // f32 cast_time_seconds; the expectation reproduces that arithmetic.
        let q = (27.0f32 / 100.0) as f64;
        let a = 0.5758f32 as f64;
        let c = 3.0f64;
        let expected_interval = q * a + (1.0 - q) * c;

        let seeds = 32;
        let window = 4000.0 * expected_interval;
        let mut total_mean = 0.0f64;
        let mut first_log: Option<String> = None;
        for seed in 0..seeds {
            let rot = RotationConfig {
                duration_seconds: window,
                rng_seed: 0x1000 + seed,
                ..RotationConfig::default()
            };
            let report = run_rotation(&ev, &build, "skills/main.dbr", &rot);
            let casts: Vec<f64> = report
                .actions
                .iter()
                .filter(|a| a.kind == ActionKind::Cast)
                .map(|a| a.t)
                .collect();
            // One roll per cast: the stream realizes close to the expected
            // number of casts.
            let mean = window / casts.len() as f64;
            total_mean += mean;
            if seed == 0 {
                first_log = Some(format!("{casts:?}"));
            }
            if seed == 1 {
                // Same seed, same schedule bytes (rerun of seed 0's config).
                let rerun = run_rotation(
                    &ev,
                    &build,
                    "skills/main.dbr",
                    &RotationConfig {
                        duration_seconds: window,
                        rng_seed: 0x1000,
                        ..RotationConfig::default()
                    },
                );
                let again: Vec<f64> = rerun
                    .actions
                    .iter()
                    .filter(|act| act.kind == ActionKind::Cast)
                    .map(|act| act.t)
                    .collect();
                assert_eq!(format!("{again:?}"), first_log.as_deref().unwrap());
            }
        }
        let mean_of_means = total_mean / seeds as f64;
        assert!(
            (mean_of_means - expected_interval).abs() < 0.015,
            "mean interval {mean_of_means} vs closed form {expected_interval}"
        );

        // The report carries the simulated accounting next to the closed
        // form (the "report both" contract).
        let report = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: window,
                ..RotationConfig::default()
            },
        );
        let rows = &report.reset_simulation;
        assert_eq!(rows.len(), 1);
        assert!((rows[0].reset_chance - q).abs() < 1e-9);
        assert!((rows[0].expected_interval - expected_interval).abs() < 1e-9);
        assert!(rows[0].deviation().abs() <= 0.05, "seeded default is close");
    }

    /// The reset chance clamps at 95% (60% + 60% passives): the roll uses
    /// the clamped value and the report says so.
    #[test]
    fn reset_chance_clamps_at_95_percent() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            100.0,
            3.0,
            0.5758,
            0.0,
            &vocab,
        );
        let mk_passive = |path: &'static str| {
            let mut p = empty_skill(path);
            p.type_name = "Skill_Modifier".to_string();
            p.max_level = 1;
            p.ultimate = 1;
            let cd_red = vocab.get("skillCooldownReduction").unwrap();
            let chance = vocab.get("skillCooldownReductionChance").unwrap();
            p.level_stats = vec![vec![(cd_red, 100.0), (chance, 60.0)]];
            p
        };
        let procs = HashMap::new();
        let ev = test_evaluator(
            &vocab,
            vec![
                main,
                mk_passive("skills/p1.dbr"),
                mk_passive("skills/p2.dbr"),
            ],
            &procs,
        );
        let mut build = build_with(&["skills/main.dbr", "skills/p1.dbr", "skills/p2.dbr"]);
        build.main_skill = Some("skills/main.dbr".to_string());

        let q = 0.95f64;
        let a = 0.5758f32 as f64;
        let c = 3.0f64;
        let expected_interval = q * a + (1.0 - q) * c;

        let seeds = 16;
        let window = 400.0;
        let mut total_mean = 0.0f64;
        for seed in 0..seeds {
            let report = run_rotation(
                &ev,
                &build,
                "skills/main.dbr",
                &RotationConfig {
                    duration_seconds: window,
                    rng_seed: 0xBEEF + seed,
                    ..RotationConfig::default()
                },
            );
            let rows = &report.reset_simulation;
            assert_eq!(rows.len(), 1);
            assert!(
                (rows[0].reset_chance - q).abs() < 1e-6,
                "q must clamp to 0.95, got {}",
                rows[0].reset_chance
            );
            total_mean += rows[0].achieved_mean_interval;
        }
        let mean_of_means = total_mean / seeds as f64;
        assert!(
            (mean_of_means - expected_interval).abs() < 0.02,
            "clamped mean interval {mean_of_means} vs {expected_interval}"
        );
    }

    /// Charge pools bypass reset rolls entirely (matching the static
    /// path): adding a reset passive to a multi-charge rotation leaves
    /// the schedule byte-identical.
    #[test]
    fn charge_pools_bypass_reset_rolls() {
        let vocab = test_vocab();
        let mut main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            3.0,
            0.1,
            0.0,
            &vocab,
        );
        let charges = vocab.get("cooldownCharges").unwrap();
        let recharge = vocab.get("cooldownChargeRechargeTime").unwrap();
        main.level_stats[0].extend([(charges, 2.0), (recharge, 5.0)]);
        let mut passive = empty_skill("skills/passive.dbr");
        passive.type_name = "Skill_Modifier".to_string();
        passive.max_level = 1;
        passive.ultimate = 1;
        let cd_red = vocab.get("skillCooldownReduction").unwrap();
        let chance = vocab.get("skillCooldownReductionChance").unwrap();
        passive.level_stats = vec![vec![(cd_red, 100.0), (chance, 27.0)]];

        let no_procs_a: HashMap<String, ProcSkill> = HashMap::new();
        let without = test_evaluator(&vocab, vec![main.clone()], &no_procs_a);
        let no_procs: HashMap<String, ProcSkill> = HashMap::new();
        let with = test_evaluator(&vocab, vec![main, passive], &no_procs);
        let build_plain = build_with(&["skills/main.dbr"]);
        let mut build_with_passive = build_with(&["skills/main.dbr", "skills/passive.dbr"]);
        build_with_passive.main_skill = Some("skills/main.dbr".to_string());
        let rot = RotationConfig {
            duration_seconds: 30.0,
            ..RotationConfig::default()
        };
        let plain = run_rotation(&without, &build_plain, "skills/main.dbr", &rot);
        let with_passive = run_rotation(&with, &build_with_passive, "skills/main.dbr", &rot);
        assert_eq!(format!("{plain:?}"), format!("{with_passive:?}"));
        assert!(with_passive.reset_simulation.is_empty());
    }

    #[test]
    fn single_skill_rotation_and_static_evaluation_share_the_leech_contract() {
        let vocab = test_vocab();
        let path = "skills/leech_main.dbr";
        let mut main = dmg_skill(path, "Skill_AttackProjectile", 100.0, 1.0, 0.1, 0.0, &vocab);
        main.level_stats[0].extend([
            (vocab.get("weaponDamagePct").unwrap(), 100.0),
            (vocab.get("offensiveLifeLeechMin").unwrap(), 20.0),
        ]);
        let mut passive = empty_skill("skills/global_leech.dbr");
        passive.type_name = "Skill_Passive".to_string();
        passive.max_level = 1;
        passive.ultimate = 1;
        passive.level_stats = vec![vec![(vocab.get("offensiveLifeLeechMin").unwrap(), 10.0)]];
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main, passive], &procs);
        let mut build = build_with(&[path, "skills/global_leech.dbr"]);
        build.main_skill = Some(path.to_string());
        let cfg = CharConfig::default();
        let target = TargetProfile::default();
        let static_result = ev.evaluate_target(&build, Some(path), &target, &cfg);
        let rotation_result = evaluate_rotation_targets(
            &ev,
            &build,
            Some(path),
            &[target],
            &cfg,
            &RotationConfig {
                duration_seconds: 100.0,
                priority: vec![path.to_string()],
                ..RotationConfig::default()
            },
        )
        .pop()
        .unwrap();

        assert!((static_result.dps - rotation_result.dps).abs() < 1e-3);
        assert!(
            (static_result.leech.health_per_second - rotation_result.leech.health_per_second).abs()
                < 1e-3,
            "static leech {} vs rotation {}",
            static_result.leech.health_per_second,
            rotation_result.leech.health_per_second
        );
        assert!((static_result.leech.health_per_second - 0.30 * static_result.dps).abs() < 1e-3);
        let report = rotation_result.rotation.expect("rotation report");
        assert_eq!(report.skills.len(), 1);
        assert!(
            (report.skills[0].leech_per_sec - rotation_result.leech.health_per_second as f64).abs()
                < 1e-3
        );
    }

    /// Average-rate mode (the legacy integral contract) reproduces the
    /// earlier semantics exactly: the stream keeps casting past
    /// dry-out, the scheduler dry-out equals the burst_seconds verdict
    /// computed on the same result, and every trace sample is the clamped
    /// integral line. This is the comparison anchor that keeps the old
    /// behavior reproducible.
    #[test]
    fn energy_average_rate_mode_matches_the_m6_burst_verdict_exactly() {
        let vocab = test_vocab();
        let mut main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            100.0,
            2.0,
            0.1,
            40.0,
            &vocab,
        );
        // A 250-point mana pool (the skill's stat folds into the character
        // base, giving the sheet energy the pool needs).
        let mana = vocab.get("characterMana").unwrap();
        main.level_stats[0].push((mana, 250.0));
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.main_skill = Some("skills/main.dbr".to_string());
        let rot = RotationConfig {
            duration_seconds: 30.0,
            energy_model: EnergyModel::AverageRate,
            ..RotationConfig::default()
        };
        let target = TargetProfile::default();
        let cfg = CharConfig::default();
        let result =
            evaluate_rotation_targets(&ev, &build, Some("skills/main.dbr"), &[target], &cfg, &rot)
                .pop()
                .unwrap();
        let report = result.rotation.as_ref().unwrap();

        // The stream's cost/sec: 40 per cast at one cast per 2.0s (the
        // 30s window holds 15 casts: 0, 2, ..., 28 — average-rate mode
        // never stops at dry-out).
        let casts = report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .count();
        assert_eq!(casts, 15);
        let cost_per_sec = casts as f64 * 40.0 / 30.0;
        assert!(
            (report.energy_cost_per_sec - cost_per_sec).abs() < 1e-9,
            "stream cost/sec {} vs {cost_per_sec}",
            report.energy_cost_per_sec
        );

        // The verdict on this very result must reproduce the dry-out.
        let constraints = gd_evaluator::quality::BuildConstraints::ascendant();
        let report_m6 = constraints.evaluate(&result);
        assert!(
            (report.dry_out.unwrap() - report_m6.energy.burst_seconds as f64).abs() < 1e-5,
            "scheduler dry-out {:?} vs burst_seconds {}",
            report.dry_out,
            report_m6.energy.burst_seconds
        );
        // The pool is the same integral computes: available/(burn).
        let available = (result.sheet.energy - result.energy_reserved).max(0.0) as f64;
        let burn = report.energy_cost_per_sec - result.sheet.energy_regen as f64;
        assert!(
            (report.dry_out.unwrap() - available / burn).abs() < 1e-9,
            "dry-out equals available/(cost - regen)"
        );
        // Every trace sample is the clamped integral line.
        for s in &report.energy_trace {
            let expected = (available
                + (result.sheet.energy_regen as f64 - report.energy_cost_per_sec) * s.t)
                .max(0.0);
            assert!(
                (s.pool - expected).abs() < 1e-6,
                "trace sample at t={}",
                s.t
            );
        }
    }

    /// Per-cast mode: an unsustainable stream stutters at
    /// dry-out — presses fire only when the pool covers their cost, the
    /// schedule resumes at the exact regeneration instant, and a cost no
    /// window of regeneration can cover stops the stream entirely. The
    /// whole schedule is replayed by hand from the sheet values.
    #[test]
    fn energy_per_cast_mode_stutters_at_dry_out_and_resumes_on_recovery() {
        let vocab = test_vocab();
        let cfg = CharConfig::default();

        /// Hand replay of per-cast accounting: press whenever the
        /// cooldown has elapsed and the pool covers one cast; otherwise
        /// wait the exact regeneration time to afford one.
        fn replay(
            avail: f64,
            regen: f64,
            cost: f64,
            interval: f64,
            window: f64,
            max_casts: usize,
        ) -> Vec<f64> {
            let mut pool = avail;
            let mut now = 0.0f64; // timestamp of `pool`
            let mut ready = 0.0f64; // cooldown gate
            let mut out = Vec::new();
            for _ in 0..(max_casts * 4) {
                if ready >= window || out.len() >= max_casts {
                    break;
                }
                let press = ready.max(now);
                let at_press = (pool + regen * (press - now)).min(avail);
                if at_press + 1e-9 >= cost {
                    out.push(press);
                    pool = at_press - cost;
                    now = press;
                    ready = press + interval;
                } else {
                    // Stutter: the exact moment regeneration covers a cast.
                    let resume = press + (cost - at_press) / regen;
                    if resume >= window {
                        break;
                    }
                    out.push(resume);
                    pool = 0.0;
                    now = resume;
                    ready = resume + interval;
                }
            }
            out
        }

        let run = |cost: f32, cooldown: f32, seconds: f64| -> (BuildResult, Vec<f64>) {
            let main = dmg_skill(
                "skills/main.dbr",
                "Skill_AttackProjectile",
                100.0,
                cooldown,
                0.1,
                cost,
                &vocab,
            );
            let procs = HashMap::new();
            let ev = test_evaluator(&vocab, vec![main], &procs);
            let mut build = build_with(&["skills/main.dbr"]);
            build.main_skill = Some("skills/main.dbr".to_string());
            let result = evaluate_rotation_targets(
                &ev,
                &build,
                Some("skills/main.dbr"),
                &[TargetProfile::default()],
                &cfg,
                &RotationConfig {
                    duration_seconds: seconds,
                    ..RotationConfig::default()
                },
            )
            .pop()
            .unwrap();
            let times = result
                .rotation
                .as_ref()
                .unwrap()
                .actions
                .iter()
                .filter(|a| a.kind == ActionKind::Cast)
                .map(|a| a.t)
                .collect();
            (result, times)
        };

        // A: 40 per cast every 2s against the flat 250 pool and 6.5/s
        // sheet regeneration: sustainable for six presses, then stutter
        // and recovery cycles with exact hand-computable times.
        let (result_a, got_a) = run(40.0, 2.0, 30.0);
        let avail_a = (result_a.sheet.energy - result_a.energy_reserved).max(0.0) as f64;
        assert_eq!(avail_a, 250.0);
        let expected_a = replay(
            avail_a,
            result_a.sheet.energy_regen as f64,
            40.0,
            2.0,
            30.0,
            15,
        );
        assert!(!expected_a.is_empty());
        assert_eq!(got_a.len(), expected_a.len(), "hand replay vs scheduler");
        for (g, w) in got_a.iter().zip(&expected_a) {
            assert!((g - w).abs() < 1e-9, "cast at {g}, hand-computed {w}");
        }
        // The stream must actually stutter (40 x 0.5/s > 6.5/s income).
        assert!(
            got_a.windows(2).any(|w| w[1] - w[0] > 2.0 + 1e-9),
            "no stutter in {got_a:?}"
        );
        // The trace never shows a negative pool.
        for s in result_a.rotation.as_ref().unwrap().energy_trace.iter() {
            assert!(s.pool >= -1e-9, "negative pool at t={}", s.t);
        }

        // B: 500 per cast cannot be paid from 250 + 30 x 6.5 of total
        // income within the window: the stream stops before it starts.
        let (_result_b, got_b) = run(500.0, 2.0, 30.0);
        assert!(
            got_b.is_empty(),
            "a permanently unpayable cast must not fire"
        );
    }

    /// Per-cast mode drains burst windows: a three-charge pool with heavy
    /// costs empties the energy reserve in one back-to-back burst; the
    /// remaining charges then sit ready while the starved stream waits
    /// for regeneration. Average-rate mode of the same stream would fire
    /// every charge on schedule.
    #[test]
    fn energy_per_cast_mode_drains_burst_windows() {
        let vocab = test_vocab();
        let mut main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            3.0,
            0.1,
            120.0,
            &vocab,
        );
        let charges = vocab.get("cooldownCharges").unwrap();
        let recharge = vocab.get("cooldownChargeRechargeTime").unwrap();
        let regen = vocab.get("characterManaRegen").unwrap();
        main.level_stats[0].extend([(charges, 2.0), (recharge, 5.0), (regen, 0.5)]);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);
        let window = 7.0;
        let run = |model| {
            run_rotation_result(
                &ev,
                &build,
                "skills/main.dbr",
                &RotationConfig {
                    duration_seconds: window,
                    energy_model: model,
                    ..RotationConfig::default()
                },
            )
        };
        let fast_result = run(EnergyModel::PerCast);
        let legacy = run(EnergyModel::AverageRate)
            .rotation
            .expect("rotation report");
        let regen_rate = fast_result.sheet.energy_regen as f64;
        let available = (fast_result.sheet.energy - fast_result.energy_reserved).max(0.0) as f64;
        let fast = fast_result.rotation.expect("rotation report");
        let times_of = |r: &RotationReport| {
            r.actions
                .iter()
                .filter(|a| a.kind == ActionKind::Cast)
                .map(|a| a.t)
                .collect::<Vec<f64>>()
        };
        // Legacy average-rate mode ignores the pool entirely: all three
        // charges fire back to back, then again on recharge.
        let legacy_times = times_of(&legacy);
        let want_legacy = [0.0, 0.1, 0.2, 5.0, 5.1, 5.2];
        assert_eq!(legacy_times.len(), want_legacy.len());
        for (got, want) in legacy_times.iter().zip(want_legacy) {
            // The f32 cast time shows up in the schedule (0.1 as f32).
            assert!(
                (got - want).abs() < 1e-6,
                "legacy cast at {got}, want {want}"
            );
        }

        // Per-cast: the 250 pool covers only two bursts (240 spent); the
        // third press cannot be paid and the trickle that follows never
        // rebuilds 120 within the window (~7/s regeneration).
        let times = times_of(&fast);
        assert_eq!(times.len(), 2, "burst then silence, got {times:?}");
        assert!((times[0] - 0.0).abs() < 1e-6 && (times[1] - 0.1).abs() < 1e-6);
        assert!(
            fast.dry_out.is_none(),
            "the residual pool never crosses zero"
        );
        for s in &fast.energy_trace {
            assert!(s.pool >= -1e-9, "negative pool at t={}", s.t);
        }
        // The trace records the drained level after the second press: the
        // residual plus the regeneration that accrued over the (f32-
        // rounded) press interval. The trace is sampled at
        // every decision point including zero-cost filler swings, so the
        // comparison anchors on the sample of the last cast action.
        let expected_last = (available - 120.0 + regen_rate * (times[1] - times[0])) - 120.0;
        let last = fast
            .energy_trace
            .iter()
            .zip(&fast.actions)
            .filter(|(_s, a)| a.kind == ActionKind::Cast)
            .map(|(s, _a)| s)
            .next_back()
            .unwrap();
        assert!(
            (last.pool - expected_last).abs() < 1e-6,
            "post-burst pool {} vs {expected_last}",
            last.pool
        );
    }

    /// When energy never binds (cost/sec under regeneration), per-cast
    /// mode reproduces the average-rate schedule byte-for-byte: the new
    /// default is a pure refinement, not a divergence.
    #[test]
    fn energy_per_cast_mode_is_identical_when_energy_never_binds() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            100.0,
            2.0,
            0.1,
            1.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.main_skill = Some("skills/main.dbr".to_string());
        for seconds in [5.0, 30.0, 61.0] {
            let cheap = |model| {
                run_rotation(
                    &ev,
                    &build,
                    "skills/main.dbr",
                    &RotationConfig {
                        duration_seconds: seconds,
                        energy_model: model,
                        ..RotationConfig::default()
                    },
                )
            };
            let per_cast = cheap(EnergyModel::PerCast);
            let average = cheap(EnergyModel::AverageRate);
            // The schedule is identical; the trace pools are two valid
            // views (live level vs integral line) and may differ.
            let acts = |r: &RotationReport| r.actions.clone();
            assert_eq!(acts(&per_cast), acts(&average));
            assert_eq!(per_cast.dry_out, average.dry_out);
            assert!(per_cast.dry_out.is_none());
        }
    }

    /// Proc binding: the expected trigger rate `p·λ/(1 + p·λ·c)` is
    /// maximized over the stream's skills, and the §8.1 uptime formulas
    /// (cooldown and refreshable) evaluate on the stream values.
    #[test]
    fn proc_binding_maximizes_trigger_rate_and_uptime_matches_81() {
        let vocab = test_vocab();
        let fast = dmg_skill(
            "skills/fast.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let slow = dmg_skill(
            "skills/slow.dbr",
            "Skill_AttackProjectile",
            10.0,
            2.0,
            0.1,
            0.0,
            &vocab,
        );
        let mut procs = HashMap::new();
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let leech = vocab.get("offensiveLifeLeechMin").unwrap();
        procs.insert(
            "devotion/proc1_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/proc1_skill.dbr".to_string(),
                trigger: ProcTrigger::OnAttack,
                chance: 20.0,
                icd: 0.6,
                duration: 3.0,
                buff_stats: Vec::new(),
                damage_stats: vec![(fire_min, 100.0), (fire_max, 100.0), (leech, 15.0)],
                type_name: "Skill_AttackProjectile".to_string(),
                has_damage: true,
                level: 1,
            },
        );
        procs.insert(
            "devotion/proc2_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/proc2_skill.dbr".to_string(),
                trigger: ProcTrigger::OnAttack,
                chance: 20.0,
                icd: 0.0,
                duration: 3.0,
                buff_stats: Vec::new(),
                damage_stats: Vec::new(),
                type_name: "Skill_BuffSelfDuration".to_string(),
                has_damage: false,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![fast, slow], &procs);
        let mut build = build_with(&["skills/fast.dbr", "skills/slow.dbr"]);
        build.devotions.stars = vec![
            "devotion/proc1_skill.dbr".to_string(),
            "devotion/proc2_skill.dbr".to_string(),
        ];
        build.main_skill = Some("skills/fast.dbr".to_string());
        let rot = RotationConfig {
            duration_seconds: 30.0,
            priority: vec!["skills/fast.dbr".to_string(), "skills/slow.dbr".to_string()],
            ..RotationConfig::default()
        };
        let static_result = ev.evaluate_target(
            &build,
            Some("skills/fast.dbr"),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        // Static mode schedules the modeled on-attack stream on the main
        // skill's isolated rate now: the star's direct damage feeds
        // source-aware leech instead of a zero exclusion term.
        assert!(static_result.leech.terms.iter().any(|term| {
            term.damage_source == "devotion/proc1_skill.dbr"
                && term.damage_kind == LeechDamageKind::DevotionProc
                && term.health_per_second > 0.0
        }));
        let report = run_rotation(&ev, &build, "skills/fast.dbr", &rot);
        let table = &report.procs[0];
        assert_eq!(table.len(), 2);

        // Stream rates: fast = 1.0/s (30 casts in 30s), slow = 0.5/s.
        let fast_rate = report
            .skills
            .iter()
            .find(|s| s.path == "skills/fast.dbr")
            .unwrap()
            .rate;
        assert!((fast_rate - 1.0).abs() < 1e-9, "fast rate {fast_rate}");
        // Both procs bind to the faster skill (max expected trigger rate).
        let c1 = table
            .iter()
            .find(|b| b.skill == "devotion/proc1_skill.dbr")
            .unwrap();
        assert_eq!(c1.bound_to.as_deref(), Some("skills/fast.dbr"));
        // p = 0.2, lambda = 1, c = 0.6: trig = 0.2/(1 + 0.12) = 0.1785714.
        assert!(
            (c1.trigger_rate - 0.2 / 1.12).abs() < 1e-6,
            "trigger {}",
            c1.trigger_rate
        );
        // uptime = d/(c + 1/(p·lambda)) = 3/(0.6 + 5) = 0.535714.
        assert!((c1.uptime - 3.0 / 5.6).abs() < 1e-6, "uptime {}", c1.uptime);
        assert_eq!(c1.uptime_formula, "cooldown min(1, d/(c + 1/(p*lambda)))");
        assert!(c1.damage_dps > 0.0);
        assert!(
            (c1.leech.health_per_second as f64 - 0.15 * c1.damage_dps).abs() < 1e-4,
            "modeled devotion proc leech {} vs proc DPS {}",
            c1.leech.health_per_second,
            c1.damage_dps
        );
        assert!(c1.leech.terms.iter().any(|term| {
            term.damage_kind == LeechDamageKind::DevotionProc
                && term.leech_source == "devotion/proc1_skill.dbr"
        }));
        // The ledger records every candidate and the winner's rate:
        // both skills plus the default-attack filler stream.
        assert_eq!(c1.ledger.len(), 3);
        assert!(
            c1.ledger
                .iter()
                .find(|(p, _)| p == "skills/fast.dbr")
                .is_some()
        );
        assert!(
            c1.ledger
                .iter()
                .any(|(p, _)| p == "(default-attack filler)"),
            "the filler swing stream joins the binding ledger"
        );

        // Refreshable (no ICD): trig = p·lambda = 0.2; uptime = 1 - e^-0.6.
        let c2 = table
            .iter()
            .find(|b| b.skill == "devotion/proc2_skill.dbr")
            .unwrap();
        assert!((c2.trigger_rate - 0.2).abs() < 1e-6);
        assert!(
            (c2.uptime - (1.0 - (-0.6f64).exp())).abs() < 1e-6,
            "uptime {}",
            c2.uptime
        );
        assert_eq!(c2.uptime_formula, "refreshable 1 - e^(-p*lambda*d)");
    }

    #[test]
    fn proc_physical_armor_uses_the_post_resistance_hit() {
        let vocab = test_vocab();
        let phys_min = vocab.get("offensivePhysicalMin").unwrap();
        let phys_max = vocab.get("offensivePhysicalMax").unwrap();
        let proc = ProcSkill {
            skill: "devotion/physical_proc_skill.dbr".to_string(),
            trigger: ProcTrigger::OnAttack,
            chance: 100.0,
            icd: 0.0,
            duration: 0.0,
            buff_stats: Vec::new(),
            damage_stats: vec![(phys_min, 1_000.0), (phys_max, 1_000.0)],
            type_name: "Skill_AttackProjectile".to_string(),
            has_damage: true,
            level: 1,
        };
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, Vec::new(), &procs);
        let build = build_with(&[]);
        let sheet = gd_model::charsheet::Sheet::default();
        let mut target = TargetProfile::default();
        target.resists[damage::PHYS as usize] = 50.0;
        target.armor = 400.0;
        target.absorption = 100.0;

        let actual = gd_evaluator::procstream::proc_payload(
            &ev,
            &build,
            &target,
            &vec![0.0; vocab.len()],
            &[],
            &sheet,
            &proc,
        )
        .0;
        let expected = 100.0 * damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
        assert!(
            (actual - expected).abs() < 1e-3,
            "proc dealt {actual} instead of {expected}"
        );
    }

    // ---- the default-attack filler stream ----

    /// The filler fills idle windows with weapon swings at the weapon rate
    /// without delaying a single skill press, and never straddles a
    /// movement pause or the window end.
    #[test]
    fn filler_fills_idle_windows_without_delaying_casts() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            3.0,
            0.5,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);
        let run = |use_filler| {
            run_rotation(
                &ev,
                &build,
                "skills/main.dbr",
                &RotationConfig {
                    duration_seconds: 10.0,
                    use_filler,
                    ..RotationConfig::default()
                },
            )
        };
        let plain = run(false);
        let filled = run(true);
        // The skill presses are identical with and without filler.
        let cast_times = |r: &RotationReport| {
            r.actions
                .iter()
                .filter(|a| a.kind == ActionKind::Cast)
                .map(|a| a.t)
                .collect::<Vec<f64>>()
        };
        assert_eq!(cast_times(&plain), cast_times(&filled), "no press delayed");
        // Idle gaps are [0.5,3) [3.5,6) [6.5,9) [9.5,10); the weapon
        // interval is 1/1.5 = 2/3 s, so floor(2.5/(2/3)) = 3 swings fit in
        // each full gap and none fits in the 0.5 tail.
        let filler_times: Vec<f64> = filled
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::FillerAttack)
            .map(|a| a.t)
            .collect();
        assert_eq!(filler_times.len(), 9, "filler times {filler_times:?}");
        let report = filled.filler.expect("filler summary");
        assert!((report.attacks_per_sec - 0.9).abs() < 1e-9);
        assert_eq!(report.attacks, 9);
        assert!((report.filled_seconds - 6.0).abs() < 1e-9);
        // Every swing ends before the next cast starts (fully inside its
        // window).
        for (i, a) in filled.actions.iter().enumerate() {
            if a.kind != ActionKind::FillerAttack {
                continue;
            }
            let next = filled.actions[i + 1..]
                .iter()
                .find(|later| later.t > a.t)
                .expect("the window end bounds every action");
            assert!(
                a.t + 2.0 / 3.0 <= next.t + 1e-9,
                "swing at {} straddles the next event at {}",
                a.t,
                next.t
            );
        }
    }

    /// `--no-filler` reproduces the pre-change schedule byte-for-byte on a
    /// fixed seed: the action log of the disabled run equals the exact
    /// pre-filler sequence (toggles + casts only).
    #[test]
    fn filler_disabled_reproduces_the_pre_change_schedule_bytes() {
        let vocab = test_vocab();
        let mut main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            2.0,
            0.25,
            40.0,
            &vocab,
        );
        // Reset exercise: a seeded reset roll per cast — the same
        // seed must reproduce the same bytes with and without the filler
        // plan present in the config.
        let chance = vocab.get("skillCooldownReductionChance").unwrap();
        let reduction = vocab.get("skillCooldownReduction").unwrap();
        main.level_stats[0].extend([(chance, 30.0), (reduction, 100.0)]);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main.clone()], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.devotions.stars = Vec::new();
        let rot = |seed, use_filler| RotationConfig {
            duration_seconds: 12.0,
            rng_seed: seed,
            use_filler,
            ..RotationConfig::default()
        };
        let enabled = run_rotation(&ev, &build, "skills/main.dbr", &rot(0xBAD_5EED, true));
        let disabled = run_rotation(&ev, &build, "skills/main.dbr", &rot(0xBAD_5EED, false));
        // The pre-filler contract: toggles and casts only.
        assert!(
            disabled
                .actions
                .iter()
                .all(|a| a.kind != ActionKind::FillerAttack)
        );
        // Same seed: the cast/reset rolls are byte-identical; the filler
        // only inserts additional actions between them.
        let casts = |r: &RotationReport| {
            r.actions
                .iter()
                .filter(|a| a.kind == ActionKind::Cast)
                .map(|a| a.t)
                .collect::<Vec<f64>>()
        };
        assert_eq!(casts(&enabled), casts(&disabled));
        assert!(
            enabled
                .actions
                .iter()
                .any(|a| a.kind == ActionKind::FillerAttack)
        );
    }

    /// An OnAttack proc binds to the filler swing stream when that
    /// maximizes the trigger rate, and its number carries the cadence
    /// assumption (Approximate, never silently modeled).
    #[test]
    fn on_attack_proc_binds_to_the_filler_stream_when_it_maximizes_the_rate() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            4.0,
            0.1,
            0.0,
            &vocab,
        );
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let leech = vocab.get("offensiveLifeLeechMin").unwrap();
        let mut procs = HashMap::new();
        procs.insert(
            "devotion/proc_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/proc_skill.dbr".to_string(),
                trigger: ProcTrigger::OnAttack,
                chance: 20.0,
                icd: 0.0,
                duration: 0.0,
                buff_stats: Vec::new(),
                damage_stats: vec![(fire_min, 100.0), (leech, 15.0)],
                type_name: "Skill_AttackProjectile".to_string(),
                has_damage: true,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.devotions.stars = vec!["devotion/proc_skill.dbr".to_string()];
        let result = run_rotation_result(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 10.0,
                ..RotationConfig::default()
            },
        );
        let report = result.rotation.expect("rotation report");
        let binding = report.procs[0]
            .iter()
            .find(|b| b.skill == "devotion/proc_skill.dbr")
            .expect("the proc binds");
        assert_eq!(binding.bound_to.as_deref(), Some(FILLER_LABEL));
        // The skill presses at 10/4 = 0.25/s cannot beat the ~1.2/s swing
        // stream through the 3.9 s gaps.
        assert!(binding.lambda > 0.9, "lambda {}", binding.lambda);
        assert!(binding.damage_dps > 0.0);
        // The ledger lists both candidates plus the winner.
        assert!(
            binding
                .ledger
                .iter()
                .any(|(p, _)| p == FILLER_LABEL || *p == format!("({FILLER_LABEL})"))
        );
        // The grant-outcome view carries the assumption text.
        let outcomes = proc_outcomes_from_bindings(&report.procs[0]);
        assert!(
            outcomes
                .approximations
                .get("devotion/proc_skill.dbr")
                .is_some_and(|note| note.contains("cadence assumption")),
            "the filler-bound proc cites its cadence assumption"
        );
    }

    /// A granted weapon-pool attack rides the filler mix when the main
    /// skill is not a WPS skill: its DPS share lands in the filler
    /// outcome channel and the grant reports Approximate with the
    /// cadence assumption instead of unsupported.
    #[test]
    fn granted_wps_filler_outcomes_distinguish_positive_zero_and_missing() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            3.0,
            0.5,
            0.0,
            &vocab,
        );
        let wps_chance = vocab.get("skillChanceWeight").unwrap();
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let mut wps = empty_skill("items/crossfire.dbr");
        wps.type_name = "Skill_WPAttack_SkillPool01".to_string();
        wps.max_level = 1;
        wps.ultimate = 1;
        wps.level_stats = vec![vec![
            (wps_chance, 100.0),
            (fire_min, 50.0),
            (fire_max, 50.0),
        ]];
        let mut items = empty_item_db();
        items
            .grants
            .skills
            .insert("items/crossfire.dbr".to_string(), wps.clone());
        // An equipped boots item granting the WPS (the A1 fixture pattern).
        let boots = gd_model::items::Item {
            id: 0,
            path: "records/items/boots.dbr".to_string(),
            type_name: String::new(),
            name: "boots".to_string(),
            slot: gd_model::items::Slot::Feet,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: vec![gd_model::items::ItemGrant {
                skill: "items/crossfire.dbr".to_string(),
                level: gd_model::items::GrantLevel::Fixed(1),
                auto_controller: None,
            }],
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
        let tree = ClassTree {
            id: 0,
            name: "T0".to_string(),
            mastery: empty_skill("mastery0"),
            skills: vec![main],
        };
        let empty = ClassTree {
            id: 1,
            name: "T1".to_string(),
            mastery: empty_skill("mastery1"),
            skills: Vec::new(),
        };
        // Register the boots before the ItemDb is frozen into the
        // evaluator (the db is shared behind a reference).
        items
            .by_path
            .insert(boots.path.clone(), items.items.len() as u32);
        items.items.push(boots);
        let procs = HashMap::new();
        let ev = Evaluator {
            trees: Box::leak(Box::new(vec![tree, empty])),
            items: Box::leak(Box::new(items)),
            vocab: &vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: &procs,
            sets: Box::leak(Box::new(HashMap::<String, SetRecord>::new())),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: gd_evaluator::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        let mut ev = ev;
        ev.build_index();
        let mut build = build_with(&["skills/main.dbr"]);
        build.gear.items.insert(
            gd_model::items::Slot::Feet,
            "records/items/boots.dbr".to_string(),
        );

        let result = run_rotation_result(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 10.0,
                ..RotationConfig::default()
            },
        );
        let report = result.rotation.expect("rotation report");
        let filler_report = report.filler.as_ref().expect("the filler runs");
        assert!(
            filler_report.attacks >= 9,
            "{} attacks",
            filler_report.attacks
        );

        // The grant report: Approximate with the cadence assumption and a
        // positive DPS share.
        let crossfire = result
            .grants
            .iter()
            .find(|g| g.record == "items/crossfire.dbr")
            .expect("crossfire reported");
        match &crossfire.status {
            gd_model::procs::GrantStatus::Approximate(note) => {
                assert!(note.contains("cadence assumption"), "{note}");
                assert!(note.contains("idle windows"), "{note}");
            }
            other => panic!("crossfire must ride the filler stream, got {other:?}"),
        }
        assert!(crossfire.proc_dps.is_some_and(|dps| dps > 0.0));

        // The leech exclusion is gone while the grant is credited.
        assert!(!result.leech.terms.iter().any(
            |term| term.damage_source == "items/crossfire.dbr" && term.health_per_second <= 0.0
        ));
        // And the filler's own ledger line exists with positive DPS.
        let term = report
            .skills
            .iter()
            .find(|t| t.path == FILLER_LABEL)
            .expect("the filler ledger term");
        assert!(term.dps > 0.0 && (term.rate - filler_report.attacks_per_sec).abs() < 1e-9);

        // A valid plan with a 0.6-second window has no idle gap long enough
        // for one default attack (the first cast occupies 0.5 seconds).
        let zero = run_rotation_result(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 0.6,
                ..RotationConfig::default()
            },
        );
        let filler = zero
            .rotation
            .as_ref()
            .and_then(|rotation| rotation.filler.as_ref())
            .expect("valid zero-swing filler stream is explicit");
        assert_eq!(filler.attacks, 0);
        let crossfire = zero
            .grants
            .iter()
            .find(|grant| grant.record == "items/crossfire.dbr")
            .expect("crossfire is reported");
        assert!(
            matches!(crossfire.status, gd_model::procs::GrantStatus::Evaluated),
            "known zero-swing WPS is evaluated: {:?}",
            crossfire.status
        );
        assert_eq!(crossfire.proc_dps, Some(0.0));
        let confidence = gd_evaluator::confidence::ConfidenceReport::new(
            gd_evaluator::confidence::build_confidence_components(
                &ev,
                &build,
                Some("skills/main.dbr"),
                &zero,
            ),
        );
        assert!(
            !confidence.absolute().is_blocking(),
            "the known-zero WPS outcome clears its unsupported confidence block"
        );
        assert!(!zero.leech.terms.iter().any(|term| {
            term.damage_source == "items/crossfire.dbr"
                && term.damage_kind == LeechDamageKind::Unknown
        }));

        // Disabling the plan keeps the outcome unknown and fail-closed.
        let disabled = run_rotation_result(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 0.6,
                use_filler: false,
                ..RotationConfig::default()
            },
        );
        assert!(disabled.rotation.as_ref().unwrap().filler.is_none());
        let crossfire = disabled
            .grants
            .iter()
            .find(|grant| grant.record == "items/crossfire.dbr")
            .expect("crossfire is reported");
        assert!(
            matches!(
                &crossfire.status,
                gd_model::procs::GrantStatus::Unsupported(reason)
                    if reason.contains("no default-attack filler stream")
            ),
            "disabled filler remains unsupported: {:?}",
            crossfire.status
        );
        let gd_model::procs::GrantStatus::Unsupported(reason) = &crossfire.status else {
            unreachable!("unsupported state asserted above");
        };
        assert!(
            !reason.contains("--no-filler"),
            "the reason must not infer which condition removed the stream: {reason}"
        );
        assert_eq!(zero.dps, disabled.dps);
        assert_eq!(zero.sheet_dps, disabled.sheet_dps);
        assert_eq!(zero.dps_total(), disabled.dps_total());
        assert_eq!(
            zero.rotation.as_ref().unwrap().per_target_dps,
            disabled.rotation.as_ref().unwrap().per_target_dps
        );
        assert_eq!(
            zero.leech.direct_damage_per_second,
            disabled.leech.direct_damage_per_second
        );
        assert_eq!(
            zero.leech.health_per_second,
            disabled.leech.health_per_second
        );
        let static_crossfire = ev
            .grant_reports(
                &build,
                false,
                &gd_evaluator::procstream::ProcStreamOutcomes::none(),
            )
            .into_iter()
            .find(|grant| grant.record == "items/crossfire.dbr")
            .expect("crossfire is reported in static mode");
        assert!(matches!(
            &static_crossfire.status,
            gd_model::procs::GrantStatus::Unsupported(reason)
                if reason.contains("static evaluation has no timeline")
        ));

        // A positive filler stream with no outcome row remains unsupported;
        // its leech exclusion also remains explicit.
        let mut missing = gd_evaluator::procstream::ProcStreamOutcomes::none();
        missing.set_filler(gd_evaluator::procstream::FillerStreamOutcomes {
            attacks_per_sec: 1.0,
            dps_by_grant: std::collections::HashMap::new(),
            assumption: "test positive stream".into(),
        });
        let crossfire = ev
            .grant_reports(&build, true, &missing)
            .into_iter()
            .find(|grant| grant.record == "items/crossfire.dbr")
            .expect("crossfire is reported");
        assert!(
            matches!(
                &crossfire.status,
                gd_model::procs::GrantStatus::Unsupported(reason)
                    if reason.contains("no authored weapon-pool chance")
            ),
            "missing positive-stream row remains unsupported: {:?}",
            crossfire.status
        );
        let mut leech = gd_model::leech::LeechReport::default();
        ev.add_unmodeled_item_skill_leech_exclusions(&build, &mut leech, true, &missing);
        assert!(leech.terms.iter().any(|term| {
            term.damage_source == "items/crossfire.dbr"
                && term.damage_kind == LeechDamageKind::Unknown
        }));
    }

    /// On-crit procs use the bound skill's crit rate on the target: the
    /// stream rate times the standard OA-vs-DA crit chance.
    #[test]
    fn on_crit_proc_uses_the_bound_skills_crit_rate() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let mut procs = HashMap::new();
        procs.insert(
            "devotion/crit_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/crit_skill.dbr".to_string(),
                trigger: ProcTrigger::OnCrit,
                chance: 100.0,
                icd: 0.0,
                duration: 0.0,
                buff_stats: Vec::new(),
                damage_stats: Vec::new(),
                type_name: "Skill_BuffSelfDuration".to_string(),
                has_damage: false,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.devotions.stars = vec!["devotion/crit_skill.dbr".to_string()];
        build.main_skill = Some("skills/main.dbr".to_string());
        let report = run_rotation(&ev, &build, "skills/main.dbr", &RotationConfig::default());
        let table = &report.procs[0];
        let b = &table[0];
        assert_eq!(b.bound_to.as_deref(), Some("skills/main.dbr"));
        // The stream rate is 1.0; lambda = rate x crit_chance(OA, DA=0).
        let result = ev.evaluate_target(
            &build,
            Some("skills/main.dbr"),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let crit_chance = damage::crit_chance(result.sheet.oa, 0.0) as f64;
        assert!(
            (b.lambda - crit_chance).abs() < 1e-6,
            "lambda {} vs crit chance {crit_chance}",
            b.lambda
        );
        assert!((b.trigger_rate - crit_chance).abs() < 1e-6);
    }

    // ---- non-attack trigger streams ----

    /// A when-hit star schedules as a defensive side stream: no skill is
    /// bound, lambda is the documented encounter's landed-hit rate rolled
    /// against this character's sheet, and the internal cooldown caps the
    /// expected trigger rate below p·lambda.
    #[test]
    fn when_hit_star_schedules_the_defensive_side_stream() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let mut procs = HashMap::new();
        procs.insert(
            "devotion/whenhit_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/whenhit_skill.dbr".to_string(),
                trigger: ProcTrigger::HitTaken,
                chance: 20.0,
                icd: 3.0,
                duration: 0.0,
                buff_stats: Vec::new(),
                damage_stats: vec![(fire_min, 100.0), (fire_max, 100.0)],
                type_name: "Skill_AttackProjectile".to_string(),
                has_damage: true,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.devotions.stars = vec!["devotion/whenhit_skill.dbr".to_string()];
        build.main_skill = Some("skills/main.dbr".to_string());
        let report = run_rotation(&ev, &build, "skills/main.dbr", &RotationConfig::default());
        let b = &report.procs[0][0];
        assert_eq!(b.trigger, ProcTrigger::HitTaken);
        assert!(
            b.bound_to.is_none(),
            "a defensive stream binds to no rotation skill"
        );
        // Lambda = encounter landed hits/s against this sheet (no dodge on
        // the default fixture): attack_rate x pth(attacker_oa, DA).
        let result =
            run_rotation_result(&ev, &build, "skills/main.dbr", &RotationConfig::default());
        let e = gd_model::procs::EncounterAssumptions::default();
        let hits = e.hits_taken_per_sec(result.sheet.da, result.sheet.dodge_pct);
        assert!((b.lambda - hits).abs() < 1e-9, "{} vs {hits}", b.lambda);
        // The internal cooldown caps the rate: p*l/(1+p*l*3) < p*l.
        let pl = 0.2 * hits;
        assert!((b.trigger_rate - pl / (1.0 + pl * 3.0)).abs() < 1e-9);
        assert!(b.trigger_rate < pl);
        assert!(b.damage_dps > 0.0, "the payload is evaluated");
    }

    /// Block and kill stars read their own event rates off the rate table:
    /// recovery-limited blocks per second and the uniform-clear kill
    /// cadence — distinct streams, each with its ledger row.
    #[test]
    fn block_and_kill_stars_read_their_own_event_rates() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let mut procs = HashMap::new();
        for (name, trigger) in [
            ("block", ProcTrigger::OnBlock),
            ("kill", ProcTrigger::OnKill),
        ] {
            procs.insert(
                format!("devotion/{name}_skill.dbr"),
                ProcSkill {
                    skill: format!("devotion/{name}_skill.dbr"),
                    trigger,
                    chance: 100.0,
                    icd: 0.0,
                    duration: 0.0,
                    buff_stats: Vec::new(),
                    damage_stats: Vec::new(),
                    type_name: "Skill_BuffSelfDuration".to_string(),
                    has_damage: false,
                    level: 1,
                },
            );
        }
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let mut build = build_with(&["skills/main.dbr"]);
        build.devotions.stars = vec![
            "devotion/block_skill.dbr".to_string(),
            "devotion/kill_skill.dbr".to_string(),
        ];
        build.main_skill = Some("skills/main.dbr".to_string());
        let report = run_rotation(&ev, &build, "skills/main.dbr", &RotationConfig::default());
        let table = &report.procs[0];
        let block = table
            .iter()
            .find(|b| b.trigger == ProcTrigger::OnBlock)
            .unwrap();
        let kill = table
            .iter()
            .find(|b| b.trigger == ProcTrigger::OnKill)
            .unwrap();
        let e = gd_model::procs::EncounterAssumptions::default();
        // No shield on the fixture: zero block chance means zero block
        // events, so the stream is not scheduled at all (lambda 0, no
        // fabricated numbers).
        assert!((block.lambda - 0.0).abs() < 1e-9);
        assert_eq!(block.trigger_rate, 0.0);
        assert!(block.damage_dps == 0.0);
        // Kills use the uniform-clear cadence over the default window.
        assert!(
            (kill.lambda - e.kills_per_sec(1.0)).abs() < 1e-9,
            "kill lambda {}",
            kill.lambda
        );
        // The ledger attributes the side stream to its encounter source.
        assert!(
            kill.ledger
                .iter()
                .any(|(p, _)| p.contains("encounter stream"))
        );
    }

    /// A CastBuff proc binds to the scheduled buff-casting skill like an
    /// attack proc binds to its attacker.
    #[test]
    fn cast_buff_proc_binds_the_scheduled_buff_cast() {
        let vocab = test_vocab();
        let mut buff = dmg_skill(
            "skills/buff.dbr",
            "Skill_BuffSelfDuration",
            10.0,
            2.0,
            0.1,
            0.0,
            &vocab,
        );
        let dur = vocab.get("skillActiveDuration").unwrap();
        buff.level_stats[0].push((dur, 4.0));
        let mut procs = HashMap::new();
        procs.insert(
            "devotion/castbuff_skill.dbr".to_string(),
            ProcSkill {
                skill: "devotion/castbuff_skill.dbr".to_string(),
                trigger: ProcTrigger::OnCastBuff,
                chance: 50.0,
                icd: 0.0,
                duration: 0.0,
                buff_stats: Vec::new(),
                damage_stats: Vec::new(),
                type_name: "Skill_BuffSelfDuration".to_string(),
                has_damage: false,
                level: 1,
            },
        );
        let ev = test_evaluator(&vocab, vec![buff], &procs);
        let mut build = build_with(&["skills/buff.dbr"]);
        build.devotions.stars = vec!["devotion/castbuff_skill.dbr".to_string()];
        build.main_skill = Some("skills/buff.dbr".to_string());
        let report = run_rotation(&ev, &build, "skills/buff.dbr", &RotationConfig::default());
        let b = &report.procs[0][0];
        assert_eq!(b.bound_to.as_deref(), Some("skills/buff.dbr"));
        // The buff recasts every 4s over the 30s window -> 8 casts.
        assert!((b.lambda - 8.0 / 30.0).abs() < 1e-9, "lambda {}", b.lambda);
        assert!((b.trigger_rate - 0.5 * b.lambda).abs() < 1e-9);
    }

    /// Movement interruption: with 50% uptime loss (1s pauses every 2s) a
    /// 1s-cooldown skill casts at half its unrestricted rate; the button
    /// rate limit (30/min) caps presses at one per 2s.
    #[test]
    fn movement_uptime_loss_and_button_rate_limit_shape_the_stream() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);

        let unrestrained = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 30.0,
                ..RotationConfig::default()
            },
        );
        let free_casts = unrestrained
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .count();
        assert_eq!(free_casts, 30, "one cast per second");

        // Movement: pauses [1,2), [3,4), ... halve the cast count.
        let moved = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 30.0,
                movement_uptime_loss: 0.5,
                movement_pause_seconds: 1.0,
                ..RotationConfig::default()
            },
        );
        let moved_casts = moved
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .count();
        assert_eq!(moved_casts, 15, "pauses block every other cast");
        assert!(
            moved
                .actions
                .iter()
                .any(|a| a.kind == ActionKind::MovementPause),
            "the log records the pauses"
        );

        // Button rate: 30/min = one press per 2s.
        let limited = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 30.0,
                max_actions_per_minute: Some(30.0),
                ..RotationConfig::default()
            },
        );
        let limited_casts = limited
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .count();
        assert_eq!(limited_casts, 15, "30/min caps presses at one per 2s");
    }

    /// Buff refresh: a duration buff with a cooldown shorter than its
    /// window is re-pressed exactly when the window expires.
    #[test]
    fn buff_refresh_recasts_on_window_expiry() {
        let vocab = test_vocab();
        let mut buff = dmg_skill(
            "skills/buff.dbr",
            "Skill_BuffSelfDuration",
            10.0,
            2.0,
            0.1,
            0.0,
            &vocab,
        );
        let dur = vocab.get("skillActiveDuration").unwrap();
        buff.level_stats[0].push((dur, 4.0));
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![buff], &procs);
        let build = build_with(&["skills/buff.dbr"]);
        let report = run_rotation(
            &ev,
            &build,
            "skills/buff.dbr",
            &RotationConfig {
                duration_seconds: 30.0,
                ..RotationConfig::default()
            },
        );
        let casts: Vec<f64> = report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .map(|a| a.t)
            .collect();
        assert_eq!(casts.len(), 8, "recasts at 0,4,8,...,28");
        for (i, t) in casts.iter().enumerate() {
            assert!((t - i as f64 * 4.0).abs() < 1e-9, "refresh {i} at {t}");
        }
    }

    /// Charges: every skill has 1 base charge and authored `cooldownCharges`
    /// values add to it (engine rule: "By default, every skill has 1
    /// charge"). A skill with +2 authored fires three casts back to back
    /// through its pool, then waits for the per-charge recharges.
    #[test]
    fn charges_allow_back_to_back_casts_then_recharge() {
        let vocab = test_vocab();
        let mut main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            3.0,
            0.1,
            0.0,
            &vocab,
        );
        let charges = vocab.get("cooldownCharges").unwrap();
        let recharge = vocab.get("cooldownChargeRechargeTime").unwrap();
        main.level_stats[0].push((charges, 2.0));
        main.level_stats[0].push((recharge, 5.0));
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);
        let report = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig {
                duration_seconds: 15.0,
                ..RotationConfig::default()
            },
        );
        let casts: Vec<f64> = report
            .actions
            .iter()
            .filter(|a| a.kind == ActionKind::Cast)
            .map(|a| a.t)
            .collect();
        // 3 charges at 0, 0.1, 0.2 (back to back), then recharges at
        // 5.0/5.1/5.2 and 10.0/10.1/10.2.
        let expected = [0.0, 0.1, 0.2, 5.0, 5.1, 5.2, 10.0, 10.1, 10.2];
        assert_eq!(casts.len(), expected.len());
        for (got, want) in casts.iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-6,
                "charge cast at {got}, expected {want}"
            );
        }

        let cast_count = |utilization| {
            let report = run_rotation(
                &ev,
                &build,
                "skills/main.dbr",
                &RotationConfig::for_profile(ExecutionProfile {
                    cooldown_utilization: utilization,
                    duration_seconds: 30.0,
                    ..ExecutionProfile::default()
                }),
            );
            report
                .actions
                .iter()
                .filter(|action| action.kind == ActionKind::Cast)
                .count()
        };
        let at_100 = cast_count(1.0);
        let at_75 = cast_count(0.75);
        let at_50 = cast_count(0.50);
        assert_eq!(at_100, 18);
        assert!(at_75 < at_100 && at_75 > at_50);
        assert!(at_50 > 0);
    }

    /// on the rotation scheduler with installed data (skipped when the
    /// game is absent): the scheduler's charge pool must come from the same
    /// generic dependency machinery as the static rate. Grenado's cast
    /// stream shows the pinned 1/2/2/2/3 charge counts at Ulzuin ranks
    /// 0/1/2/14/15 with large discrete jumps at rank 1 and rank 15, and the
    /// rotation result reports the effective charge count. The per-charge
    /// recharge model is the engine's ("each time the cooldown finishes, a
    /// charge is regained"), so the achieved stream rate exceeds the sheet's
    /// pooled identity while sharing the same charge counts.
    #[test]
    fn scheduler_charge_pool_follows_the_dependency_breakpoints_live_data() {
        let home = std::env::var_os("HOME").expect("HOME set");
        let game_dir = std::path::PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        );
        if !game_dir.join("database/database.arz").is_file() {
            eprintln!("SKIP: Grim Dawn not found under CrossOver");
            return;
        }
        let store = gd_model::store::load_model_store(&game_dir).expect("model store loads");
        let mut vocab = StatVocab::new();
        let trees = gd_model::skills::class_trees(&store, &mut vocab);
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let ulzuin = "records/skills/playerclass02/passive2.dbr";
        let aegis = "records/skills/playerclass09/aegis1.dbr";
        let reprisal = "records/skills/playerclass09/aegis3.dbr";

        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &devotions.constellations,
            star_stats: &devotions.star_stats,
            affinity: &devotions.affinity,
            devotion_names: &devotions.names,
            procs: &devotions.procs,
            sets: &items.sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: gd_evaluator::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let tree_of = |path: &str| -> u8 {
            trees
                .iter()
                .find(|t| t.skills.iter().any(|s| s.path == path))
                .expect("tree")
                .id
        };
        let rot = RotationConfig {
            duration_seconds: 60.0,
            priority: vec![grenado.to_string()],
            ..RotationConfig::default()
        };
        let grenado_casts = |build: &Build, cfg: &CharConfig| -> (u32, f32) {
            let mut results = evaluate_rotation_targets(
                &ev,
                build,
                Some(grenado),
                &[TargetProfile::default()],
                cfg,
                &rot,
            );
            let res = results.pop().unwrap();
            let report = res.rotation.as_ref().expect("rotation report");
            let casts = report
                .actions
                .iter()
                .filter(|a| a.skill.as_deref() == Some(grenado))
                .count() as u32;
            (casts, res.charges)
        };
        for rank in [0u8, 1, 2, 14, 15] {
            let mut b = Build {
                level: 100,
                classes: [tree_of(grenado), 5],
                mastery: [50, 50],
                ..Default::default()
            };
            b.skills.points.insert(grenado.to_string(), 16);
            if rank > 0 {
                b.skills.points.insert(ulzuin.to_string(), rank);
            }
            let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
            let (casts, charges) = grenado_casts(&b, &cfg);
            assert!(
                (charges
                    - match rank {
                        0 => 1.0,
                        1 | 2 | 14 => 2.0,
                        15 => 3.0,
                        _ => unreachable!(),
                    })
                .abs()
                    < 0.01,
                "Ulzuin rank {rank}: rotation charges {}",
                charges
            );
            let want_casts = match rank {
                0 => 24,
                1 | 2 | 14 => 48,
                15 => 72,
                _ => unreachable!(),
            };
            assert_eq!(
                casts, want_casts,
                "Ulzuin rank {rank}: scheduler casts/60s must jump with the charge count"
            );
        }
        // The jumps are discrete: rank 0 -> 1 doubles the stream, rank
        // 14 -> 15 adds another third, and the flat 1..14 band is one
        // stream.
        let count = |rank: u8| {
            let mut b = Build {
                level: 100,
                classes: [tree_of(grenado), 5],
                mastery: [50, 50],
                ..Default::default()
            };
            b.skills.points.insert(grenado.to_string(), 16);
            b.skills.points.insert(ulzuin.to_string(), rank);
            let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
            grenado_casts(&b, &cfg).0
        };
        assert_eq!(count(1), count(2));
        assert_eq!(count(2), count(14));
        assert_eq!(count(15), count(1) + count(1) / 2, "3-charge stream");

        // Aegis of Menhir + Reprisal on the scheduler: the modifier's
        // authored [1 x9, 2 x11] adds to the base 1.
        let rot_aegis = RotationConfig {
            duration_seconds: 60.0,
            priority: vec![aegis.to_string()],
            ..RotationConfig::default()
        };
        let aegis_casts = |rank: u8| -> (u32, f32) {
            let mut b = Build {
                level: 100,
                classes: [tree_of(aegis), 5],
                mastery: [50, 50],
                ..Default::default()
            };
            b.skills.points.insert(aegis.to_string(), 16);
            b.skills.points.insert(reprisal.to_string(), rank);
            let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
            let mut results = evaluate_rotation_targets(
                &ev,
                &b,
                Some(aegis),
                &[TargetProfile::default()],
                &cfg,
                &rot_aegis,
            );
            let res = results.pop().unwrap();
            let report = res.rotation.as_ref().expect("rotation report");
            let casts = report
                .actions
                .iter()
                .filter(|a| a.skill.as_deref() == Some(aegis))
                .count() as u32;
            (casts, res.charges)
        };
        let (_, c0) = aegis_casts(0);
        let (_, c1) = aegis_casts(1);
        let (_, c10) = aegis_casts(10);
        assert!((c0 - 1.0).abs() < 0.01);
        assert!((c1 - 2.0).abs() < 0.01, "Reprisal rank 1: charges {c1}");
        assert!((c10 - 3.0).abs() < 0.01, "Reprisal rank 10: charges {c10}");
    }

    /// regression: the rotation result carries the main skill's
    /// sheet-mode diagnostic line (per-hit x isolated rate) exactly like the
    /// static path — it must never print 0.0 under rotation mode. The
    /// achieved rotation rate stays in `rate`; the sheet identity reports
    /// the isolated `sheet_rate`.
    #[test]
    fn rotation_mode_sheet_line_matches_the_static_sheet_line() {
        let vocab = test_vocab();
        let path = "skills/charge_main.dbr";
        let mut main = dmg_skill(path, "Skill_Targeted", 100.0, 1.5, 0.1, 10.0, &vocab);
        let charges = vocab.get("cooldownCharges").unwrap();
        let recharge = vocab.get("cooldownChargeRechargeTime").unwrap();
        main.level_stats[0].push((charges, 2.0));
        main.level_stats[0].push((recharge, 5.0));
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&[path]);
        let cfg = CharConfig::default();
        let rot = RotationConfig {
            duration_seconds: 15.0,
            ..RotationConfig::default()
        };
        let mut results = evaluate_rotation_targets(
            &ev,
            &build,
            Some(path),
            &[TargetProfile::default()],
            &cfg,
            &rot,
        );
        let res = results.pop().unwrap();
        // The sheet line is the static identity, never 0 under rotation
        // mode.
        assert!(res.sheet_dps > 0.0, "rotation sheet line must not be 0");
        assert!(
            (res.sheet_dps - res.sheet_per_hit * res.sheet_rate).abs() < 1e-2,
            "sheet identity: {} vs {} x {}",
            res.sheet_dps,
            res.sheet_per_hit,
            res.sheet_rate
        );
        let static_result = ev.evaluate_target(&build, Some(path), &TargetProfile::default(), &cfg);
        assert!(
            (res.sheet_dps - static_result.sheet_dps).abs() < 1e-2,
            "rotation sheet {} vs static sheet {}",
            res.sheet_dps,
            static_result.sheet_dps
        );
        assert!(
            (res.sheet_rate - static_result.rate).abs() < 1e-4,
            "rotation sheet_rate {} vs static rate {}",
            res.sheet_rate,
            static_result.rate
        );
    }

    #[test]
    fn execution_profile_utilization_and_delay_shape_one_stream() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);
        let count = |profile: ExecutionProfile| {
            run_rotation(
                &ev,
                &build,
                "skills/main.dbr",
                &RotationConfig::for_profile(profile),
            )
            .actions
            .iter()
            .filter(|action| action.kind == ActionKind::Cast)
            .count()
        };
        let baseline = count(ExecutionProfile::preset("rotation-perfect").unwrap());
        assert_eq!(baseline, 30);
        assert_eq!(
            count(ExecutionProfile {
                cooldown_utilization: 0.5,
                ..ExecutionProfile::preset("rotation-perfect").unwrap()
            }),
            15
        );
        assert_eq!(
            count(ExecutionProfile {
                cooldown_utilization: 0.0,
                ..ExecutionProfile::preset("rotation-perfect").unwrap()
            }),
            0
        );
        let delayed = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig::for_profile(ExecutionProfile {
                duration_seconds: 5.0,
                ready_delay_seconds: 0.25,
                ..ExecutionProfile::preset("rotation-perfect").unwrap()
            }),
        );
        let delayed_casts: Vec<f64> = delayed
            .actions
            .iter()
            .filter(|action| action.kind == ActionKind::Cast)
            .map(|action| action.t)
            .collect();
        assert_eq!(delayed_casts, vec![0.25, 1.5, 2.75, 4.0]);
    }

    #[test]
    fn execution_profile_one_is_exact_legacy_schedule_parity() {
        let vocab = test_vocab();
        let main = dmg_skill(
            "skills/main.dbr",
            "Skill_AttackProjectile",
            10.0,
            1.0,
            0.1,
            0.0,
            &vocab,
        );
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&["skills/main.dbr"]);
        let legacy = run_rotation(&ev, &build, "skills/main.dbr", &RotationConfig::default());
        let typed = run_rotation(
            &ev,
            &build,
            "skills/main.dbr",
            &RotationConfig::for_profile(ExecutionProfile::preset("rotation-perfect").unwrap()),
        );
        let legacy_casts: Vec<f64> = legacy
            .actions
            .iter()
            .filter(|action| action.kind == ActionKind::Cast)
            .map(|action| action.t)
            .collect();
        let typed_casts: Vec<f64> = typed
            .actions
            .iter()
            .filter(|action| action.kind == ActionKind::Cast)
            .map(|action| action.t)
            .collect();
        assert_eq!(legacy_casts, typed_casts);
        assert_eq!(legacy.per_target_dps, typed.per_target_dps);
    }

    #[test]
    fn one_candidate_runs_through_every_named_execution_profile() {
        let vocab = test_vocab();
        let path = "skills/main.dbr";
        let main = dmg_skill(path, "Skill_AttackProjectile", 10.0, 1.0, 0.1, 0.0, &vocab);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&[path]);
        for name in ExecutionProfile::PRESETS {
            let profile = ExecutionProfile::preset(name).unwrap();
            let report = run_rotation(
                &ev,
                &build,
                path,
                &RotationConfig::for_profile(profile.clone()),
            );
            assert_eq!(report.execution_profile, profile);
            assert!(
                report
                    .per_target_dps
                    .first()
                    .is_some_and(|dps| dps.is_finite()),
                "{name} produced non-finite DPS"
            );
            assert!(
                report
                    .actions
                    .iter()
                    .all(|action| action.t <= report.window)
            );
        }
    }

    #[test]
    fn execution_matrix_keeps_each_profile_duration() {
        let vocab = test_vocab();
        let path = "skills/main.dbr";
        let main = dmg_skill(path, "Skill_AttackProjectile", 10.0, 1.0, 0.1, 0.0, &vocab);
        let procs = HashMap::new();
        let ev = test_evaluator(&vocab, vec![main], &procs);
        let build = build_with(&[path]);
        let profiles = [
            ExecutionProfile::preset("burst-5s").unwrap(),
            ExecutionProfile::preset("sustained-60s").unwrap(),
        ];
        let results = evaluate_rotation_execution_matrix(
            &ev,
            &build,
            Some(path),
            &[TargetProfile::default()],
            &profiles,
            &CharConfig::default(),
            &RotationConfig::default(),
        );
        assert_eq!(results.len(), profiles.len());
        assert_eq!(results[0].rotation.as_ref().unwrap().window, 5.0);
        assert_eq!(results[1].rotation.as_ref().unwrap().window, 60.0);
    }

    // ----: item-granted skills in the rotation ----

    /// The test evaluator over an injected item db (grants included).
    fn grant_evaluator<'a>(
        vocab: &'a StatVocab,
        skills: Vec<Skill>,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let tree = ClassTree {
            id: 0,
            name: "T0".to_string(),
            mastery: empty_skill("mastery0"),
            skills,
        };
        let empty = ClassTree {
            id: 1,
            name: "T1".to_string(),
            mastery: empty_skill("mastery1"),
            skills: Vec::new(),
        };
        let mut ev = Evaluator {
            trees: Box::leak(Box::new(vec![tree, empty])),
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::new())),
            star_stats: Box::leak(Box::new(HashMap::new())),
            affinity: Box::leak(Box::new(HashMap::new())),
            devotion_names: Box::leak(Box::new(HashMap::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets: Box::leak(Box::new(HashMap::<String, SetRecord>::new())),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: gd_evaluator::build::StatRefs::default(),
            sheet_refs: charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: HashMap::new(),
            cache: gd_evaluator::cache::EvalCache::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    #[test]
    fn granted_auto_cast_procs_bind_like_devotion_stars() {
        let vocab = test_vocab();
        let main_path = "skills/main.dbr";
        let main = dmg_skill(
            main_path,
            "Skill_AttackProjectile",
            100.0,
            1.0,
            0.2,
            10.0,
            &vocab,
        );
        let proc_path = "skills/item_proc.dbr";
        let mut proc = dmg_skill(
            proc_path,
            "Skill_AttackProjectile",
            300.0,
            0.0,
            0.0,
            0.0,
            &vocab,
        );
        proc.max_level = 1;
        proc.ultimate = 1;
        proc.level_stats = vec![vec![
            (vocab.get("offensiveFireMin").unwrap(), 300.0),
            (vocab.get("offensiveFireMax").unwrap(), 300.0),
            (vocab.get("skillCooldownTime").unwrap(), 0.6),
        ]];
        let mut items = empty_item_db();
        items.grants.skills.insert(proc_path.to_string(), proc);
        items
            .grants
            .damage_flags
            .insert(proc_path.to_string(), true);
        items.grants.controllers.insert(
            "controllers/cast_@enemyonattack_20%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::OnAttack, 20.0),
        );
        let helm = gd_model::items::Item {
            id: 0,
            path: "items/helm.dbr".to_string(),
            type_name: String::new(),
            name: "helm".to_string(),
            slot: gd_model::items::Slot::Head,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: vec![gd_model::items::ItemGrant {
                skill: proc_path.to_string(),
                level: gd_model::items::GrantLevel::Fixed(1),
                auto_controller: Some("controllers/cast_@enemyonattack_20%.dbr".to_string()),
            }],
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
        items.by_path.insert(helm.path.clone(), 0);
        items.items.push(helm);
        let ev = grant_evaluator(&vocab, vec![main], &items);
        let mut build = build_with(&[main_path]);
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "items/helm.dbr".to_string());
        let result = run_rotation_result(
            &ev,
            &build,
            main_path,
            &RotationConfig {
                duration_seconds: 10.0,
                ..RotationConfig::default()
            },
        );
        let rot = result.rotation.as_ref().expect("rotation report");
        let binding = rot
            .procs
            .iter()
            .flatten()
            .find(|b| b.skill == proc_path)
            .expect("the granted proc binds like a devotion star");
        assert_eq!(binding.bound_to.as_deref(), Some(main_path));
        assert!(
            binding.damage_dps > 0.0,
            "the bound granted proc deals damage"
        );
        let report = result
            .grants
            .iter()
            .find(|g| g.record == proc_path)
            .expect("the grant report names the proc");
        assert!(
            matches!(report.status, gd_model::procs::GrantStatus::Evaluated),
            "bound procs are evaluated: {:?}",
            report.status
        );
        assert!(report.proc_dps.is_some_and(|d| d > 0.0));
    }

    #[test]
    fn granted_pressables_enter_the_rotation_schedule() {
        let vocab = test_vocab();
        let main_path = "skills/main.dbr";
        let main = dmg_skill(
            main_path,
            "Skill_AttackProjectile",
            100.0,
            1.0,
            0.2,
            10.0,
            &vocab,
        );
        let press_path = "skills/item_press.dbr";
        let press = dmg_skill(
            press_path,
            "Skill_AttackProjectile",
            250.0,
            3.0,
            0.3,
            15.0,
            &vocab,
        );
        let mut items = empty_item_db();
        items.grants.skills.insert(press_path.to_string(), press);
        let helm = gd_model::items::Item {
            id: 0,
            path: "items/helm.dbr".to_string(),
            type_name: String::new(),
            name: "helm".to_string(),
            slot: gd_model::items::Slot::Head,
            level: 0,
            attribute_scale: 0.0,
            classification: gd_model::items::Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: vec![gd_model::items::ItemGrant {
                skill: press_path.to_string(),
                level: gd_model::items::GrantLevel::Fixed(1),
                auto_controller: None,
            }],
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
        items.by_path.insert(helm.path.clone(), 0);
        items.items.push(helm);
        let ev = grant_evaluator(&vocab, vec![main], &items);
        let mut build = build_with(&[main_path]);
        build
            .gear
            .items
            .insert(gd_model::items::Slot::Head, "items/helm.dbr".to_string());
        let rot = run_rotation(
            &ev,
            &build,
            main_path,
            &RotationConfig {
                duration_seconds: 30.0,
                ..RotationConfig::default()
            },
        );
        let casts = rot
            .actions
            .iter()
            .filter(|a| {
                matches!(a.kind, ActionKind::Cast) && a.skill.as_deref() == Some(press_path)
            })
            .count();
        assert!(
            casts >= 8,
            "the granted pressable casts {casts} times in 30 s"
        );
        assert!(
            rot.skills
                .iter()
                .any(|t| t.path == press_path && t.dps > 0.0),
            "the granted pressable contributes rotation DPS"
        );
    }
}
