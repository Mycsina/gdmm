//! Shared auto-cast trigger-stream machinery.
//!
//! One implementation of the per-trigger payload pipeline (moved from the
//! rotation scheduler) and of the expected-frequency rate table serves
//! both evaluation paths: the rotation binder reads its attack-side rates
//! off the simulated stream, and the static path reads them off the main
//! skill's isolated rate plus the documented encounter assumptions
//! ([`gd_model::procs::EncounterAssumptions`]). Defensive families
//! (when-hit, melee/projectile-hit taken, crit-hit taken, block, on-kill)
//! are scheduled in both modes as expected-frequency side streams; their
//! rates carry assumptions and are therefore reported APPROXIMATE, never
//! silently modeled.

use std::collections::HashMap;

use gd_model::build_spec::Build;
use gd_model::charsheet::Sheet;
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::leech::{LeechDamageKind, LeechReport};
use gd_model::procs::{EncounterAssumptions, ProcSkill, ProcTrigger, TriggerRates};
use gd_model::skills::Skill;
use gd_model::vocab::SparseStat;

use crate::build::{Evaluator, LeechRateSource, SkillInputs};

/// A minimal `Skill` for the proc hit pipeline (only `type_name` and
/// `path` are read by `compute_hit` outside debug).
fn dummy_skill(path: String, type_name: String) -> Skill {
    Skill {
        path,
        type_name,
        name: String::new(),
        tier: 0,
        mastery_req: 0,
        max_level: 1,
        ultimate: 1,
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
        pet_bonuses: vec![],
        damage_payload_levels: vec![],
        is_charge_skill: false,
    }
}

/// The proc's `SkillInputs` (flat pools pooled per source, the proc's
/// own % terms, its DoT sources) plus a dummy `Skill` for `compute_hit`'s
/// weapon/type detection.
#[allow(clippy::needless_range_loop)]
pub fn proc_inputs<'a>(ev: &'a Evaluator<'_>, proc: &'a ProcSkill) -> (SkillInputs<'a>, Skill) {
    let r = &ev.refs;
    let mut flat_min = [0.0f32; N_TYPES];
    let mut flat_max = [0.0f32; N_TYPES];
    let mut flat_single = [0.0f32; N_TYPES];
    for t in 0..N_TYPES {
        for &(i, v) in &proc.damage_stats {
            if r.flat_min[t] != u16::MAX && i == r.flat_min[t] {
                flat_min[t] += v;
            } else if r.flat_max[t] != u16::MAX && i == r.flat_max[t] {
                flat_max[t] += v;
            } else if r.flat[t] != u16::MAX && i == r.flat[t] {
                flat_single[t] += v;
            }
        }
        if flat_max[t] <= 0.0 {
            flat_max[t] = flat_min[t];
        }
    }
    // Flat elemental damage splits 1/3 into fire/cold/lightning.
    let at = |idx: u16| -> f32 {
        if idx == u16::MAX {
            0.0
        } else {
            proc.damage_stats
                .iter()
                .filter(|(i, _)| *i == idx)
                .map(|(_, v)| *v)
                .sum()
        }
    };
    for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
        let t = t as usize;
        let mn = at(r.ele_flat_min);
        let mx = at(r.ele_flat_max).max(mn);
        let sg = at(r.ele_flat);
        flat_min[t] += (mn + sg) / 3.0;
        flat_max[t] += (mx + sg) / 3.0;
        flat_single[t] += sg / 3.0;
    }
    // The proc's own % terms (its pct fields and elemental modifier).
    let mut terms = [0.0f32; N_TYPES];
    // A payload pairing offensive{X}Modifier with a non-zero
    // {field}ModifierChance contributes its expected value to the same
    // additive percent pool as ordinary modifiers.
    let mut bonus = [0.0f32; N_TYPES];
    let routing = ev.bonus_routing(&proc.damage_stats);
    for &(i, v) in &proc.damage_stats {
        if let Some(types) = routing.target(i) {
            for &t in types {
                bonus[t as usize] += v * routing.ev_factor(i);
            }
            continue;
        }
        if routing.machinery.contains(&i) {
            continue;
        }
        for t in 0..N_TYPES {
            if r.pct[t] != u16::MAX && i == r.pct[t] {
                terms[t] += v;
            }
        }
    }
    if let Some(ele) = ev.vocab.get("offensiveElementalModifier") {
        let v: f32 = proc
            .damage_stats
            .iter()
            .filter(|(i, _)| *i == ele)
            .map(|(_, v)| *v)
            .sum();
        // A gated elemental modifier was already staged per entry by the
        // scan above; only the bare case folds into the terms here.
        if routing.target(ele).is_none() {
            for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
                terms[t as usize] += v;
            }
        }
    }
    let inputs = SkillInputs {
        level: 1,
        main_skill_stats: &proc.damage_stats,
        stats: proc.damage_stats.clone(),
        terms,
        bonus,
        skill_conversions: Vec::new(),
        item_modifiers: Vec::new(),
        leech_sources: {
            let (pct, chance_pct) = ev.leech_rate_from_stats(&proc.damage_stats, 0.0);
            if pct > 0.0 {
                vec![LeechRateSource {
                    source: proc.skill.clone(),
                    pct,
                    chance_pct,
                }]
            } else {
                Vec::new()
            }
        },
        dot_sources: vec![(proc.skill.clone(), proc.damage_stats.clone())],
        itemmod_flat_min: [0.0; N_TYPES],
        itemmod_flat_max: [0.0; N_TYPES],
        itemmod_flat_single: [0.0; N_TYPES],
        mod_flat_min: [0.0; N_TYPES],
        mod_flat_max: [0.0; N_TYPES],
        mod_flat_single: [0.0; N_TYPES],
        flat_min,
        flat_max,
        flat_single,
    };
    let dummy = dummy_skill(proc.skill.clone(), proc.type_name.clone());
    (inputs, dummy)
}

/// The expected post-resist, post-crit damage of one proc trigger,
/// computed with the evaluator's own hit pipeline (the star's/grant's
/// level stats, the character's % bonuses and gear conversions, target
/// resists/armor). Returns the per-trigger damage, the weapon-effect
/// scale for global ADCTH, and the payload's local leech sources.
pub fn proc_payload(
    ev: &Evaluator<'_>,
    build: &Build,
    target: &TargetProfile,
    base: &[f32],
    min_only: &[f32],
    sheet: &gd_model::charsheet::Sheet,
    proc: &ProcSkill,
) -> (f64, f32, Vec<LeechRateSource>) {
    let (mut inputs, dummy) = proc_inputs(ev, proc);
    // The payload sees the same player-wide expected-value modifier pool as
    // the main hit and the closed-form proc-credit path. Keep it at the
    // payload boundary so each proc receives it exactly once.
    let player_wide = ev.player_wide_skill_bonus(build);
    for t in 0..N_TYPES {
        inputs.bonus[t] += player_wide.bonus[t];
    }
    let gear_convs = ev.gear_conversions(build, true);
    let hit = ev.compute_hit(base, min_only, &inputs, &gear_convs, build, 1, &dummy);
    let rr = ev.compute_rr(base, build, target.freeze_eligible);
    let mut per_trigger = 0.0f64;
    for t in 0..N_TYPES {
        let resist =
            damage::effective_resist(target.resists[t], rr.stack[t], rr.reduced[t], rr.flat[t]);
        let post_resist = hit.hit[t] * (1.0 - resist);
        let mut d = post_resist;
        if t as u8 == damage::PHYS {
            d *= damage::armor_factor_post_resist(
                target.armor,
                target.absorption / 100.0,
                post_resist,
            );
        }
        per_trigger += d as f64;
    }
    let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
    (
        per_trigger * crit,
        hit.weapon_effect_scale,
        inputs.leech_sources,
    )
}

/// The proc's DoT per second at its achieved trigger rate (same-source
/// saturation, mirroring `compute_dot`'s per-source rule).
pub fn proc_dot_dps(
    ev: &Evaluator<'_>,
    build: &Build,
    target: &TargetProfile,
    base: &[f32],
    proc: &ProcSkill,
    trigger_rate: f64,
) -> f64 {
    let (inputs, _) = proc_inputs(ev, proc);
    let rr = ev.compute_rr(base, build, target.freeze_eligible);
    ev.compute_dot(base, &inputs, trigger_rate as f32, target, &rr)
        .iter()
        .sum::<f32>() as f64
}

/// The expected-frequency trigger-rate table of one combat instant.
///
/// Rate provenance (documented inline on every consumer):
/// - attack-side (`attacks_per_sec`, `crit_fraction`): caller-supplied —
///   rotation mode reads the ledger's achieved bound-skill stream, static
///   mode the main skill's isolated rate;
/// - defensive side: the documented default [`EncounterAssumptions`]
///   (midpoint of the ensemble's sustained band) rolled against this
///   character's sheet DA/dodge/block state;
/// - `kills_per_sec`: the uniform-clear assumption over the engagement
///   window;
/// - `buff_casts_per_sec`: caller-supplied (the rotation's buff-cast
///   stream; zero in static mode, which schedules no buff casts).
pub fn trigger_rates(
    sheet: &Sheet,
    target: &TargetProfile,
    attacks_per_sec: f64,
    buff_casts_per_sec: f64,
) -> TriggerRates {
    let e = EncounterAssumptions::default();
    let hits_taken = e.hits_taken_per_sec(sheet.da, sheet.dodge_pct);
    let blocks = e.blocks_per_sec(
        hits_taken,
        sheet.block_chance,
        sheet.block_recovery_reduction_pct,
        sheet.block_recovery_seconds,
    );
    TriggerRates {
        attacks_per_sec,
        // The player's outgoing crit roll vs the target's DA (the same
        // table the main DPS pipeline uses).
        crit_fraction: (damage::crit_chance(sheet.oa, target.da) as f64 / 100.0).clamp(0.0, 1.0),
        hits_taken_per_sec: hits_taken,
        // The encounter splits projectiles from the rest; spells fold into
        // the melee band (documented simplification).
        projectile_hit_share: e.projectile_hit_share.clamp(0.0, 1.0) as f64,
        melee_hit_share: (1.0 - e.projectile_hit_share.clamp(0.0, 1.0)) as f64,
        // Incoming crits use the same OA-vs-DA table with the assumed
        // attacker OA against this character's DA.
        crit_taken_fraction: (damage::crit_chance(e.attacker_oa, sheet.da) as f64 / 100.0)
            .clamp(0.0, 1.0),
        blocks_per_sec: blocks,
        kills_per_sec: e.kills_per_sec(target.pack_size),
        buff_casts_per_sec,
    }
}

/// What the trigger-stream scheduler produced for the granted skills:
/// consumed by `grant_reports` so each report row can distinguish an
/// evaluated stream from a rate-assumption stream from an unsupported one.
#[derive(Debug, Clone, Default)]
pub struct ProcStreamOutcomes {
    /// Granted-skill record path -> modeled trigger-stream DPS.
    pub dps: HashMap<String, f64>,
    /// Granted-skill record path -> the documented rate assumption behind
    /// its number (present = APPROXIMATE, absent + DPS present = Modeled).
    pub approximations: HashMap<String, String>,
    /// The default-attack filler stream: present when a valid rotation
    /// filler plan and simulator stream exist, including a stream with zero
    /// executed swings. `None` on static paths or when no plan exists.
    pub filler: Option<FillerStreamOutcomes>,
}

/// The scheduler's default-attack filler accounting for the weapon-pool
/// grants: each granted WPS's share of the filler
/// mix's DPS at the achieved cadence, next to the cadence assumption that
/// drives it.
#[derive(Debug, Clone)]
pub struct FillerStreamOutcomes {
    /// Achieved filler cadence on the simulated stream (attacks/s).
    pub attacks_per_sec: f64,
    /// Granted WPS record path -> its mix-weighted direct DPS share of
    /// the filler stream (post-target, post-crit). Allocated tree WPS
    /// skills and the basic attack are not grants; their shares stay out
    /// of this map (they surface through the rotation ledger term).
    pub dps_by_grant: HashMap<String, f64>,
    /// The documented cadence assumption text (cited by every report row
    /// and confidence component built from this stream).
    pub assumption: String,
}

impl ProcStreamOutcomes {
    pub fn none() -> Self {
        Self::default()
    }

    /// Insert one modeled outcome; `assumption` names the rate assumption
    /// when the numbers ride on one (defensive families), `None` when the
    /// rate is data/ledger-derived (action-stream bindings).
    pub fn insert(&mut self, skill: &str, dps: f64, assumption: Option<String>) {
        self.dps.insert(skill.to_string(), dps);
        if let Some(text) = assumption {
            self.approximations.insert(skill.to_string(), text);
        }
    }

    /// Attach the default-attack filler accounting.
    pub fn set_filler(&mut self, filler: FillerStreamOutcomes) {
        self.filler = Some(filler);
    }
}

/// The scheduled trigger streams of one evaluation target: the modeled
/// DPS total, every contributing term attributed to its proc record
/// (stars and grants alike), and the granted-skill view for the reports.
#[derive(Debug, Clone, Default)]
pub struct TriggerStreamSummary {
    /// Modeled DPS total (stars + grants).
    pub total_dps: f64,
    /// Proc record path -> modeled trigger-stream DPS (damage-bearing
    /// terms only).
    pub terms: Vec<(String, f64)>,
    /// The granted-skill view consumed by `grant_reports`.
    pub grants: ProcStreamOutcomes,
}

/// One modeled or explicitly unmodeled trigger-stream term.
struct StreamTerm {
    trigger_rate: f64,
    dps: f64,
    assumption: Option<String>,
}

impl Evaluator<'_> {
    /// Schedule the STATIC trigger streams for one target: every allocated
    /// devotion star and item-granted auto-cast proc. Attack triggers read
    /// the main skill's isolated rate (approximation — no achieved stream
    /// exists), defensive triggers the documented encounter assumptions,
    /// threshold/equip triggers stay unmodeled with their precise reasons.
    /// Damage procs contribute `trigger_rate × per-trigger damage` through
    /// the shared payload pipeline; eligible direct damage joins the leech
    /// report.
    ///
    /// Returns the modeled DPS total (stars + grants; the caller folds it
    /// into the target's `dps`), the per-term attribution for ledgers, and
    /// the grant outcomes for `grant_reports`.
    #[allow(clippy::too_many_arguments)]
    pub fn static_trigger_stream(
        &self,
        build: &Build,
        target: &TargetProfile,
        base: &[f32],
        min_only: &[f32],
        sheet: &Sheet,
        main_rate: f32,
        leech: &mut LeechReport,
    ) -> TriggerStreamSummary {
        let mut rates = trigger_rates(sheet, target, main_rate as f64, 0.0);
        // Static evaluation schedules no buff casts: CastBuff stays
        // unsupported here even though rotation mode models it.
        rates.buff_casts_per_sec = 0.0;
        let mut summary = TriggerStreamSummary::default();

        let stars = self.allocated_stars(build);
        let grants = self.resolved_grants(build);
        let grant_procs: Vec<(String, ProcSkill)> = grants
            .iter()
            .filter(|g| matches!(g.class, gd_model::procs::GrantClass::AutoProc))
            .filter_map(|g| self.grant_proc(g).map(|p| (g.skill.clone(), p)))
            .collect();

        for (star, proc) in &stars {
            self.schedule_static(
                star,
                proc,
                false,
                &rates,
                build,
                target,
                base,
                min_only,
                sheet,
                &mut summary,
                leech,
            );
        }
        for (skill_key, proc) in &grant_procs {
            self.schedule_static(
                skill_key,
                proc,
                true,
                &rates,
                build,
                target,
                base,
                min_only,
                sheet,
                &mut summary,
                leech,
            );
        }
        summary.total_dps = summary.terms.iter().map(|(_, dps)| *dps).sum();
        summary
    }

    /// Schedule one proc on the static streams (or record its precise gap).
    /// Attributes the term into the summary; grants additionally land in
    /// `summary.grants` for the report layer.
    #[allow(clippy::too_many_arguments)]
    fn schedule_static(
        &self,
        skill_key: &str,
        proc: &ProcSkill,
        is_grant: bool,
        rates: &TriggerRates,
        build: &Build,
        target: &TargetProfile,
        base: &[f32],
        min_only: &[f32],
        sheet: &Sheet,
        summary: &mut TriggerStreamSummary,
        leech: &mut LeechReport,
    ) {
        let out = &mut summary.grants;
        let term = self.static_term(proc, rates, build, target, base, min_only, sheet);
        match term {
            Some(term) => {
                if is_grant {
                    if proc.has_damage {
                        out.insert(skill_key, term.dps, term.assumption);
                    } else {
                        // A pure buff/debuff payload contributes no DPS
                        // here (payload folding happens in the
                        // uptime-weighted fold);
                        // report the stream as evaluated on its assumption
                        // so nothing prints as silently zero.
                        out.insert(skill_key, 0.0, term.assumption);
                    }
                }
                if term.dps > 0.0 {
                    summary.terms.push((skill_key.to_string(), term.dps));
                    let (per_trigger, weapon_effect_scale, local_sources) =
                        proc_payload(self, build, target, base, min_only, sheet, proc);
                    let trigger_rate = term.trigger_rate;
                    let direct = (trigger_rate * per_trigger) as f32;
                    let report = self.leech_report_for_direct(
                        base,
                        build,
                        &proc.skill,
                        LeechDamageKind::DevotionProc,
                        direct,
                        weapon_effect_scale,
                        &local_sources,
                    );
                    leech.merge(report);
                    let dot = proc_dot_dps(self, build, target, base, proc, trigger_rate) as f32;
                    if dot > 0.0 {
                        leech.add_exclusion(
                            &proc.skill,
                            LeechDamageKind::DamageOverTime,
                            dot,
                            "damage over time cannot trigger ADCTH",
                        );
                    }
                }
            }
            None => {
                let reason = Self::static_gap_reason(proc.trigger);
                if proc.has_damage {
                    leech.add_exclusion(skill_key, LeechDamageKind::Unknown, 0.0, reason);
                }
            }
        }
    }

    /// One static-mode scheduling decision for a single proc: `None` when
    /// the trigger has no grounding in this mode (the reason is available
    /// from [`Self::static_gap_reason`]).
    #[allow(clippy::too_many_arguments)]
    fn static_term(
        &self,
        proc: &ProcSkill,
        rates: &TriggerRates,
        build: &Build,
        target: &TargetProfile,
        base: &[f32],
        min_only: &[f32],
        sheet: &Sheet,
    ) -> Option<StreamTerm> {
        let p = proc.chance as f64 / 100.0;
        let (lambda, assumption): (f64, Option<String>) = match proc.trigger {
            ProcTrigger::OnAttack | ProcTrigger::OnCrit => {
                let mut l = rates.attacks_per_sec;
                let mut note = format!(
                    "static approximation: assumes the main skill's isolated rate \
                     {:.3}/s",
                    rates.attacks_per_sec
                );
                if proc.trigger == ProcTrigger::OnCrit {
                    l *= rates.crit_fraction;
                    note.push_str(&format!(
                        " x crit chance {:.1}%",
                        rates.crit_fraction * 100.0
                    ));
                }
                (l, Some(note))
            }
            ProcTrigger::OnCastBuff => return None,
            t if t.is_modeled_defensive() => {
                let l = t.event_rate(rates)?;
                (
                    l,
                    Some(format!(
                        "rate assumption: {} at {l:.3}/s from the documented default \
                         encounter (attacker OA {}, {:.2} attacks/s, {:.0}% projectiles)",
                        t.label(),
                        EncounterAssumptions::default().attacker_oa,
                        EncounterAssumptions::default().attacker_attacks_per_sec,
                        EncounterAssumptions::default().projectile_hit_share * 100.0,
                    )),
                )
            }
            _ => return None,
        };
        let trigger_rate = gd_model::procs::renewal_trigger_rate(p, lambda, proc.icd as f64);
        let dps = if proc.has_damage && trigger_rate > 0.0 {
            let (per_trigger, _, _) =
                proc_payload(self, build, target, base, min_only, sheet, proc);
            let dot = proc_dot_dps(self, build, target, base, proc, trigger_rate);
            trigger_rate * per_trigger + dot
        } else {
            0.0
        };
        Some(StreamTerm {
            trigger_rate,
            dps,
            assumption,
        })
    }

    /// The precise per-family reason a trigger is not scheduled in static
    /// mode (mode-specific gaps beyond the model-wide ones).
    fn static_gap_reason(trigger: ProcTrigger) -> &'static str {
        match trigger {
            ProcTrigger::OnCastBuff => {
                "on-buff-cast trigger: static evaluation schedules no buff casts; \
                 rotation mode binds the buff-cast stream"
            }
            t => t.unsupported_reason().unwrap_or("unmodeled trigger"),
        }
    }

    /// Allocated devotion-star procs (constellation layout resolved).
    /// Crate-visible: the score-path proc credit plan shares the same
    /// star resolution as the static scheduler.
    pub(crate) fn allocated_stars(&self, build: &Build) -> Vec<(String, ProcSkill)> {
        let allocated: Vec<String> = if build.devotions.stars.is_empty() {
            build
                .devotions
                .constellations
                .iter()
                .flat_map(|c| {
                    self.constellations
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
        allocated
            .into_iter()
            .filter_map(|star| self.procs.get(&star).cloned().map(|p| (star, p)))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Uptime-weighted proc-carried buff/debuff folds.
//
// A modeled trigger stream can carry character stats (+X% damage, +OA,
// attack speed) or enemy debuffs (-X% resist). Its payload contributes to
// the combat base, weighted by the §8.1 uptime of its authored window.
// The rotation path weights at ledger uptimes. The static path weights at
// the documented default rates. Both report provenance per term.
//
// Dedupe-by-construction against the damage pipeline (the guard rail): the
// payload pipeline (`proc_payload`/`proc_dot_dps`) consumes a proc's
// damage-pool fields per trigger; the fold consumes the complement. For
// attack-bearing payloads the fold excludes exactly the pool-consumed fields
// (per-type flats, elemental flats, weaponDamagePct, DoT min/max); for pure
// stat procs the pipeline consumes nothing, so everything folds.
// ---------------------------------------------------------------------------

/// Which combat stream a payload's stats touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// Self-buff window: stats join the player base while active.
    PlayerBuff,
    /// Enemy-debuff window: RR-mappable fields join the enemy-resist
    /// reduction families while active.
    EnemyDebuff,
}

/// One folded (or explicitly skipped) payload term with its provenance.
#[derive(Debug, Clone)]
pub struct BuffFoldTerm {
    /// The proc's skill record path (devotion star or item-granted skill).
    pub skill: String,
    pub trigger: ProcTrigger,
    /// Which stream the folded stats touch (`None` when skipped).
    pub kind: Option<PayloadKind>,
    /// The §8.1 uptime that weighted this term (0 for skipped terms).
    pub uptime: f64,
    /// Which §8.1 formula produced the uptime.
    pub formula: &'static str,
    /// This term's weighted contribution in base indices. Enemy-debuff
    /// negatives are translated onto their `offensive{Type}ReductionPercent`
    /// stack-family indices (the same family `compute_rr` assigns to negative
    /// `defensive{Type}` on allocated skill records), so the shared base never
    /// mixes enemy resists into the player sheet.
    pub stats: Vec<SparseStat>,
    /// The precise reason when nothing was folded.
    pub skipped_reason: Option<String>,
}

/// The aggregate fold over every modeled proc payload: Σ of the term stats
/// plus the per-term provenance for reports and confidence wiring.
#[derive(Debug, Clone, Default)]
pub struct BuffFold {
    pub terms: Vec<BuffFoldTerm>,
    /// Σ of all term stats, sorted by index (empty when nothing folds).
    pub stats: Vec<SparseStat>,
    /// The min-only mirror of the fold (fixed flat-min contributions of
    /// buff payloads, same value-based rule as `accumulate_min_only`).
    pub min_stats: Vec<SparseStat>,
}

/// The user-facing provenance row of one folded payload term (carried on
/// [`crate::build::BuildResult::proc_buffs`]). `modeled` distinguishes the
/// data-driven folds (rotation-ledger uptimes on action-bound streams) from
/// assumption-driven folds (static isolated-rate / encounter-rate uptimes);
/// the confidence layer maps it to Modeled/Approximate — never silence.
#[derive(Debug, Clone)]
pub struct ProcBuffTermReport {
    pub skill: String,
    pub trigger: ProcTrigger,
    pub kind: Option<PayloadKind>,
    pub uptime: f64,
    pub formula: &'static str,
    pub modeled: bool,
    /// Provenance text: which stream produced the uptime.
    pub note: String,
    /// Folded field names with their weighted values (empty for skips).
    pub stats: Vec<(String, f32)>,
    /// The precise reason when nothing folded.
    pub skipped_reason: Option<String>,
}

impl Evaluator<'_> {
    /// Convert a fold into report rows. `modeled` marks rotation-mode
    /// ledger-derived uptimes; static mode passes `false` (its uptimes ride
    /// on documented rate assumptions).
    pub fn buff_fold_report(
        &self,
        fold: &BuffFold,
        modeled: bool,
        note: &str,
    ) -> Vec<ProcBuffTermReport> {
        fold.terms
            .iter()
            .map(|t| ProcBuffTermReport {
                stats: t
                    .stats
                    .iter()
                    .map(|&(i, v)| (self.vocab.name(i).to_string(), v))
                    .collect(),
                skill: t.skill.clone(),
                trigger: t.trigger,
                kind: t.kind,
                uptime: t.uptime,
                formula: t.formula,
                modeled,
                note: note.to_string(),
                skipped_reason: t.skipped_reason.clone(),
            })
            .collect()
    }
}

impl BuffFold {
    /// Whether any stat actually folded (skipped terms don't count).
    pub fn has_stats(&self) -> bool {
        !self.stats.is_empty()
    }

    /// The combat-base vectors: `base`/`min_only` plus every folded term.
    /// Callers only pay the allocation when the build carries payloads.
    pub fn combat_vectors(&self, base: &[f32], min_only: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut b = base.to_vec();
        let mut m = min_only.to_vec();
        for &(i, v) in &self.stats {
            b[i as usize] += v;
        }
        for &(i, v) in &self.min_stats {
            m[i as usize] += v;
        }
        (b, m)
    }
}

/// Classify a proc's payload and name the choice inline (scope rule: every
/// duration/semantics decision is documented at the decision site).
///
/// - `SkillBuff_Debuf` / `SkillBuff_Contageous` templates and any payload
///   carrying `debufSkill` are enemy-targeted windows: only RR-mappable
///   fields are consumed, everything else stays unmodeled with the reason.
///   Their authored `skillActiveDuration` is the debuff window on the target.
/// - `Skill_Buff*` / `SkillBuff_Passive` templates are self-buff windows:
///   the authored `skillActiveDuration` is the player buff window and all
///   non-damage-pool stats join the base while active.
/// - Everything else (attack/targeted/pet templates) carries no stat window:
///   their authored duration fields describe projectile or pet lifetimes, so
///   nothing folds even when a duration parses.
fn classify_payload(proc: &ProcSkill, debuf_skill_idx: u16) -> Result<PayloadKind, &'static str> {
    let has_debuf_flag = proc
        .damage_stats
        .iter()
        .chain(proc.buff_stats.iter())
        .any(|&(i, v)| v > 0.0 && i == debuf_skill_idx);
    if proc.type_name.starts_with("SkillBuff_Debuf")
        || proc.type_name.starts_with("SkillBuff_Contageous")
        || has_debuf_flag
    {
        return Ok(PayloadKind::EnemyDebuff);
    }
    if proc.type_name.starts_with("Skill_Buff") || proc.type_name.starts_with("SkillBuff_Passive") {
        return Ok(PayloadKind::PlayerBuff);
    }
    if proc.duration > 0.0 {
        return Err(
            "attack-template proc: the authored duration describes the projectile/\
             pet lifetime, not a stat window; nothing folds",
        );
    }
    Err("instant damage proc: no stat window")
}

impl Evaluator<'_> {
    /// Build the fold from (proc, uptime) pairs. Every modeled trigger
    /// stream contributes its payload weighted by the §8.1 uptime of its
    /// authored window; unmodeled payloads contribute an explicit skip term
    /// with the reason instead of silence.
    pub fn fold_proc_payloads(&self, procs: &[(ProcSkill, f64, &'static str)]) -> BuffFold {
        let debuf_skill_idx = self.vocab.get("debufSkill").unwrap_or(u16::MAX);
        let r = &self.refs;
        // The dedicated per-type proc-debuff slots (see
        // `gd_model::procs::PROC_RR_FIELDS`): the fold translates enemy
        // `-X% defensive{Type}` values onto them so the shared player base
        // never mixes enemy resists into the player sheet, while
        // `compute_rr`'s existing negative-value branch consumes them.
        let rr_stack_idx =
            |t: u8| -> Option<u16> { self.vocab.get(gd_model::procs::PROC_RR_FIELDS[t as usize]) };
        // Engine-mechanics fields that describe the proc/buff machinery
        // itself. They are interned like any field but never read from the
        // base; folding them would only pollute provenance, so they stay out.
        let engine_fields: std::collections::HashSet<u16> = [
            "debufSkill",
            "skillMaxLevel",
            "skillUltimateLevel",
            "skillActiveDuration",
            "skillCooldownTime",
            "instantCast",
            "cameraShakeAmplitude",
            "cameraShakeDurationSecs",
            "skillTargetRadius",
            "skillTargetNumber",
            "skillTargetInterval",
            "expansionTime",
            "skillManaPercent",
            "projectileExplosionRadius",
            "skillProjectileMaximumNumber",
            "pointBlank",
            "ragDollAmplification",
            "contagionInterval",
            "contagionLimit",
            "contagionMaxSpread",
            "contagionRadius",
        ]
        .iter()
        .filter_map(|&n| self.vocab.get(n))
        .collect();
        // The per-trigger damage-pool fields the payload pipeline consumes:
        // excluded from attack-bearing payloads so a stat never enters both
        // the per-trigger pipeline and the uptime-weighted base.
        let is_pool_field = |i: u16| -> bool {
            if i == r.weapon_damage_pct {
                return true;
            }
            for t in 0..N_TYPES {
                if i == r.flat_min[t]
                    || i == r.flat_max[t]
                    || i == r.flat[t]
                    || i == r.dot_min[t]
                    || i == r.dot_max[t]
                {
                    return true;
                }
            }
            i == r.ele_flat_min || i == r.ele_flat_max
        };

        let mut fold = BuffFold::default();
        for (proc, uptime, formula) in procs {
            let kind = classify_payload(proc, debuf_skill_idx);
            let Ok(kind) = kind else {
                fold.terms.push(BuffFoldTerm {
                    skill: proc.skill.clone(),
                    trigger: proc.trigger,
                    kind: None,
                    uptime: 0.0,
                    formula,
                    stats: Vec::new(),
                    skipped_reason: Some(kind.unwrap_err().to_string()),
                });
                continue;
            };
            let w = *uptime as f32;
            let mut term_stats: Vec<SparseStat> = Vec::new();
            match kind {
                PayloadKind::PlayerBuff => {
                    // All non-engine, non-pool fields join the player base
                    // while active. Pool fields only exist on attack-bearing
                    // payloads; a pure stat proc's flats are the buff's own
                    // global grant.
                    let exclude_pool = proc.has_damage;
                    let authored: Vec<SparseStat> = proc
                        .damage_stats
                        .iter()
                        .chain(proc.buff_stats.iter())
                        .copied()
                        .filter(|&(i, v)| {
                            v != 0.0
                                && w != 0.0
                                && !engine_fields.contains(&i)
                                && !(exclude_pool && is_pool_field(i))
                        })
                        .collect();
                    let routing = self.bonus_routing(&authored);
                    for &(i, v) in &authored {
                        if routing.machinery.contains(&i) {
                            continue;
                        }
                        let ev_value = if routing.target(i).is_some() {
                            v * routing.ev_factor(i)
                        } else {
                            v
                        };
                        term_stats.push((i, ev_value * w));
                    }
                }
                PayloadKind::EnemyDebuff => {
                    // Only RR-mappable fields are consumed:
                    // 1. negative defensive{Type} -> the dedicated per-type
                    //    proc-debuff slot (the "-X% Resistance" stack family;
                    //    the same rule compute_rr applies to allocated
                    //    skills' negatives), translated so enemy resists
                    //    never touch the player sheet;
                    // 2. exact-name rr-table fields, folded in place.
                    // Everything else on a debuff record (enemy OA/DA shred,
                    // protection shred, damage riders) stays unmodeled with
                    // the reason surfaced on the term.
                    for &(i, v) in proc.damage_stats.iter().chain(proc.buff_stats.iter()) {
                        if v == 0.0 || w == 0.0 || engine_fields.contains(&i) {
                            continue;
                        }
                        if let Some(t) = r.resists.iter().position(|&idx| idx == i) {
                            // Keep the authored sign: the slot carries the
                            // NEGATIVE weighted debuff, exactly like the
                            // pet-debuff overlay, so compute_rr's existing
                            // negative-value branch consumes it.
                            if v < 0.0
                                && r.resists[t] != u16::MAX
                                && let Some(dst) = rr_stack_idx(t as u8)
                            {
                                term_stats.push((dst, v * w));
                            }
                            continue;
                        }
                        if (r.rr_pct.get(i as usize).copied().unwrap_or(255) != 255
                            || r.rr_reduced.get(i as usize).copied().unwrap_or(255) != 255
                            || r.rr_flat.get(i as usize).copied().unwrap_or(255) != 255)
                            && !is_pool_field(i)
                        {
                            term_stats.push((i, v * w));
                        }
                    }
                }
            }
            if term_stats.is_empty() && kind == PayloadKind::EnemyDebuff {
                fold.terms.push(BuffFoldTerm {
                    skill: proc.skill.clone(),
                    trigger: proc.trigger,
                    kind: Some(kind),
                    uptime: *uptime,
                    formula,
                    stats: Vec::new(),
                    skipped_reason: Some(
                        "enemy debuff carries no RR-mappable field; the model \
                         consumes only resistance-reduction families from debuff \
                         records (OA/DA shred and damage riders stay unmodeled)"
                            .to_string(),
                    ),
                });
                continue;
            }
            for &(i, v) in &term_stats {
                fold.stats.push((i, v));
            }
            self.fold_term_min_only(&mut fold.min_stats, &term_stats);
            fold.terms.push(BuffFoldTerm {
                skill: proc.skill.clone(),
                trigger: proc.trigger,
                kind: Some(kind),
                uptime: *uptime,
                formula,
                stats: term_stats,
                skipped_reason: None,
            });
        }
        // Aggregate by index, sorted (the dense-add convention).
        if !fold.stats.is_empty() {
            fold.stats.sort_by_key(|&(i, _)| i);
            let mut agg: Vec<SparseStat> = Vec::with_capacity(fold.stats.len());
            for &(i, v) in &fold.stats {
                if let Some(last) = agg.last_mut()
                    && last.0 == i
                {
                    last.1 += v;
                } else {
                    agg.push((i, v));
                }
            }
            fold.stats = agg;
        }
        if !fold.min_stats.is_empty() {
            fold.min_stats.sort_by_key(|&(i, _)| i);
            let mut agg: Vec<SparseStat> = Vec::with_capacity(fold.min_stats.len());
            for &(i, v) in &fold.min_stats {
                if let Some(last) = agg.last_mut()
                    && last.0 == i
                {
                    last.1 += v;
                } else {
                    agg.push((i, v));
                }
            }
            fold.min_stats = agg;
        }
        fold
    }

    /// Min-only mirror of one folded term: a fixed flat-min source (max sum
    /// absent or non-positive — the same value-based rule as
    /// `accumulate_min_only`) contributes its weighted min to the sink.
    fn fold_term_min_only(&self, sink: &mut Vec<SparseStat>, stats: &[SparseStat]) {
        let r = &self.refs;
        for t in 0..N_TYPES {
            let mn = r.flat_min[t];
            if mn == u16::MAX {
                continue;
            }
            let mx = r.flat_max[t];
            let mn_sum: f32 = stats
                .iter()
                .filter(|&&(i, _)| i == mn)
                .map(|(_, v)| v)
                .sum();
            let mx_sum: f32 = if mx == u16::MAX {
                0.0
            } else {
                stats
                    .iter()
                    .filter(|&&(i, _)| i == mx)
                    .map(|(_, v)| v)
                    .sum()
            };
            if mn_sum != 0.0 && mx_sum <= 0.0 {
                sink.push((mn, mn_sum));
            }
        }
        if r.ele_flat_min != u16::MAX {
            let mn_sum: f32 = stats
                .iter()
                .filter(|&&(i, _)| i == r.ele_flat_min)
                .map(|(_, v)| v)
                .sum();
            let mx_sum: f32 = if r.ele_flat_max == u16::MAX {
                0.0
            } else {
                stats
                    .iter()
                    .filter(|&&(i, _)| i == r.ele_flat_max)
                    .map(|(_, v)| v)
                    .sum()
            };
            if mn_sum != 0.0 && mx_sum <= 0.0 {
                sink.push((r.ele_flat_min, mn_sum));
            }
        }
    }

    /// Enumerate every modeled proc of the build (allocated devotion stars
    /// and item-granted auto-cast skills), shared by both fold producers.
    pub fn modeled_procs(&self, build: &Build) -> Vec<ProcSkill> {
        let mut out: Vec<ProcSkill> = self
            .allocated_stars(build)
            .into_iter()
            .map(|(_, proc)| proc)
            .collect();
        for grant in self.resolved_grants(build) {
            if !matches!(grant.class, gd_model::procs::GrantClass::AutoProc) {
                continue;
            }
            if let Some(proc) = self.grant_proc(&grant) {
                out.push(proc);
            }
        }
        out
    }

    /// Static-mode §8.1 uptimes for every modeled proc: defensive families
    /// read the documented default encounter rolled against the raw sheet;
    /// attack/crit triggers the main skill's isolated rate (the same
    /// static approximation); CastBuff stays unsupported (no scheduled buff
    /// casts in static mode); threshold/equip triggers have no stream.
    pub fn static_proc_uptimes(
        &self,
        build: &Build,
        target: &TargetProfile,
        sheet: &Sheet,
        main_rate: f64,
    ) -> Vec<(ProcSkill, f64, &'static str)> {
        let mut rates = trigger_rates(sheet, target, main_rate, 0.0);
        // Static evaluation schedules no buff casts (trigger-stream
        // contract).
        rates.buff_casts_per_sec = 0.0;
        let crit_fraction =
            (damage::crit_chance(sheet.oa, target.da) as f64 / 100.0).clamp(0.0, 1.0);
        let mut out = Vec::new();
        for proc in self.modeled_procs(build) {
            let p = proc.chance as f64 / 100.0;
            let lambda = match proc.trigger {
                ProcTrigger::OnAttack => Some(rates.attacks_per_sec),
                ProcTrigger::OnCrit => Some(rates.attacks_per_sec * crit_fraction),
                ProcTrigger::OnCastBuff => None,
                t => t.event_rate(&rates),
            };
            let Some(lambda) = lambda.filter(|&l| l > 0.0 && p > 0.0) else {
                continue;
            };
            let (formula, uptime) =
                gd_model::procs::proc_uptime(p, lambda, proc.icd as f64, proc.duration as f64);
            if uptime > 0.0 {
                out.push((proc, uptime, formula));
            }
        }
        out
    }

    /// The static-mode fold: [`Self::static_proc_uptimes`] weights plus the
    /// payload classification/exclusion rules of [`Self::fold_proc_payloads`].
    pub fn static_buff_fold(
        &self,
        build: &Build,
        target: &TargetProfile,
        sheet: &Sheet,
        main_rate: f64,
    ) -> BuffFold {
        let uptimes = self.static_proc_uptimes(build, target, sheet, main_rate);
        self.fold_proc_payloads(&uptimes)
    }

    /// Cheap pre-check: does any modeled proc carry a foldable stat window?
    /// Lets hot callers skip the fold probe entirely (the common build).
    pub fn has_foldable_payloads(&self, build: &Build) -> bool {
        let debuf = self.vocab.get("debufSkill").unwrap_or(u16::MAX);
        self.modeled_procs(build)
            .iter()
            .any(|p| classify_payload(p, debuf).is_ok())
    }
}

#[cfg(test)]
mod buff_fold_tests {
    use super::*;
    use gd_model::procs::ProcTrigger;
    use gd_model::skills::ClassTree;
    use gd_model::vocab::StatVocab;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// The test vocab: every field name the fold machinery reads, leaked so
    /// the evaluator's 'static borrow holds (each test leaks its own copy).
    fn test_vocab() -> &'static StatVocab {
        let v: &'static mut StatVocab = Box::leak(Box::new(StatVocab::default()));
        for name in [
            "debufSkill",
            "defensivePhysical",
            "defensiveLife",
            "offensivePhysicalMin",
            "offensivePhysicalMax",
            "offensivePhysicalModifier",
            "offensiveLightningMin",
            "offensiveLightningMax",
            "offensiveLightningModifier",
            "offensiveLightningModifierChance",
            "characterOffensiveAbility",
            "characterTotalSpeedModifier",
            "weaponDamagePct",
        ] {
            v.intern(name);
        }
        // The synthetic per-type proc-debuff slots.
        gd_model::procs::ensure_proc_rr_fields(v);
        v
    }

    /// A minimal evaluator over the synthetic vocab, mirroring the build.rs
    /// test harness (all borrowed state leaked for the 'static borrow).
    fn harness(
        vocab: &'static StatVocab,
        procs: HashMap<String, ProcSkill>,
        star_stats: HashMap<String, Vec<SparseStat>>,
    ) -> Evaluator<'static> {
        let trees: Vec<ClassTree> = vec![ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: test_skill("mastery"),
            skills: Vec::new(),
        }];
        let mut ev = Evaluator {
            trees: Box::leak(Box::new(trees)),
            items: Box::leak(Box::new(empty_items())),
            vocab,
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(star_stats)),
            affinity: Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new())),
            devotion_names: Box::leak(Box::new(HashMap::<String, String>::new())),
            procs: Box::leak(Box::new(procs)),
            sets: Box::leak(Box::new(
                HashMap::<String, gd_model::items::SetRecord>::new(),
            )),
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: crate::build::StatRefs::default(),
            sheet_refs: gd_model::charsheet::SheetRefs::default(),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Arc::new(HashMap::new()),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    fn test_skill(path: &str) -> Skill {
        Skill {
            path: path.to_string(),
            type_name: "Skill_BuffSelfDuration".to_string(),
            name: String::new(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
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
            pet_bonuses: vec![],
            damage_payload_levels: vec![],
            is_charge_skill: false,
        }
    }

    fn empty_items() -> gd_model::items::ItemDb {
        gd_model::items::ItemDb {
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
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn proc_skill(
        path: &str,
        trigger: ProcTrigger,
        chance: f32,
        icd: f32,
        duration: f32,
        type_name: &str,
        damage_stats: Vec<SparseStat>,
        buff_stats: Vec<SparseStat>,
        has_damage: bool,
    ) -> ProcSkill {
        ProcSkill {
            skill: path.to_string(),
            trigger,
            chance,
            icd,
            duration,
            buff_stats,
            damage_stats,
            type_name: type_name.to_string(),
            has_damage,
            level: 1,
        }
    }

    fn value_of(stats: &[SparseStat], idx: u16) -> f32 {
        stats
            .iter()
            .filter(|&&(i, _)| i == idx)
            .map(|&(_, v)| v)
            .sum()
    }

    const FORMULA: &str = "refreshable 1 - e^(-p*lambda*d)";

    #[test]
    fn player_buff_folds_at_zero_partial_and_full_uptime() {
        let vocab = test_vocab();
        let oa = vocab.get("characterOffensiveAbility").unwrap();
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        let proc = proc_skill(
            "records/skills/devotion/tier1_06e_skill.dbr",
            ProcTrigger::OnAttack,
            25.0,
            6.0,
            4.0,
            "Skill_BuffSelfDuration",
            vec![(oa, 25.0)],
            Vec::new(),
            false,
        );
        // Zero uptime: nothing folds, the term still reports honestly.
        let zero = ev.fold_proc_payloads(&[(proc.clone(), 0.0, FORMULA)]);
        assert!(!zero.has_stats());
        assert_eq!(zero.terms.len(), 1);
        assert!(zero.terms[0].stats.is_empty());
        assert!(zero.terms[0].skipped_reason.is_none());
        // Partial uptime: exactly half the payload.
        let half = ev.fold_proc_payloads(&[(proc.clone(), 0.5, FORMULA)]);
        assert!(half.has_stats());
        assert!((value_of(&half.stats, oa) - 12.5).abs() < 1e-6);
        // Full uptime: the authored payload.
        let full = ev.fold_proc_payloads(&[(proc.clone(), 1.0, FORMULA)]);
        assert!((value_of(&full.stats, oa) - 25.0).abs() < 1e-6);
    }

    #[test]
    fn pure_player_buff_chance_modifier_is_expected_value_once() {
        let vocab = test_vocab();
        let modifier = vocab.get("offensiveLightningModifier").unwrap();
        let chance = vocab.get("offensiveLightningModifierChance").unwrap();
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        let proc = proc_skill(
            "records/skills/devotion/test_buff.dbr",
            ProcTrigger::OnAttack,
            100.0,
            0.0,
            3.0,
            "Skill_BuffSelfDuration",
            vec![(modifier, 250.0), (chance, 30.0)],
            Vec::new(),
            false,
        );
        let fold = ev.fold_proc_payloads(&[(proc, 0.5, FORMULA)]);
        assert!((value_of(&fold.stats, modifier) - 37.5).abs() < 1e-5);
        assert_eq!(value_of(&fold.stats, chance), 0.0);
        let proc = proc_skill(
            "records/skills/devotion/test_buff_full.dbr",
            ProcTrigger::OnAttack,
            100.0,
            0.0,
            3.0,
            "Skill_BuffSelfDuration",
            vec![(modifier, 250.0), (chance, 100.0)],
            Vec::new(),
            false,
        );
        let fold = ev.fold_proc_payloads(&[(proc, 0.5, FORMULA)]);
        assert!((value_of(&fold.stats, modifier) - 125.0).abs() < 1e-5);
    }

    #[test]
    fn enemy_debuff_flows_through_the_stack_family_with_weighting() {
        let vocab = test_vocab();
        let debuf = vocab.get("debufSkill").unwrap();
        let def_phys = vocab.get("defensivePhysical").unwrap();
        // The fold translates onto the dedicated per-type proc-debuff slot.
        let rr_slot = vocab
            .get(gd_model::procs::PROC_RR_FIELDS[damage::PHYS as usize])
            .expect("proc RR slot interned");
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        // Affliction-style record: enemy-targeted -8% physical resist window.
        let proc = proc_skill(
            "records/skills/devotion/tier1_08e_skill.dbr",
            ProcTrigger::OnCrit,
            100.0,
            0.0,
            3.0,
            "SkillBuff_Debuf",
            Vec::new(),
            vec![(def_phys, -8.0), (debuf, 1.0)],
            false,
        );
        let fold = ev.fold_proc_payloads(&[(proc, 0.5, FORMULA)]);
        // The negative defensive value lands on the dedicated slot at its
        // weighted (negative) strength; the player resist index is never
        // touched.
        assert!((value_of(&fold.stats, rr_slot) - (-4.0)).abs() < 1e-6);
        assert_eq!(value_of(&fold.stats, def_phys), 0.0);
        // And compute_rr's existing negative-value branch consumes the slot
        // as "-X% Resistance" on the enemy.
        let mut base = vec![0.0f32; vocab.len()];
        for &(i, v) in &fold.stats {
            base[i as usize] += v;
        }
        let rr = ev.compute_rr(&base, &Build::default(), false);
        assert!((rr.stack[damage::PHYS as usize] - 4.0).abs() < 1e-3);
    }

    #[test]
    fn attack_bearing_payloads_never_double_count_their_damage_pool() {
        let vocab = test_vocab();
        let lmin = vocab.get("offensiveLightningMin").unwrap();
        let lmax = vocab.get("offensiveLightningMax").unwrap();
        let lpct = vocab.get("offensiveLightningModifier").unwrap();
        let speed = vocab.get("characterTotalSpeedModifier").unwrap();
        let wdp = vocab.get("weaponDamagePct").unwrap();
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        // Tempest-style star: an on-crit strike whose record also carries a
        // % damage modifier and a speed stat inside its buff window.
        let proc = proc_skill(
            "records/skills/devotion/tier2_13g_skill.dbr",
            ProcTrigger::OnCrit,
            100.0,
            10.0,
            6.0,
            "Skill_BuffAttackRadiusLightning",
            vec![
                (lmin, 50.0),
                (lmax, 80.0),
                (wdp, 35.0),
                (lpct, 40.0),
                (speed, 3.0),
            ],
            Vec::new(),
            true,
        );
        let fold = ev.fold_proc_payloads(&[(proc, 1.0, FORMULA)]);
        // Per-trigger damage-pool fields stay exclusive to the pipeline.
        assert_eq!(value_of(&fold.stats, lmin), 0.0);
        assert_eq!(value_of(&fold.stats, lmax), 0.0);
        assert_eq!(value_of(&fold.stats, wdp), 0.0);
        // The conditional stats fold at their window weight.
        assert!((value_of(&fold.stats, lpct) - 40.0).abs() < 1e-6);
        assert!((value_of(&fold.stats, speed) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn pure_buff_procs_fold_their_flats_and_debuff_records_drop_the_rest() {
        let vocab = test_vocab();
        let debuf = vocab.get("debufSkill").unwrap();
        let pmin = vocab.get("offensivePhysicalMin").unwrap();
        let def_life = vocab.get("defensiveLife").unwrap();
        let rr_slot = vocab
            .get(gd_model::procs::PROC_RR_FIELDS[damage::VITALITY as usize])
            .expect("proc RR slot interned");
        let shred_oa = vocab.get("characterOffensiveAbility").unwrap();
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        // A self-buff without an attack payload owns its flat damage grant:
        // folding it into the global pool is correct, not double counting.
        let buff = proc_skill(
            "buff.dbr",
            ProcTrigger::HitTakenMelee,
            20.0,
            30.0,
            8.0,
            "Skill_BuffSelfDuration",
            vec![(pmin, 15.0)],
            Vec::new(),
            false,
        );
        let fold = ev.fold_proc_payloads(&[(buff, 1.0, FORMULA)]);
        assert!((value_of(&fold.stats, pmin) - 15.0).abs() < 1e-6);
        // An enemy debuff's non-RR fields (OA shred, damage riders) never
        // reach the player base; only its resistance reduction survives.
        let debuff_proc = proc_skill(
            "debuf.dbr",
            ProcTrigger::OnAttack,
            20.0,
            0.0,
            5.0,
            "SkillBuff_Debuf",
            Vec::new(),
            vec![
                (shred_oa, -50.0),
                (pmin, 125.0),
                (def_life, -13.0),
                (debuf, 1.0),
            ],
            false,
        );
        let fold = ev.fold_proc_payloads(&[(debuff_proc, 1.0, FORMULA)]);
        assert_eq!(value_of(&fold.stats, shred_oa), 0.0);
        assert_eq!(value_of(&fold.stats, pmin), 0.0);
        assert!((value_of(&fold.stats, rr_slot) - (-13.0)).abs() < 1e-6);
    }

    #[test]
    fn instant_attack_templates_carry_no_stat_window() {
        let vocab = test_vocab();
        let pmin = vocab.get("offensivePhysicalMin").unwrap();
        let ev = harness(vocab, HashMap::new(), HashMap::new());
        let proc = proc_skill(
            "strike.dbr",
            ProcTrigger::OnAttack,
            15.0,
            0.0,
            0.0,
            "Skill_AttackProjectileAreaEffect",
            vec![(pmin, 40.0)],
            Vec::new(),
            true,
        );
        let fold = ev.fold_proc_payloads(&[(proc, 0.9, FORMULA)]);
        assert!(!fold.has_stats());
        assert_eq!(fold.terms[0].kind, None);
        assert!(
            fold.terms[0]
                .skipped_reason
                .as_deref()
                .unwrap_or_default()
                .contains("instant damage proc")
        );
    }

    #[test]
    fn fold_devotions_keeps_skipping_star_records_the_weighted_fold_owns() {
        let vocab = test_vocab();
        let oa = vocab.get("characterOffensiveAbility").unwrap();
        let star = "records/skills/devotion/tier1_06e_skill.dbr".to_string();
        let mut procs = HashMap::new();
        procs.insert(
            star.clone(),
            proc_skill(
                &star,
                ProcTrigger::OnAttack,
                25.0,
                6.0,
                4.0,
                "Skill_BuffSelfDuration",
                vec![(oa, 25.0)],
                Vec::new(),
                false,
            ),
        );
        let mut star_stats = HashMap::new();
        star_stats.insert(star.clone(), vec![(oa, 25.0)]);
        let ev = harness(vocab, procs, star_stats);
        let mut build = Build::default();
        build.devotions.stars.push(star.clone());
        // The unconditional fold still skips the conditional star record...
        let mut base = vec![0.0f32; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        assert_eq!(base[oa as usize], 0.0);
        //...and the weighted fold owns its stats instead.
        let fold = ev.static_buff_fold(&build, &TargetProfile::default(), &Sheet::default(), 2.0);
        assert!(fold.has_stats());
        let expected = 25.0 * fold.terms[0].uptime as f32;
        assert!((value_of(&fold.stats, oa) - expected).abs() < 1e-4);
    }

    #[test]
    fn static_producer_schedules_modeled_triggers_only() {
        let vocab = test_vocab();
        let oa = vocab.get("characterOffensiveAbility").unwrap();
        let mut procs = HashMap::new();
        // OnAttack self-buff: modeled statically via the isolated rate.
        procs.insert(
            "onattack.dbr".to_string(),
            proc_skill(
                "onattack.dbr",
                ProcTrigger::OnAttack,
                100.0,
                0.0,
                10.0,
                "Skill_BuffSelfDuration",
                vec![(oa, 10.0)],
                Vec::new(),
                false,
            ),
        );
        // LowHealth buff: unmodeled trigger, must never enter the fold with
        // silence — it is absent entirely (its reason lives in the report).
        procs.insert(
            "lowhealth.dbr".to_string(),
            proc_skill(
                "lowhealth.dbr",
                ProcTrigger::LowHealth,
                100.0,
                0.0,
                5.0,
                "Skill_BuffSelfDuration",
                vec![(oa, 99.0)],
                Vec::new(),
                false,
            ),
        );
        let ev = harness(vocab, procs, HashMap::new());
        let mut build = Build::default();
        // Allocate both stars (the exact-star representation drives
        // `modeled_procs`).
        build.devotions.stars.push("onattack.dbr".to_string());
        build.devotions.stars.push("lowhealth.dbr".to_string());
        let uptimes =
            ev.static_proc_uptimes(&build, &TargetProfile::default(), &Sheet::default(), 2.0);
        assert_eq!(uptimes.len(), 1);
        assert_eq!(uptimes[0].0.skill, "onattack.dbr");
        // Refreshable uptime at lambda 2/s, d 10 s: 1 - e^(-20) ~ 1.
        let (_, up, _) = &uptimes[0];
        assert!(*up > 0.999, "uptime {up}");
        // The modeled_procs enumeration sees both stars, but only the
        // modeled one produces uptime entries.
        assert_eq!(ev.modeled_procs(&build).len(), 2);
    }
}
