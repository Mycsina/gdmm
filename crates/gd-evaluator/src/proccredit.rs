//! Closed-form trigger-stream proc credit for the fast score path.
//!
//! The fold path (`evaluate_targets_fold`) schedules every modeled proc
//! through `static_trigger_stream` and pays `compute_hit` per damage-bearing
//! payload. The search score path (`score_target_inner_prepared`) cannot
//! afford that per candidate, so it credits proc-heavy engines with a
//! closed form: the same renewal trigger rate (§8.1), driven off the main
//! skill's isolated rate for attack triggers and the documented encounter
//! assumptions for defensive families — the exact provenance of
//! `static_term`.
//!
//! Per-evaluation cost is bounded by a per-build immutable
//! [`ProcCreditPlan`]: trigger kind, chance, icd, pooled payload magnitudes,
//! and weapon-damage share are resolved once per build and memoized in a
//! thread-local single-entry slot keyed by (evaluator items/vocab pointers,
//! canonical build hash). Rayon workers each keep one entry; a plan hit is a
//! key compare plus arithmetic, with no allocation or locks.
//!
//! Approximations by construction (the score path reports APPROXIMATE; the
//! fold path stays the final/front source of truth):
//! - No target resists or RR on the flat component (the weapon-damage share
//!   rides the main hit's post-mitigation breakdown, so it inherits them).
//! - Physical armor applies once via `armor_factor_post_resist`; crit is one
//!   roll per evaluation over the direct component only (the fold rolls the
//!   same single multiplier per payload in `proc_payload`).
//! - DoT saturation mirrors `compute_dot`'s same-source rule with the proc's
//!   own trigger rate driving stacking; DoT scaling uses the DoT % family,
//!   not the direct-damage scale.
//! - A payload's `weaponDamagePct` share is approximated by the main hit's
//!   post-mitigation per-type average instead of re-running the weapon pool.
//! - Excluded triggers never credit: CastBuff, LowHealth, LowMana, OnEquip,
//!   and unparsed patterns contribute zero, like the static scheduler's gaps.

use std::cell::RefCell;
use std::sync::Arc;

use gd_model::build_spec::Build;
use gd_model::charsheet::Sheet;
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::procs::{ProcSkill, ProcTrigger};

use crate::build::Evaluator;
use crate::procstream::trigger_rates;

/// One creditable proc term of a [`ProcCreditPlan`]: everything that does
/// not depend on the evaluated stats, pooled once per build.
#[derive(Debug, Clone)]
pub struct ProcCreditTerm {
    pub trigger: ProcTrigger,
    /// Activation chance as a probability (0..1).
    pub chance: f64,
    /// Internal cooldown in seconds (0 when none).
    pub icd: f64,
    /// Pooled mean direct damage per type (the `proc_inputs` pooling:
    /// single-value flat plus the min/max mean, elemental split in thirds).
    pub direct: [f32; N_TYPES],
    /// The proc's own authored % terms per type (compute_hit's skill-side
    /// `terms`), added into the per-eval scale read.
    pub terms_pct: [f32; N_TYPES],
    /// The proc's chance-gated modifier contribution, expected-value
    /// weighted and added to the same per-type pool.
    pub bonus_pct: [f32; N_TYPES],
    /// Mean DoT damage per second per type (same-source pooling).
    pub dot: [f32; N_TYPES],
    /// Source-side DoT % per type (`offensiveSlow{Type}Modifier` values).
    pub dot_pct: [f32; N_TYPES],
    /// Authored DoT duration per type (0 where none was written).
    pub dot_dur: [f32; N_TYPES],
    /// Sum of the payload's `weaponDamagePct`/`weaponDamageMultiplier`
    /// fields divided by 100 (0 when the proc carries no weapon share).
    pub wd_share: f32,
}

impl ProcCreditTerm {
    /// Whether any pooled component can produce damage.
    fn is_damage_bearing(&self) -> bool {
        self.direct.iter().any(|&v| v != 0.0)
            || self.dot.iter().any(|&v| v != 0.0)
            || self.wd_share != 0.0
    }
}

/// The per-build immutable plan: the creditable proc terms in evaluation
/// order. Empty for builds without creditable procs (the common case),
/// which makes the per-eval cost a single emptiness check.
#[derive(Debug, Clone, Default)]
pub struct ProcCreditPlan {
    pub terms: Vec<ProcCreditTerm>,
    /// Player-wide chance-gated modifiers, already weighted by chance.
    pub player_wide_bonus: [f32; N_TYPES],
}

/// Triggers the closed form credits, mirroring `static_term`'s provenance
/// exactly. CastBuff/LowHealth/LowMana/OnEquip/unparsed never credit.
fn creditable(trigger: ProcTrigger) -> bool {
    matches!(trigger, ProcTrigger::OnAttack | ProcTrigger::OnCrit) || trigger.is_modeled_defensive()
}

impl ProcCreditPlan {
    /// Resolve the creditable procs of one build (allocated devotion stars
    /// plus item-granted auto-cast procs) through the shared `proc_inputs`
    /// pooling. Pure buff/debuff payloads and unsupported triggers stay out.
    pub fn build(ev: &Evaluator<'_>, build: &Build) -> Self {
        Self::build_prepared(&ev.prepare_gear_bonuses(build))
    }

    fn build_prepared(prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>) -> Self {
        let ev = prepared.evaluator();
        let build = prepared.build();
        let mut terms: Vec<ProcCreditTerm> = Vec::new();
        let mut push_term = |proc: &ProcSkill| {
            if !creditable(proc.trigger) || !proc.has_damage {
                return;
            }
            // The shared pooling (flats, ele split, the proc's own % terms).
            let (inputs, _) = crate::procstream::proc_inputs(ev, proc);
            let r = &ev.refs;
            let mut term = ProcCreditTerm {
                trigger: proc.trigger,
                chance: (proc.chance as f64 / 100.0).clamp(0.0, 1.0),
                icd: proc.icd.max(0.0) as f64,
                direct: [0.0; N_TYPES],
                terms_pct: inputs.terms,
                bonus_pct: inputs.bonus,
                dot: [0.0; N_TYPES],
                dot_pct: [0.0; N_TYPES],
                dot_dur: [0.0; N_TYPES],
                wd_share: 0.0,
            };
            for t in 0..N_TYPES {
                term.direct[t] =
                    inputs.flat_single[t] + (inputs.flat_min[t] + inputs.flat_max[t]) * 0.5;
            }
            // DoT pools mirror compute_dot's per-source read: mean dps from
            // the min/max pair (min-only counts on both sides), the
            // source-side % family, and the authored duration.
            let mut dot_min = [0.0f32; N_TYPES];
            let mut dot_max = [0.0f32; N_TYPES];
            for &(i, v) in &proc.damage_stats {
                for t in 0..N_TYPES {
                    if r.dot_min[t] != u16::MAX && i == r.dot_min[t] {
                        dot_min[t] += v;
                    } else if r.dot_max[t] != u16::MAX && i == r.dot_max[t] {
                        dot_max[t] += v;
                    } else if r.dot_pct[t] != u16::MAX && i == r.dot_pct[t] {
                        term.dot_pct[t] += v;
                    } else if r.dot_duration[t] != u16::MAX && i == r.dot_duration[t] {
                        term.dot_dur[t] = v;
                    }
                }
            }
            for t in 0..N_TYPES {
                term.dot[t] = (dot_min[t]
                    + if dot_max[t] > 0.0 {
                        dot_max[t]
                    } else {
                        dot_min[t]
                    })
                    * 0.5;
            }
            for &(i, v) in &proc.damage_stats {
                if i == r.weapon_damage_pct || i == r.weapon_damage_mult {
                    term.wd_share += v / 100.0;
                }
            }
            if term.is_damage_bearing() {
                terms.push(term);
            }
        };
        for (_, proc) in &ev.allocated_stars(build) {
            push_term(proc);
        }
        let grant_procs: Vec<ProcSkill> = ev
            .resolved_grants(build)
            .iter()
            .filter(|g| matches!(g.class, gd_model::procs::GrantClass::AutoProc))
            .filter_map(|g| ev.grant_proc(g))
            .collect();
        for proc in &grant_procs {
            push_term(proc);
        }
        Self {
            terms,
            player_wide_bonus: ev.player_wide_skill_bonus_prepared(prepared).bonus,
        }
    }

    /// Whether no proc credits (the fast-path check).
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}

/// The thread-local single-entry cached plan:
/// ((items ptr, vocab ptr, build hash), plan).
type MemoSlot = ((usize, usize, u64), Arc<ProcCreditPlan>);

thread_local! {
    static PLAN_MEMO: RefCell<Option<MemoSlot>> = const { RefCell::new(None) };
}

/// The memoized plan of one (evaluator model, build): a thread-local hit
/// clones one `Arc`; a miss rebuilds through [`ProcCreditPlan::build`].
/// One entry per worker thread, replaced on every miss (ALNS candidates
/// differ per move, so misses are the expected cadence during a search; the
/// allocator's re-rank passes hit).
pub fn cached_plan(ev: &Evaluator<'_>, build: &Build, build_hash: u64) -> Arc<ProcCreditPlan> {
    cached_plan_or(ev, build_hash, || ProcCreditPlan::build(ev, build))
}

/// Reuse the caller's snapshot only on a plan miss; the memo stores no
/// prepared context and retains its existing identity and replacement rules.
pub(crate) fn cached_plan_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    build_hash: u64,
) -> Arc<ProcCreditPlan> {
    cached_plan_or(prepared.evaluator(), build_hash, || {
        ProcCreditPlan::build_prepared(prepared)
    })
}

fn cached_plan_or(
    ev: &Evaluator<'_>,
    build_hash: u64,
    build_plan: impl FnOnce() -> ProcCreditPlan,
) -> Arc<ProcCreditPlan> {
    let key = (
        std::ptr::from_ref(ev.items) as usize,
        std::ptr::from_ref(ev.vocab) as usize,
        build_hash,
    );
    PLAN_MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        if let Some((k, plan)) = memo.as_ref()
            && *k == key
        {
            return plan.clone();
        }
        let plan = Arc::new(build_plan());
        *memo = Some((key, plan.clone()));
        plan
    })
}

/// Drop the calling thread's memo entry (test isolation between harnesses).
pub fn clear_thread_memo() {
    PLAN_MEMO.with(|memo| *memo.borrow_mut() = None);
}

/// The closed-form trigger-stream credit of one evaluation target: Σ over
/// the plan's terms of the renewal trigger rate times the scaled direct +
/// weapon-share + saturated-DoT components. Returns DPS (f64, matching the
/// fold path's `total_dps`); zero for an empty plan or zero rates.
pub fn proc_credit_dps(
    ev: &Evaluator<'_>,
    plan: &ProcCreditPlan,
    target: &TargetProfile,
    base: &[f32],
    sheet: &Sheet,
    main_rate: f32,
    main_breakdown: &[f32; N_TYPES],
) -> f64 {
    if plan.is_empty() {
        return 0.0;
    }
    let r = &ev.refs;
    // The character-side % read of compute_hit, once per evaluation: the
    // per-type pool clamped at zero (the same .max(0.0) read), the global
    // mult/total pools unclamped, and the elemental modifier folded into
    // fire/cold/lightning. Deviations from compute_hit documented at the
    // call site: conversions/RR and the weapon pool are not applied here.
    let mut pct_scale = [1.0f32; N_TYPES];
    let global_pct = if r.dmg_mult != u16::MAX {
        base[r.dmg_mult as usize]
    } else {
        0.0
    } + if r.total_dmg != u16::MAX {
        base[r.total_dmg as usize]
    } else {
        0.0
    };
    let ele_pct = ev
        .vocab
        .get("offensiveElementalModifier")
        .map(|i| base[i as usize])
        .unwrap_or(0.0);
    for t in 0..N_TYPES {
        let authored = if r.pct[t] == u16::MAX {
            0.0
        } else {
            base[r.pct[t] as usize].max(0.0)
        };
        pct_scale[t] = 1.0 + (authored + global_pct + plan.player_wide_bonus[t]) / 100.0;
    }
    for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
        pct_scale[t as usize] += ele_pct / 100.0;
    }
    // One crit roll per evaluation over the direct component.
    let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct) as f64;
    // Defensive families ride the documented encounter assumptions on this
    // sheet/target (the static scheduler's table, buff casts pinned to zero).
    let rates = trigger_rates(sheet, target, main_rate as f64, 0.0);
    let crit_fraction = rates.crit_fraction;
    let main_per_hit: f32 = main_breakdown.iter().sum();
    // Physical armor factor once per evaluation (magnitude-dependent).
    let armor_factor =
        |phys: f32| damage::armor_factor_post_resist(target.armor, target.absorption / 100.0, phys);

    let mut total = 0.0f64;
    for term in &plan.terms {
        // λ provenance mirrors static_term exactly.
        let lambda = match term.trigger {
            ProcTrigger::OnAttack => main_rate as f64,
            ProcTrigger::OnCrit => main_rate as f64 * crit_fraction,
            t if t.is_modeled_defensive() => match t.event_rate(&rates) {
                Some(l) => l,
                None => continue,
            },
            _ => continue,
        };
        let trigger_rate = gd_model::procs::renewal_trigger_rate(term.chance, lambda, term.icd);
        if trigger_rate <= 0.0 {
            continue;
        }
        // Direct component: per-type scaled flats, phys armored, crit once.
        // The proc's own skill terms and chance-gated modifiers are part of
        // the same additive per-type percent pool as the character read.
        let scale_of = |t: usize| {
            (pct_scale[t] + term.terms_pct[t].abs() / 100.0 + term.bonus_pct[t] / 100.0) as f64
        };
        let mut nonphys = 0.0f64;
        for t in 0..N_TYPES {
            if t == damage::PHYS as usize || term.direct[t] == 0.0 {
                continue;
            }
            nonphys += term.direct[t] as f64 * scale_of(t);
        }
        let phys_scaled = if term.direct[damage::PHYS as usize] != 0.0 {
            term.direct[damage::PHYS as usize] as f64 * scale_of(damage::PHYS as usize)
        } else {
            0.0
        };
        let phys_armored = phys_scaled * armor_factor(phys_scaled as f32) as f64;
        let mut per_trigger = (nonphys + phys_armored) * crit;
        // Weapon-damage share rides the main hit's post-mitigation per-type
        // average (already armored/resisted; crit applied once here).
        if term.wd_share != 0.0 && main_per_hit != 0.0 {
            per_trigger += (term.wd_share * main_per_hit) as f64 * crit;
        }
        // DoT component: the DoT % family (global + source side), duration
        // extension, and same-source saturation at the proc's own rate; no
        // crit (mirrors compute_dot and the fold's proc_dot_dps). Resists
        // are not applied (documented approximation).
        let mut dot_dps = 0.0f64;
        for t in 0..N_TYPES {
            if term.dot[t] == 0.0 || term.dot_dur[t] <= 0.0 {
                continue;
            }
            let global_dot_pct = if r.dot_pct[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_pct[t] as usize]
            };
            let dur_mod = if r.dot_duration_mod[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_duration_mod[t] as usize].clamp(-100.0, f32::MAX)
            };
            let scaled = term.dot[t] * (1.0 + (global_dot_pct + term.dot_pct[t]) / 100.0);
            let dur = term.dot_dur[t] * (1.0 + dur_mod / 100.0);
            let sat = (trigger_rate as f32 * dur).min(1.0);
            dot_dps += (scaled * sat) as f64;
        }
        total += trigger_rate * (per_trigger + dot_dps);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::vocab::SparseStat;
    use std::collections::HashMap;

    /// The test vocab: every canonical field name the credit machinery and
    /// the fold comparison read, leaked so the evaluator's 'static borrow
    /// holds (each test leaks its own copy).
    fn vocab() -> &'static gd_model::vocab::StatVocab {
        let v: &'static mut gd_model::vocab::StatVocab =
            Box::leak(Box::new(gd_model::vocab::StatVocab::default()));
        for name in [
            "offensivePhysicalMin",
            "offensivePhysicalMax",
            "offensivePhysicalModifier",
            "offensivePhysicalModifierChance",
            "characterOffensiveAbility",
        ] {
            v.intern(name);
        }
        gd_model::procs::ensure_proc_rr_fields(v);
        v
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

    /// A minimal evaluator over the synthetic vocab, mirroring the
    /// procstream test harness (all borrowed state leaked).
    fn harness(procs: HashMap<String, ProcSkill>) -> Evaluator<'static> {
        let trees: Vec<gd_model::skills::ClassTree> = vec![gd_model::skills::ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: dummy_test_skill("mastery"),
            skills: Vec::new(),
        }];
        let mut ev = Evaluator {
            trees: Box::leak(Box::new(trees)),
            items: Box::leak(Box::new(empty_items())),
            vocab: vocab(),
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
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

    fn dummy_test_skill(path: &str) -> gd_model::skills::Skill {
        gd_model::skills::Skill {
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

    fn proc(
        path: &str,
        trigger: ProcTrigger,
        chance: f32,
        icd: f32,
        phys_min: f32,
        phys_max: f32,
    ) -> ProcSkill {
        let v = vocab();
        let fmin = v.get("offensivePhysicalMin").unwrap();
        let fmax = v.get("offensivePhysicalMax").unwrap();
        let mut damage_stats: Vec<SparseStat> = Vec::new();
        if phys_min != 0.0 || phys_max == 0.0 {
            damage_stats.push((fmin, phys_min));
        }
        if phys_max != 0.0 {
            damage_stats.push((fmax, phys_max));
        }
        let has_damage = !damage_stats.is_empty();
        ProcSkill {
            skill: path.to_string(),
            trigger,
            chance,
            icd,
            duration: 0.0,
            buff_stats: Vec::new(),
            damage_stats,
            type_name: "SkillBuff_Attack".to_string(),
            has_damage,
            level: 1,
        }
    }

    fn build_with_stars(stars: &[&str]) -> Build {
        Build {
            devotions: gd_model::build_spec::DevotionSet {
                stars: stars.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    const RATE: f32 = 1.8;

    /// A zeroed dense base at exactly the harness vocab length (the
    /// pipeline's rr walk indexes per-vocab arrays).
    fn zero_base(ev: &Evaluator<'_>) -> Vec<f32> {
        vec![0.0; ev.vocab.len()]
    }

    fn credit_for(ev: &Evaluator<'_>, build: &Build) -> f64 {
        let plan = ProcCreditPlan::build(ev, build);
        let sheet = Sheet {
            oa: 400.0,
            ..Default::default()
        };
        let base = zero_base(ev);
        proc_credit_dps(
            ev,
            &plan,
            &TargetProfile::default(),
            &base,
            &sheet,
            RATE,
            &[0.0; N_TYPES],
        )
    }

    /// The fold-path number for the same build/target/rate (zero-resist
    /// default target so both paths see identical mitigation).
    fn fold_total_for(ev: &Evaluator<'_>, build: &Build) -> f64 {
        let sheet = Sheet {
            oa: 400.0,
            ..Default::default()
        };
        let mut leech = gd_model::leech::LeechReport::default();
        let base = zero_base(ev);
        ev.static_trigger_stream(
            build,
            &TargetProfile::default(),
            &base,
            &base,
            &sheet,
            RATE,
            &mut leech,
        )
        .total_dps
    }

    #[test]
    fn attack_trigger_credit_matches_the_closed_form_exactly() {
        let star = "records/skills/devotion/tier1_25e_skill.dbr";
        let mut procs = std::collections::HashMap::new();
        procs.insert(
            star.to_string(),
            proc(star, ProcTrigger::OnAttack, 20.0, 0.5, 30.0, 50.0),
        );
        let ev = harness(procs);
        let build = build_with_stars(&[star]);
        // renewal rate p*lambda/(1+p*lambda*c): p=0.2, lambda=1.8
        let expected_rate = 0.2 * 1.8f64 / (1.0 + 0.2 * 1.8 * 0.5);
        let mean_flat = 40.0f64; // (30+50)/2
        let crit = damage::crit_mult(400.0, 0.0, 0.0) as f64;
        let expected = expected_rate * mean_flat * crit;
        let got = credit_for(&ev, &build);
        assert!(
            (got - expected).abs() <= expected.abs() * 1e-5,
            "credit {got} vs closed form {expected}"
        );
    }

    #[test]
    fn chance_gated_proc_credit_uses_expected_value_once() {
        let star = "records/skills/devotion/chance_proc.dbr";
        let mut payload = proc(star, ProcTrigger::OnAttack, 100.0, 0.0, 30.0, 50.0);
        let chance = vocab().get("offensivePhysicalModifierChance").unwrap();
        let modifier = vocab().get("offensivePhysicalModifier").unwrap();
        payload.damage_stats.push((modifier, 100.0));
        payload.damage_stats.push((chance, 30.0));
        let mut procs = std::collections::HashMap::new();
        procs.insert(star.to_string(), payload);
        let ev = harness(procs);
        let build = build_with_stars(&[star]);
        let plan = ProcCreditPlan::build(&ev, &build);
        assert_eq!(plan.terms.len(), 1);
        assert_eq!(plan.terms[0].terms_pct[damage::PHYS as usize], 0.0);
        assert!((plan.terms[0].bonus_pct[damage::PHYS as usize] - 30.0).abs() < 1e-4);
        let credit = credit_for(&ev, &build);
        let fold = fold_total_for(&ev, &build);
        assert!(credit > 0.0 && fold > 0.0);
        assert!(
            (credit - fold).abs() < fold * 0.05,
            "credit {credit} vs fold {fold}"
        );
    }

    #[test]
    fn excluded_triggers_never_credit() {
        let v = vocab();
        let fmin = v.get("offensivePhysicalMin").unwrap();
        let star = "records/skills/devotion/tier3_x.dbr";
        for trigger in [
            ProcTrigger::OnCastBuff,
            ProcTrigger::LowHealth,
            ProcTrigger::LowMana,
            ProcTrigger::OnEquip,
            ProcTrigger::Other,
        ] {
            let mut procs = std::collections::HashMap::new();
            procs.insert(
                star.to_string(),
                ProcSkill {
                    skill: star.to_string(),
                    trigger,
                    chance: 100.0,
                    icd: 0.0,
                    duration: 2.0,
                    buff_stats: Vec::new(),
                    damage_stats: vec![(fmin, 100.0)],
                    type_name: "SkillBuff_Attack".to_string(),
                    has_damage: true,
                    level: 1,
                },
            );
            let ev = harness(procs);
            let build = build_with_stars(&[star]);
            assert!(
                ProcCreditPlan::build(&ev, &build).is_empty(),
                "{trigger:?} must not credit"
            );
            assert_eq!(credit_for(&ev, &build), 0.0);
        }
    }

    #[test]
    fn zero_chance_and_zero_pool_builds_do_not_move() {
        let star = "records/skills/devotion/tier1_z.dbr";
        let mut procs = std::collections::HashMap::new();
        procs.insert(
            star.to_string(),
            proc(star, ProcTrigger::OnAttack, 0.0, 0.0, 30.0, 50.0),
        );
        let ev = harness(procs);
        let build = build_with_stars(&[star]);
        assert_eq!(credit_for(&ev, &build), 0.0);

        // A pure stat buff payload (no damage pools) credits nothing.
        let oa_idx = vocab().get("characterOffensiveAbility").unwrap();
        let buff_star = "records/skills/devotion/tier1_b.dbr";
        let mut procs2 = std::collections::HashMap::new();
        procs2.insert(
            buff_star.to_string(),
            ProcSkill {
                skill: buff_star.to_string(),
                trigger: ProcTrigger::OnAttack,
                chance: 100.0,
                icd: 0.0,
                duration: 4.0,
                buff_stats: vec![(oa_idx, 30.0)],
                damage_stats: Vec::new(),
                type_name: "Skill_BuffSelfDuration".to_string(),
                has_damage: false,
                level: 1,
            },
        );
        let ev2 = harness(procs2);
        let build2 = build_with_stars(&[buff_star]);
        assert!(ProcCreditPlan::build(&ev2, &build2).is_empty());
        assert_eq!(credit_for(&ev2, &build2), 0.0);
    }

    /// Pearson correlation of the credit against the fold path's modeled
    /// static stream across synthetic single- and multi-proc builds.
    fn pearson(xs: &[f64], ys: &[f64]) -> f64 {
        let n = xs.len() as f64;
        let mx = xs.iter().sum::<f64>() / n;
        let my = ys.iter().sum::<f64>() / n;
        let mut sxy = 0.0;
        let mut sxx = 0.0;
        let mut syy = 0.0;
        for (x, y) in xs.iter().zip(ys) {
            sxy += (x - mx) * (y - my);
            sxx += (x - mx) * (x - mx);
            syy += (y - my) * (y - my);
        }
        sxy / (sxx.sqrt() * syy.sqrt())
    }

    #[test]
    fn credit_correlates_with_the_fold_path_across_synthetic_builds() {
        let triggers = [
            ProcTrigger::OnAttack,
            ProcTrigger::OnCrit,
            ProcTrigger::HitTaken,
            ProcTrigger::OnBlock,
            ProcTrigger::OnKill,
        ];
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for (i, &trigger) in triggers.iter().enumerate() {
            for &(chance, icd, scale) in [
                (10.0f32, 0.0f32, 20.0f32),
                (35.0, 1.0, 120.0),
                (70.0, 0.4, 450.0),
                (100.0, 2.5, 1500.0),
            ]
            .iter()
            {
                let star = format!("records/skills/devotion/correlation_{i}_{chance}_{scale}.dbr");
                let mut procs = std::collections::HashMap::new();
                procs.insert(
                    star.clone(),
                    proc(&star, trigger, chance, icd, scale, scale * 1.5),
                );
                let ev = harness(procs);
                let build = build_with_stars(&[&star.clone()]);
                let x = credit_for(&ev, &build);
                let y = fold_total_for(&ev, &build);
                xs.push(x);
                ys.push(y);
            }
        }
        let r = pearson(&xs, &ys);
        println!(
            "credit-vs-fold pearson r = {r:.4} over {} synthetic builds",
            xs.len()
        );
        assert!(r > 0.9, "pearson r {r} must exceed 0.9");
        // Magnitude band: every credit within [0, 2x] of the fold term.
        for (x, y) in xs.iter().zip(&ys) {
            assert!(*x >= 0.0 && *x <= y.max(1.0) * 2.0 + 1e-6, "x {x} vs y {y}");
        }
    }

    /// Through the real score path: the OFF toggle must reproduce the
    /// pre-change pipeline bit-for-bit (no credit term, no cache reuse of
    /// ON rows), and flipping back on must restore the credited number.
    #[test]
    fn toggle_off_restores_pre_change_scores_bit_for_bit() {
        let star = "records/skills/devotion/toggle_probe.dbr";
        let mut procs = std::collections::HashMap::new();
        procs.insert(
            star.to_string(),
            proc(star, ProcTrigger::HitTaken, 100.0, 0.0, 300.0, 300.0),
        );
        let ev = harness(procs);
        let build = build_with_stars(&[star]);
        let base = zero_base(&ev);
        let target = TargetProfile::default();

        // Default ON: a defensive proc credits DPS even without a main
        // skill (its stream does not depend on the attack rate).
        let on = ev.score_target(&base, &[], &build, &target, &[]);
        assert!(on.dps > 0.0, "on-state must carry the credit");

        // OFF: bit-identical to the pre-credit pipeline (dps exactly zero:
        // no main skill in this harness).
        ev.cache.set_proc_credit_enabled(false);
        let off = ev.score_target(&base, &[], &build, &target, &[]);
        assert_eq!(
            off.dps.to_bits(),
            0f32.to_bits(),
            "off-state must be the pre-change pipeline"
        );

        // Back ON: the score cache keys on the flag (no stale OFF row) and
        // reproduces the credited value exactly.
        ev.cache.set_proc_credit_enabled(true);
        let on_again = ev.score_target(&base, &[], &build, &target, &[]);
        assert_eq!(on_again.dps.to_bits(), on.dps.to_bits());
    }

    #[test]
    fn multi_term_plan_sums_every_creditable_proc() {
        let stars = ["a", "b"];
        let full: Vec<String> = stars
            .iter()
            .map(|s| format!("records/skills/devotion/{s}.dbr"))
            .collect();
        let mut procs = std::collections::HashMap::new();
        procs.insert(
            full[0].clone(),
            proc(&full[0], ProcTrigger::OnAttack, 50.0, 0.0, 10.0, 20.0),
        );
        procs.insert(
            full[1].clone(),
            proc(&full[1], ProcTrigger::HitTakenCrit, 25.0, 1.5, 200.0, 200.0),
        );
        let ev = harness(procs);
        let build = build_with_stars(&[
            "records/skills/devotion/a.dbr",
            "records/skills/devotion/b.dbr",
        ]);
        let plan = ProcCreditPlan::build(&ev, &build);
        assert_eq!(plan.terms.len(), 2);
        let got = credit_for(&ev, &build);
        // Fold total must be within a factor and strictly positive too.
        let fold = fold_total_for(&ev, &build);
        assert!(got > 0.0 && fold > 0.0);
        assert!(
            (got - fold).abs() <= fold * 0.75 + 1e-6,
            "got {got} fold {fold}"
        );
    }
}
