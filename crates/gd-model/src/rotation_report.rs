//! The M16 rotation report: the pure-data output types of the rotation
//! scheduler plus the report printer. These live here (not in the
//! scheduler) so `BuildResult` (in `crate::build`) can carry
//! `Option<RotationReport>` without importing the scheduler crate: the
//! report is the shared contract between the scheduler (producer), the
//! evaluator (carrier), and the CLI (consumer).

use crate::execution::ExecutionProfile;
use crate::leech::LeechReport;
use crate::procs::ProcTrigger;

/// One action in the simulated rotation's action log.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    /// Simulated time of the action (seconds from engagement start).
    pub t: f64,
    /// The skill path for cast/hold actions; `None` for movement pauses
    /// and the dry-out marker.
    pub skill: Option<String>,
    pub kind: ActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    /// A cast started (or a channel began holding).
    Cast,
    /// A channel released its hold (higher-priority skill ready, movement
    /// pause, or window end).
    ChannelRelease,
    /// A movement pause began (no casts start during it).
    MovementPause,
    /// A toggle was activated once at engagement start.
    Toggle,
    /// The energy pool hit zero (the M6 dry-out time).
    DryOut,
    /// A default-attack filler swing in an idle window (mechanics family
    /// #4): one weapon attack at the weapon-rate cadence that rolls the
    /// weapon-pool chances (granted WPS included). `skill` carries the
    /// filler's basic-attack record path.
    FillerAttack,
}

/// The default-attack filler stream of one schedule (mechanics family #4):
/// the idle-window attacks woven between the scheduled skills. Target
/// independent; the per-target DPS terms live in the skills ledger under
/// the `"default-attack filler"` path.
#[derive(Debug, Clone)]
pub struct FillerStreamReport {
    /// The filler's attack cadence: one attack every `weapon_aps` interval
    /// (the main-hand attack speed scaled by the sheet's % attack speed).
    pub attacks_per_sec: f64,
    /// Filler attacks executed inside the window.
    pub attacks: u64,
    /// Idle-window seconds the filler filled (the sum of the windows it
    /// was scheduled into; diagnostic — the attacks never straddle a
    /// window boundary).
    pub filled_seconds: f64,
}

/// One point of the energy trace: the M6 integral pool at a decision point.
#[derive(Debug, Clone, PartialEq)]
pub struct EnergySample {
    pub t: f64,
    /// Pool level at `t`: `clamp(available + (regen − cost/sec)·t)`.
    pub pool: f64,
    /// The stream's sustained cost per second.
    pub cost_per_sec: f64,
}

/// One skill's ledger line: its achieved rate in the stream and the damage
/// it contributes.
#[derive(Debug, Clone)]
pub struct SkillDpsTerm {
    pub path: String,
    /// Achieved cast rate (casts per second over the window; channeled
    /// skills report the fraction of the window they held, with `per_cast`
    /// being the channel's damage per held second).
    pub rate: f64,
    /// Expected post-resist, post-crit damage per cast.
    pub per_cast: f64,
    /// Expected post-resist, post-crit DoT damage per second from this
    /// skill's sources at the achieved application rate.
    pub dot: f64,
    /// Sustained DPS contribution over the window.
    pub dps: f64,
    /// Target-specific health returned per second by this skill's eligible
    /// direct-damage terms. DoT and pets report zero.
    pub leech_per_sec: f64,
}

/// One proc's binding decision and its stream-derived expected value.
#[derive(Debug, Clone)]
pub struct ProcBinding {
    /// The allocated proc skill (a devotion `*_skill.dbr` star or an
    /// item-granted auto-cast skill).
    pub skill: String,
    pub trigger: ProcTrigger,
    /// Activation chance per trigger (percent).
    pub chance: f64,
    /// Proc internal cooldown in seconds.
    pub icd: f64,
    /// Buff/debuff window in seconds (0 for instantaneous damage procs).
    pub duration: f64,
    /// The skill the proc is bound to (maximizing the expected trigger
    /// rate); `None` for defensive/incoming triggers, which the rotation
    /// cannot bind.
    pub bound_to: Option<String>,
    /// Raw trigger rate of the bound skill on the stream: attacks, crits,
    /// or hits per second (crits are target-dependent).
    pub lambda: f64,
    /// Expected proc triggers per second: `p·λ / (1 + p·λ·c)` (the renewal
    /// rate with a proc internal cooldown; `p·λ` when there is none).
    pub trigger_rate: f64,
    /// The §8.1 uptime of the proc's effect, evaluated on the stream:
    /// refreshable `1 - e^(-pλd)` when the proc has no internal cooldown,
    /// cooldown `min(1, d/(c + 1/(pλ)))` when it has one. 0 for
    /// instantaneous damage procs (no window to keep up).
    pub uptime: f64,
    /// Which §8.1 formula produced `uptime`.
    pub uptime_formula: &'static str,
    /// Expected damage per second of the proc's own payload:
    /// `trigger_rate × per-trigger damage` (0 for pure buff procs).
    pub damage_dps: f64,
    /// Source-aware player healing from the proc's eligible direct damage.
    /// Its DoT payload is retained as an explicit zero-healing term.
    pub leech: LeechReport,
    /// The binding ledger: every candidate skill and its trigger rate.
    pub ledger: Vec<(String, f64)>,
}

/// One skill's simulated cooldown-reset accounting (mechanics family #6):
/// the scheduler rolls each cast of a reset-bound skill against the
/// seeded stream, and this row reports the realized mean interval next to
/// the closed-form expectation so divergences are visible.
#[derive(Debug, Clone)]
pub struct ResetRateRow {
    /// The reset-bound skill (single-charge, real gate).
    pub path: String,
    /// The clamped per-cast reset chance actually rolled against.
    pub reset_chance: f64,
    /// Closed-form expected interval `q·a + (1−q)·max(C,a)` (the M7
    /// static-path default).
    pub expected_interval: f64,
    /// Achieved mean interval on the stream (`window / casts`).
    pub achieved_mean_interval: f64,
    /// Casts the mean is computed over.
    pub casts: u64,
}

impl ResetRateRow {
    /// Relative deviation of the achieved mean from the closed form.
    pub fn deviation(&self) -> f64 {
        if self.expected_interval <= 0.0 {
            return 0.0;
        }
        (self.achieved_mean_interval - self.expected_interval) / self.expected_interval
    }
}

/// The full rotation report of one build.
#[derive(Debug, Clone)]
pub struct RotationReport {
    /// Typed execution conditions used for this stream.
    pub execution_profile: ExecutionProfile,
    /// Simulated window length in seconds.
    pub window: f64,
    /// Per-target rotation DPS (aligned with the evaluated target list);
    /// the pet terms are carried separately in `pet_dps` (they fold into
    /// the build's total via `BuildResult::dps_total`).
    pub per_target_dps: Vec<f32>,
    /// The action log (casts, holds, pauses, toggles, dry-out).
    pub actions: Vec<Action>,
    /// The energy trace (sampled at every decision point).
    pub energy_trace: Vec<EnergySample>,
    /// Dry-out time (the exact zero crossing of the integral pool — the M6
    /// `burst_seconds` semantics); `None` when the rotation is sustainable.
    pub dry_out: Option<f64>,
    /// Sustained rotation energy cost per second (the M6
    /// `sustained_cost_per_sec` on the stream).
    pub energy_cost_per_sec: f64,
    /// Per-skill ledger lines (rates + DPS terms), including the bound
    /// procs' and pets' aggregate lines.
    pub skills: Vec<SkillDpsTerm>,
    /// Per-target proc binding tables (aligned with the target list).
    pub procs: Vec<Vec<ProcBinding>>,
    /// Per-target pet DPS (M5 model), with the summon uptime each pet's
    /// term was scaled by and how it was derived (rotation ledger cadence,
    /// static default, or permanent-by-data).
    pub pet_dps: Vec<f32>,
    /// One row per modeled pet: its uptime provenance. Empty without pets.
    pub pet_uptime: Vec<PetUptimeRow>,
    /// One row per reset-bound skill (mechanics family #6): the seeded
    /// per-cast reset rolls' achieved mean interval next to the
    /// closed-form expectation. Empty without reset passives.
    pub reset_simulation: Vec<ResetRateRow>,
    /// The default-attack filler stream (mechanics family #4): present
    /// when the schedule wove idle-window weapon attacks (`use_filler`
    /// and a non-weapon-pool main); `None` otherwise.
    pub filler: Option<FillerStreamReport>,
}

/// A pet's summon-uptime factor and where it came from.
#[derive(Debug, Clone)]
pub struct PetUptimeRow {
    pub path: String,
    /// Fraction of the fight window a copy of the pet is alive.
    pub uptime: f32,
    pub source: crate::skills::UptimeSource,
}

/// Print a rotation report: the action log, the per-skill ledger, the
/// energy trace, and the proc binding table.
pub fn print_report(rot: &RotationReport) {
    println!("== rotation ==");
    println!(
        "window {:.2}s  rotation DPS {:.0}  energy_cost {:.2}/s  dry-out {}",
        rot.window,
        rot.per_target_dps.first().copied().unwrap_or(0.0),
        rot.energy_cost_per_sec,
        match rot.dry_out {
            Some(t) => format!("{t:.2}s"),
            None => "none (sustainable)".to_string(),
        }
    );
    let pet_total: f32 = rot.pet_dps.first().copied().unwrap_or(0.0);
    if pet_total > 0.0 {
        // The uptime provenance decides whether the pets line is exact or
        // approximate: permanent summons and rotation-ledger cadences are
        // data-derived; a static default cadence stays an approximation.
        let sources: Vec<&str> = rot
            .pet_uptime
            .iter()
            .map(|row| row.source.label())
            .collect();
        let approximates = rot
            .pet_uptime
            .iter()
            .any(|row| row.source == crate::skills::UptimeSource::StaticCadence);
        let detail = if sources.is_empty() {
            String::new()
        } else {
            format!("; uptime: {}", sources.join(", "))
        };
        println!(
            "pets {}{detail}: {pet_total:.0} DPS",
            if approximates {
                "(approximate)"
            } else {
                "(model)"
            }
        );
    }
    println!("action log ({} actions):", rot.actions.len());
    let mut dry = false;
    for a in &rot.actions {
        match a.kind {
            ActionKind::Cast => {
                let note = if dry { " (dry)" } else { "" };
                println!(
                    "  t={:>7.3}s  cast {}{}",
                    a.t,
                    a.skill.as_deref().unwrap_or("?"),
                    note
                );
            }
            ActionKind::ChannelRelease => println!(
                "  t={:>7.3}s  channel release {}",
                a.t,
                a.skill.as_deref().unwrap_or("?")
            ),
            ActionKind::MovementPause => println!("  t={:>7.3}s  movement pause", a.t),
            ActionKind::Toggle => println!(
                "  t={:>7.3}s  toggle on {}",
                a.t,
                a.skill.as_deref().unwrap_or("?")
            ),
            ActionKind::DryOut => {
                dry = true;
                println!("  t={:>7.3}s  energy dry-out", a.t);
            }
            ActionKind::FillerAttack => {
                println!(
                    "  t={:>7.3}s  default attack {}",
                    a.t,
                    a.skill.as_deref().unwrap_or("basic")
                );
            }
        }
    }
    if let Some(filler) = &rot.filler {
        println!(
            "filler stream (family #4): {} attacks at {:.3}/s across {:.2}s of idle windows",
            filler.attacks, filler.attacks_per_sec, filler.filled_seconds
        );
    }
    println!("per-skill ledger:");
    for term in &rot.skills {
        println!(
            "  {:<46} rate {:>7.3}/s  per_cast {:>9.1}  dot {:>8.1}/s  dps {:>10.1}  leech {:>9.1}/s",
            term.path, term.rate, term.per_cast, term.dot, term.dps, term.leech_per_sec
        );
    }
    if !rot.reset_simulation.is_empty() {
        // Family #6: the simulated reset rolls next to the closed form.
        println!("reset simulation (seeded rolls vs closed-form expectation):");
        for row in &rot.reset_simulation {
            println!(
                "  {:<46} q {:>5.1}%  expected interval {:>7.3}s  achieved mean {:>7.3}s over {} casts",
                row.path,
                row.reset_chance * 100.0,
                row.expected_interval,
                row.achieved_mean_interval,
                row.casts
            );
            if row.casts >= 8 && row.deviation().abs() > 0.05 {
                println!(
                    "    note: achieved mean deviates from the expectation by {:+.1}% (>5%)",
                    row.deviation() * 100.0
                );
            }
        }
    }
    println!("energy trace ({} samples):", rot.energy_trace.len());
    let step = (rot.energy_trace.len() / 8).max(1);
    for (i, e) in rot.energy_trace.iter().enumerate() {
        if i % step == 0 || i + 1 == rot.energy_trace.len() {
            println!(
                "  t={:>7.3}s  pool {:>9.1}  cost {:.2}/s",
                e.t, e.pool, e.cost_per_sec
            );
        }
    }
    if let Some(table) = rot.procs.first() {
        println!(
            "proc binding ({} procs, {} targets):",
            table.len(),
            rot.procs.len()
        );
        for b in table {
            let bound = match &b.bound_to {
                Some(p) => p.clone(),
                None if b.trigger.is_modeled() => "(defensive encounter stream)".to_string(),
                None => "(unmodeled trigger)".to_string(),
            };
            println!(
                "  {:<44} {:>9?} p {:.0}% icd {:.1}s dur {:.1}s -> {}  lambda {:.3}/s  trig {:.4}/s  uptime {:.3} ({})  dps {:.2}  leech {:.2}/s",
                b.skill,
                b.trigger,
                b.chance,
                b.icd,
                b.duration,
                bound,
                b.lambda,
                b.trigger_rate,
                b.uptime,
                b.uptime_formula,
                b.damage_dps,
                b.leech.health_per_second,
            );
            if b.ledger.len() > 1 {
                for (skill, rate) in &b.ledger {
                    println!("      candidate {:<44} trigger rate {:.4}/s", skill, rate);
                }
            }
        }
    }
}
