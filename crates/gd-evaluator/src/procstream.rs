//! Shared auto-cast trigger-stream machinery (M23 mechanics family #1).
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
    for &(i, v) in &proc.damage_stats {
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
        for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
            terms[t as usize] += v;
        }
    }
    let inputs = SkillInputs {
        level: 1,
        main_skill_stats: &proc.damage_stats,
        stats: proc.damage_stats.clone(),
        terms,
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
    let (inputs, dummy) = proc_inputs(ev, proc);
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
///   (midpoint of the M17 ensemble's sustained band) rolled against this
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
    /// The default-attack filler stream (mechanics family #4): present
    /// when the evaluation scheduled idle-window weapon attacks whose
    /// swings roll the weapon-pool chances. `None` on paths without a
    /// timeline (static mode) or when the filler is disabled.
    pub filler: Option<FillerStreamOutcomes>,
}

/// The scheduler's default-attack filler accounting for the weapon-pool
/// grants (mechanics family #4): each granted WPS's share of the filler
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

    /// Attach the default-attack filler accounting (mechanics family #4).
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
                        // here (payload folding is backlog family #2);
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
    fn allocated_stars(&self, build: &Build) -> Vec<(String, ProcSkill)> {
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
