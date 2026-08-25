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

// ---------------------------------------------------------------------------
// M23 mechanics family #2: uptime-weighted proc-carried buff/debuff folds.
//
// A modeled trigger stream (family #1) whose payload carries character stats
// (+X% damage, +OA, attack speed) or enemy debuffs (-X% resist) no longer
// contributes zero: the payload folds into the combat base weighted by the
// §8.1 uptime of its authored window. The rotation path weights at ledger
// uptimes; the static path weights at the documented default rates. Both
// report provenance per term; nothing folds silently.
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
        let rr_stack_idx = |t: u8| -> Option<u16> {
            self.vocab.get(&format!(
                "offensive{}ReductionPercent",
                damage::field_name(t)
            ))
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
                    // All non-pool fields join the player base while active.
                    // Pool fields only exist on attack-bearing payloads; a
                    // pure stat proc's flats are the buff's own global grant.
                    let exclude_pool = proc.has_damage;
                    for &(i, v) in proc.damage_stats.iter().chain(proc.buff_stats.iter()) {
                        if v == 0.0 || w == 0.0 || (exclude_pool && is_pool_field(i)) {
                            continue;
                        }
                        term_stats.push((i, v * w));
                    }
                }
                PayloadKind::EnemyDebuff => {
                    // Only RR-mappable fields are consumed:
                    // 1. negative defensive{Type} -> the "-X% Resistance"
                    //    stack family at offensive{Type}ReductionPercent
                    //    (the exact rule compute_rr applies to allocated
                    //    skills' negatives), translated so enemy resists
                    //    never touch the player sheet;
                    // 2. exact-name rr-table fields, folded in place.
                    // Everything else on a debuff record (enemy OA/DA shred,
                    // protection shred, damage riders) stays unmodeled with
                    // the reason surfaced on the term.
                    for &(i, v) in proc.damage_stats.iter().chain(proc.buff_stats.iter()) {
                        if v == 0.0 || w == 0.0 {
                            continue;
                        }
                        if let Some(t) = r.resists.iter().position(|&idx| idx == i) {
                            if v < 0.0
                                && let Some(dst) = rr_stack_idx(t as u8)
                            {
                                term_stats.push((dst, -v * w));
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
    /// attack/crit triggers the main skill's isolated rate (the same wave-2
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
        // Static evaluation schedules no buff casts (family #1 contract).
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
}
