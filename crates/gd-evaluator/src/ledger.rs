//! Damage ledger: every damage term of a build's main-skill DPS with its
//! source chain (record path + field + level/stack count), in the official
//! order (base -> modifiers -> conversion -> % bonuses), plus a
//! controlled-diff harness that verifies every delta of a single-input
//! change is attributable to the changed input.
//!
//! The ledger recomputes the DPS pipeline from the same extracted helpers the
//! hot path uses (`Evaluator::collect_skill_inputs`, `compute_hit`,
//! `compute_rr`, `compute_rate`) on the same folded base, and every ledger
//! must reconcile exactly with `Evaluator::evaluate_target` — a nonzero
//! residual is an error, never a fudge factor.

use std::sync::Arc;

use crate::build::Evaluator;
use gd_model::build_spec::Build;
use gd_model::charsheet::CharConfig;
#[cfg(test)]
use gd_model::clear::ClearMeta;
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::items::Slot;
use gd_model::vocab::SparseStat;

/// A single ledger line: one damage term with its source chain.
#[derive(Debug, Clone)]
pub struct LedgerLine {
    /// Stage in the official order: base / conversion / pct / hit / resist /
    /// crit / rate / dps.
    pub stage: &'static str,
    /// Damage type (255 for global stages such as crit/rate/dps).
    pub dmg_type: u8,
    /// Stable identity for diffing across builds.
    pub key: String,
    /// Source chain: record path + field + level/stack count.
    pub source: String,
    pub value: f32,
}

/// The full damage ledger of one build's main skill.
#[derive(Debug, Clone)]
pub struct DamageLedger {
    pub lines: Vec<LedgerLine>,
    /// Per-type pre-resist damage after % bonuses.
    pub hit: [f32; N_TYPES],
    /// Per-type damage after target mitigation.
    pub final_per_type: [f32; N_TYPES],
    pub crit_mult: f32,
    pub rate: f32,
    pub dps: f32,
}

fn flat_avg(min: f32, max: f32) -> f32 {
    let mx = if max > 0.0 { max } else { min };
    (min + mx) * 0.5
}

/// One fold source of the character pool: a single build input folded in
/// isolation, so its contribution to every consumed stat is exact.
pub struct SourceFold {
    pub name: String,
    pub stats: Vec<(u16, f32)>,
}

/// The active exclusive skill of the build (the exclusive with the most
/// points), mirroring the fold's tie-break rule (first tree wins ties).
fn active_exclusive<'a>(ev: &Evaluator, build: &'a Build) -> Option<&'a str> {
    let mut best: Option<(&str, u8)> = None;
    for (path, &pts) in &build.skills.points {
        let Some(skill) = ev.find_skill(path) else {
            continue;
        };
        if skill.exclusive && pts > best.map(|(_, p)| p).unwrap_or(0) {
            best = Some((path.as_str(), pts));
        }
    }
    best.map(|(p, _)| p)
}

/// Fold every build input in isolation and return its exact contribution.
///
/// Every source is folded alone (character base, each gear piece, each set
/// tier, each allocated skill at its full-build effective level, with the
/// skill's allocated modifiers folded at their full-build level inside its
/// fold, each mastery bar, each devotion star) so the per-source values sum
/// exactly to the full-build fold — the folds are additive and the only
/// cross-source interactions (exclusive selection, gear-driven effective
/// levels, set tiers, modifier allocations) are reproduced per source.
pub fn fold_sources(ev: &Evaluator, build: &Build, cfg: &CharConfig) -> Vec<SourceFold> {
    let prepared = ev.prepare_gear_bonuses(build);
    fold_sources_prepared(&prepared, ev, cfg)
}

fn fold_sources_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &Evaluator,
    cfg: &CharConfig,
) -> Vec<SourceFold> {
    let build = prepared.build();
    fn push(out: &mut Vec<SourceFold>, sink: &mut [f32], name: String) {
        let stats: Vec<(u16, f32)> = sink
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let v: f32 = *v;
                if v.abs() > 1e-6 {
                    Some((i as u16, v))
                } else {
                    None
                }
            })
            .collect();
        if !stats.is_empty() {
            out.push(SourceFold { name, stats });
        }
    }
    let mut out = Vec::new();
    let mut sink = vec![0.0; ev.vocab.len()];

    // Character base.
    gd_model::charsheet::fold_character(&mut sink, ev.vocab, cfg);
    let name = "character base".to_string();
    push(&mut out, &mut sink, name);
    sink.fill(0.0);

    // Gear pieces: item, then each affix (folded with its base item present
    // and the base item's own stats subtracted), then augment, component.
    for slot in gd_model::items::SLOTS {
        let Some(item_path) = build.gear.items.get(slot).cloned() else {
            continue;
        };
        let mut b = Build::default();
        b.gear.items.insert(*slot, item_path.clone());
        ev.fold_gear(&mut sink, &mut [], &b);
        let name = format!("gear {} {}", slot.name(), item_path);
        push(&mut out, &mut sink, name);
        sink.fill(0.0);

        for (kind, map) in [
            ("prefix", &build.gear.prefix),
            ("suffix", &build.gear.suffix),
            ("ascended", &build.gear.ascended),
        ] {
            let Some(affix_path) = map.get(slot).cloned() else {
                continue;
            };
            let mut with = Build::default();
            with.gear.items.insert(*slot, item_path.clone());
            match kind {
                "prefix" => {
                    with.gear.prefix.insert(*slot, affix_path.clone());
                }
                "suffix" => {
                    with.gear.suffix.insert(*slot, affix_path.clone());
                }
                _ => {
                    with.gear.ascended.insert(*slot, affix_path.clone());
                }
            }
            ev.fold_gear(&mut sink, &mut [], &with);
            let mut item_only = vec![0.0; ev.vocab.len()];
            ev.fold_gear(&mut item_only, &mut [], &b);
            for (i, v) in sink.iter_mut().enumerate() {
                *v -= item_only[i];
            }
            let name = format!("gear {} {kind} {}", slot.name(), affix_path);
            push(&mut out, &mut sink, name);
            sink.fill(0.0);
        }
        // `fold_gear` skips slots without a base item, so addons are folded
        // through a mini-build with the base item present (the same calls
        // `fold_gear` performs, including the addon's granted skills, which
        // resolve their levels against the base item's level).
        if let Some(path) = build.gear.augment.get(slot).cloned() {
            let mut with = Build::default();
            with.gear.items.insert(*slot, item_path.clone());
            with.gear.augment.insert(*slot, path.clone());
            ev.fold_gear(&mut sink, &mut [], &with);
            let mut item_only = vec![0.0; ev.vocab.len()];
            ev.fold_gear(&mut item_only, &mut [], &b);
            for (i, v) in sink.iter_mut().enumerate() {
                *v -= item_only[i];
            }
            let name = format!("gear {} augment {}", slot.name(), path);
            push(&mut out, &mut sink, name);
            sink.fill(0.0);
        }
        if let Some(path) = build.gear.component.get(slot).cloned() {
            let mut with = Build::default();
            with.gear.items.insert(*slot, item_path.clone());
            with.gear.component.insert(*slot, path.clone());
            ev.fold_gear(&mut sink, &mut [], &with);
            let mut item_only = vec![0.0; ev.vocab.len()];
            ev.fold_gear(&mut item_only, &mut [], &b);
            for (i, v) in sink.iter_mut().enumerate() {
                *v -= item_only[i];
            }
            let name = format!("gear {} component {}", slot.name(), path);
            push(&mut out, &mut sink, name);
            sink.fill(0.0);
        }
    }
    if let Some(path) = build.gear.relic_bonus.clone() {
        let mut b = Build::default();
        b.gear.relic_bonus = Some(path.clone());
        // The relic base item is present so formula grants resolve against
        // its level exactly like the full fold; the base item's own stats
        // and grants are subtracted so this source stays bonus-only.
        if let Some(relic) = build.gear.items.get(&Slot::Relic) {
            b.gear.items.insert(Slot::Relic, relic.clone());
        }
        ev.fold_gear(&mut sink, &mut [], &b);
        let mut relic_only = vec![0.0; ev.vocab.len()];
        if b.gear.items.contains_key(&Slot::Relic) {
            let mut r = Build::default();
            r.gear
                .items
                .insert(Slot::Relic, b.gear.items[&Slot::Relic].clone());
            ev.fold_gear(&mut relic_only, &mut [], &r);
            for (i, v) in sink.iter_mut().enumerate() {
                *v -= relic_only[i];
            }
        }
        let name = format!("gear relic_bonus {}", path);
        push(&mut out, &mut sink, name);
        sink.fill(0.0);
    }

    // Set tiers: each equipped set's piece-count bonus, folded with only that
    // set's pieces equipped.
    let mut seen_sets: Vec<String> = Vec::new();
    for slot in gd_model::items::SLOTS {
        let Some(path) = build.gear.items.get(slot) else {
            continue;
        };
        let Some(sets) = ev.item_sets.get(path) else {
            continue;
        };
        for set_path in sets {
            if seen_sets.contains(set_path) {
                continue;
            }
            seen_sets.push(set_path.clone());
            let mut b = Build::default();
            let mut count = 0u32;
            for s2 in gd_model::items::SLOTS {
                if let Some(p) = build.gear.items.get(s2)
                    && let Some(ss) = ev.item_sets.get(p)
                    && ss.contains(set_path)
                {
                    b.gear.items.insert(*s2, p.clone());
                    count += 1;
                }
            }
            if count == 0 {
                continue;
            }
            ev.fold_sets(&mut sink, &mut [], &b);
            let name = format!("set {} ({} piece tier)", set_path, count);
            push(&mut out, &mut sink, name);
            sink.fill(0.0);
        }
    }

    // Skills: each allocated skill at its full-build effective level (full
    // gear so +skill bonuses apply), with the active-exclusive rule honored.
    let active = active_exclusive(ev, build).map(str::to_string);
    let mut skills: Vec<(&String, &u8)> = build.skills.points.iter().collect();
    skills.sort_by_key(|(path, _)| (*path).clone());
    for (path, pts) in skills {
        if *pts == 0 {
            continue;
        }
        if let Some(skill) = ev.find_skill(path)
            && skill.exclusive
            && active.as_deref() != Some(path.as_str())
        {
            continue; // its buff is off while another exclusive is toggled
        }
        let mut b = Build {
            classes: build.classes,
            gear: build.gear.clone(),
            ..Default::default()
        };
        b.skills.points.insert(path.clone(), *pts);
        // An allocated modifier of a permanent sheet skill folds inside its
        // parent's fold at the points present in the build
        // `fold_skills_scoped` receives; mirror the full-build allocations
        // so the modifier folds at its full-build level (folding the parent
        // alone would fold the modifier at level 0 and under-report every
        // stat the modifier grants by its level delta).
        if let Some(skill) = ev.find_skill(path)
            && Evaluator::is_permanent_sheet_skill(skill)
        {
            for mod_path in &skill.modifiers {
                if let Some(&mod_pts) = build.skills.points.get(mod_path) {
                    b.skills.points.insert(mod_path.clone(), mod_pts);
                }
            }
        }
        ev.fold_skills_scoped(&mut sink, &mut [], &b);
        let gear_bonus = prepared.skill_bonus(path);
        let name = format!(
            "skill {} @{} ({pts} pts + {gear_bonus} gear)",
            path,
            *pts + gear_bonus,
        );
        push(&mut out, &mut sink, name);
        sink.fill(0.0);
    }

    // Mastery bars.
    for (ci, class) in build.classes.iter().enumerate() {
        let m = build.mastery[ci];
        if m == 0 {
            continue;
        }
        let mut b = Build {
            classes: build.classes,
            gear: build.gear.clone(),
            ..Default::default()
        };
        b.mastery[ci] = m;
        ev.fold_skills_scoped(&mut sink, &mut [], &b);
        let tree = ev.tree(*class);
        let name = format!("mastery {} @{}", tree.name, m);
        push(&mut out, &mut sink, name);
        sink.fill(0.0);
    }

    // Devotion stars (exact-star representation).
    for star in &build.devotions.stars {
        let mut b = Build::default();
        b.devotions.stars.push(star.clone());
        ev.fold_devotions(&mut sink, &mut [], &b);
        let name = format!("devotion star {}", star);
        push(&mut out, &mut sink, name);
        sink.fill(0.0);
    }
    // Devotion constellations: every selected star of every constellation is
    // its own source (matching fold_devotions' per-star fold).
    for constellation in &build.devotions.constellations {
        let Some(stars) = ev.constellations.get(constellation) else {
            continue;
        };
        for star in stars {
            let mut b = Build::default();
            b.devotions.stars.push(star.clone());
            ev.fold_devotions(&mut sink, &mut [], &b);
            let name = format!("devotion star {}", star);
            push(&mut out, &mut sink, name);
            sink.fill(0.0);
        }
    }

    out
}

/// The provenance of one folded stat: every source that contributes to it,
/// with each source's exact contribution. The implementation renders
/// `why is fire% 214%` answers from this.
#[derive(Debug, Clone)]
pub struct StatProvenance {
    /// The stat field name.
    pub stat: String,
    /// The stat's total in the full fold.
    pub total: f32,
    /// (source label, contribution) per contributing fold source.
    pub sources: Vec<(String, f32)>,
}

/// Why a folded stat has its value: fold every build input in isolation
/// ([`fold_sources`]) and collect the sources contributing to the named
/// stat. The contributions sum to the stat's value in the full fold; a
/// source whose fold contains no value for the stat is omitted.
pub fn stat_provenance(
    ev: &Evaluator,
    build: &Build,
    cfg: &CharConfig,
    stat: &str,
) -> StatProvenance {
    let prepared = ev.prepare_gear_bonuses(build);
    stat_provenance_prepared(&prepared, ev, cfg, stat)
}

fn stat_provenance_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &Evaluator,

    cfg: &CharConfig,
    stat: &str,
) -> StatProvenance {
    let idx = ev.vocab.get(stat);
    let mut sources: Vec<(String, f32)> = Vec::new();
    let mut total = 0.0f32;
    if let Some(idx) = idx {
        for fold in fold_sources_prepared(prepared, ev, cfg) {
            let mut contribution = 0.0f32;
            for &(i, v) in &fold.stats {
                if i == idx {
                    contribution += v;
                }
            }
            if contribution != 0.0 {
                total += contribution;
                sources.push((fold.name, contribution));
            }
        }
    }
    StatProvenance {
        stat: stat.to_string(),
        total,
        sources,
    }
}

/// Render a `why is <stat> <total>?` answer: one line per contributing
/// source with its exact contribution, then the sum.
pub fn render_stat_provenance(p: &StatProvenance) -> String {
    let mut out = format!("why is {} = {}?\n", p.stat, p.total);
    if p.sources.is_empty() {
        out.push_str("  (no contributing source in the build)\n");
        return out;
    }
    for (name, value) in &p.sources {
        out.push_str(&format!("  {name}: {value}\n"));
    }
    let sum: f32 = p.sources.iter().map(|(_, v)| v).sum();
    out.push_str(&format!("  = {sum}\n"));
    out
}

/// Build the full damage ledger through the ledger cache: identical
/// (build, main skill, target, set-conversion flag, evaluation identity)
/// requests are served from the evaluator's cache instead of re-folding and
/// re-deriving every line. Exactness is the cache's usual signature + combat
/// identity verification.
pub fn build_ledger_cached(
    ev: &Evaluator,
    build: &Build,
    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<DamageLedger, String> {
    build_ledger_cached_prepared(
        ev,
        build,
        skill_path,
        target,
        combat_stats,
        include_set_bonuses,
        cfg,
    )
}

fn build_ledger_cached_prepared(
    ev: &Evaluator,
    build: &Build,
    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<DamageLedger, String> {
    let (sig, build_hash) = ev.build_sig_and_hash(build);
    let identity = ev.eval_identity();
    let key = crate::cache::LedgerKey {
        build: build_hash,
        skill: ev.main_skill_hash(Some(skill_path)),
        target: crate::hashes::hash_target(target),
        flag: include_set_bonuses,
        cfg: ev.cfg_hash(cfg),
        roll: identity.roll_key(),
        semantics: identity.semantics_key(),
    };
    // Lazy: the snapshot is resolved only inside the miss closure, so a
    // cache hit pays no prepare.
    let ledger = ev
        .cache
        .ledger_get_or(&key, &identity, &sig, combat_stats, || {
            let prepared = ev.prepare_gear_bonuses(build);
            build_ledger_prepared(
                &prepared,
                ev,
                skill_path,
                target,
                combat_stats,
                include_set_bonuses,
                cfg,
            )
            .map(Arc::new)
        })?;
    Ok((*ledger).clone())
}

/// Source-tagged gear conversions, mirroring `Evaluator::gear_conversions`
/// (including the main-hand exclusion and the optional set tier).
pub fn gear_conversions_sourced(
    ev: &Evaluator,
    build: &Build,
    include_sets: bool,
) -> Vec<(String, u8, u8, f32)> {
    let mut out: Vec<(String, u8, u8, f32)> = Vec::new();
    let mut add = |src: &str, c: &(u8, u8, f32)| out.push((src.to_string(), c.0, c.1, c.2));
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
            // The main-hand weapon's own conversions apply to the weapon
            // damage only and are applied inside the hit pipeline; including
            // them here would double-count.
            if *slot != Slot::MainHand {
                for c in &item.conversions {
                    add(&item.path, c);
                }
            }
        }
        for affix_map in [&build.gear.prefix, &build.gear.suffix] {
            if let Some(path) = affix_map.get(slot)
                && let Some(affix) = ev
                    .items
                    .prefixes
                    .iter()
                    .chain(ev.items.suffixes.iter())
                    .find(|a| a.path == *path)
            {
                for c in &affix.conversions {
                    add(&affix.path, c);
                }
            }
        }
        if let Some(path) = build.gear.ascended.get(slot)
            && let Some(affix) = ev.items.prefixes.iter().find(|item| item.path == *path)
        {
            for conversion in &affix.conversions {
                add(&affix.path, conversion);
            }
        }
        if let Some(path) = build.gear.augment.get(slot)
            && let Some(addon) = ev.items.augments.iter().find(|a| a.path == *path)
        {
            for c in &addon.conversions {
                add(&addon.path, c);
            }
        }
        if let Some(path) = build.gear.component.get(slot)
            && let Some(addon) = ev.items.components.iter().find(|a| a.path == *path)
        {
            for c in &addon.conversions {
                add(&addon.path, c);
            }
        }
    }
    if let Some(path) = build.gear.relic_bonus.as_deref()
        && let Some(bonus) = ev
            .items
            .relic_bonuses
            .iter()
            .find(|candidate| candidate.path == path)
    {
        for c in &bonus.conversions {
            add(&bonus.path, c);
        }
    }
    if include_sets {
        let mut seen: Vec<String> = Vec::new();
        for slot in gd_model::items::SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            let Some(sets) = ev.item_sets.get(path) else {
                continue;
            };
            for set_path in sets {
                if seen.contains(set_path) {
                    continue;
                }
                seen.push(set_path.clone());
                let Some(rec) = ev.sets.get(set_path) else {
                    continue;
                };
                let mut count = 0u32;
                for s2 in gd_model::items::SLOTS {
                    if let Some(p) = build.gear.items.get(s2)
                        && let Some(ss) = ev.item_sets.get(p)
                        && ss.contains(set_path)
                    {
                        count += 1;
                    }
                }
                if count > 0
                    && let Some(c) = rec.conversions.get((count as usize).saturating_sub(1))
                {
                    out.push((
                        format!("set {} ({} piece tier)", set_path, count),
                        c.0,
                        c.1,
                        c.2,
                    ));
                }
            }
        }
    }
    out
}

/// Build the full damage ledger for a build's main skill.
///
/// The build's base is folded exactly like `Evaluator::evaluate_target` and
/// the ledger's arithmetic reuses the pipeline's own helpers; a residual
/// against the pipeline is an error, never a fudge factor.
#[allow(clippy::needless_range_loop)]
pub fn build_ledger(
    ev: &Evaluator,
    build: &Build,
    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<DamageLedger, String> {
    let prepared = ev.prepare_gear_bonuses(build);
    build_ledger_prepared(
        &prepared,
        ev,
        skill_path,
        target,
        combat_stats,
        include_set_bonuses,
        cfg,
    )
}

fn build_ledger_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &Evaluator,

    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<DamageLedger, String> {
    let build = prepared.build();
    let skill = ev
        .find_action_skill(skill_path)
        .ok_or_else(|| format!("main skill {skill_path} not indexed"))?;
    let mut lines: Vec<LedgerLine> = Vec::new();
    let mut scratch = Vec::new();
    let (mut folded, mut folded_pool, folded_combat) =
        crate::build::fold_build_base_prepared(prepared, cfg);
    let raw_sheet = gd_model::charsheet::compute_sheet_refs(&folded, &ev.sheet_refs);
    let combat_stats = if combat_stats.is_empty() {
        &folded_combat
    } else {
        combat_stats
    };
    let gear_convs_plain = ev.gear_conversions(build, include_set_bonuses);
    let gear_convs = gear_conversions_sourced(ev, build, include_set_bonuses);
    let mut plain_sorted: Vec<(u8, u8, u32)> = gear_convs_plain
        .iter()
        .map(|(s, d, p)| (*s, *d, p.to_bits()))
        .collect();
    plain_sorted.sort();
    let mut sourced_sorted: Vec<(u8, u8, u32)> = gear_convs
        .iter()
        .map(|(_, s, d, p)| (*s, *d, p.to_bits()))
        .collect();
    sourced_sorted.sort();
    if plain_sorted != sourced_sorted {
        return Err("ledger gear-conversion mirror diverges from the pipeline".to_string());
    }
    let r = &ev.refs;
    // ---- the buff-weighted combat base ----
    // Mirror `evaluate_targets_fold` exactly: a raw-base probe produces the
    // isolated rate the fold's §8.1 uptimes ride on; when any modeled proc
    // carries a stat window, every stage below runs on the weighted base.
    // The timed self-buff fold composes into the same
    // combat base (the probe stays genuinely unbuffed — the sheet fold skips
    // those records); its weighted contribution merges first, then the proc
    // payload fold stacks on top.
    let timed_fold_owned = if ev.has_timed_buffs(build) {
        let fold = ev.timed_buff_fold_prepared(prepared);
        fold.has_stats().then_some(fold)
    } else {
        None
    };
    let apply_timed = |folded: &mut Vec<f32>, folded_pool: &mut Vec<f32>| {
        if let Some(timed) = &timed_fold_owned {
            let mut b = folded.clone();
            let mut m = folded_pool.clone();
            ev.apply_timed_buff_fold(timed, &mut b, &mut m);
            *folded = b;
            *folded_pool = m;
        }
    };
    let buff_fold = if ev.has_foldable_payloads(build) {
        let probe_inputs =
            ev.collect_skill_inputs_prepared(prepared, &folded, skill, combat_stats, &mut scratch);
        let probe_base = scratch.as_slice();
        let probe_sheet = gd_model::charsheet::compute_sheet_refs(probe_base, &ev.sheet_refs);
        let global_cdr_probe = if r.cooldown_reduction == u16::MAX {
            0.0
        } else {
            probe_base[r.cooldown_reduction as usize]
        };
        let probe_hr = ev.compute_hit(
            probe_base,
            &folded_pool,
            &probe_inputs,
            &gear_convs_plain,
            build,
            probe_inputs.level,
            skill,
        );
        let probe_rate = ev.compute_rate_prepared(
            prepared,
            &probe_sheet,
            &probe_inputs.stats,
            skill,
            probe_hr.is_weapon_skill,
            probe_hr.base_aps,
            global_cdr_probe,
        );
        let fold = ev.static_buff_fold(build, target, &raw_sheet, probe_rate.rate as f64);
        apply_timed(&mut folded, &mut folded_pool);
        if fold.has_stats() {
            let (cb, cm) = fold.combat_vectors(&folded, &folded_pool);
            folded = cb;
            folded_pool = cm;
        }
        Some(fold)
    } else {
        apply_timed(&mut folded, &mut folded_pool);
        None
    };
    let mut scratch_combat = Vec::new();
    let inputs = ev.collect_skill_inputs_prepared(
        prepared,
        &folded,
        skill,
        combat_stats,
        &mut scratch_combat,
    );
    let base = scratch_combat.as_slice();
    let sheet = gd_model::charsheet::compute_sheet_refs(base, &ev.sheet_refs);
    let hr = ev.compute_hit(
        base,
        &folded_pool,
        &inputs,
        &gear_convs_plain,
        build,
        inputs.level,
        skill,
    );
    let rr = ev.compute_rr_prepared(prepared, base, target.freeze_eligible);

    // ---- base stage: flat damage terms ----
    let flat_of = |stats: &[SparseStat], t: u8| -> (f32, f32, f32) {
        let mut mn = 0.0f32;
        let mut mx = 0.0f32;
        let mut single = 0.0f32;
        for &(i, v) in stats {
            if r.flat_min[t as usize] != u16::MAX && i == r.flat_min[t as usize] {
                mn += v;
            }
            if r.flat_max[t as usize] != u16::MAX && i == r.flat_max[t as usize] {
                mx += v;
            }
            if r.flat[t as usize] != u16::MAX && i == r.flat[t as usize] {
                single += v;
            }
        }
        (mn, mx, single)
    };
    // Main skill and its tree modifiers (allocated).
    let fields_of = |stats: &[SparseStat], t: u8| -> String {
        let mut names: Vec<String> = Vec::new();
        for &(i, _) in stats {
            if r.flat_min[t as usize] != u16::MAX && i == r.flat_min[t as usize] {
                names.push(ev.vocab.name(i).to_string());
            }
            if r.flat_max[t as usize] != u16::MAX && i == r.flat_max[t as usize] {
                names.push(ev.vocab.name(i).to_string());
            }
            if r.flat[t as usize] != u16::MAX && i == r.flat[t as usize] {
                names.push(ev.vocab.name(i).to_string());
            }
        }
        names.dedup();
        names.join("+")
    };
    let mut skill_sources: Vec<(String, Vec<SparseStat>, String)> = Vec::new();
    let pts = build.skills.points.get(&skill.path).copied().unwrap_or(0);
    skill_sources.push((
        skill.path.clone(),
        ev.skill_at(skill, inputs.level).to_vec(),
        format!("{} pts + {} gear", pts, prepared.skill_bonus(&skill.path)),
    ));
    for mod_path in &skill.modifiers {
        let Some(&mpts) = build.skills.points.get(mod_path) else {
            continue;
        };
        if mpts == 0 {
            continue;
        }
        if let Some(m) = ev.find_skill(mod_path) {
            let mlevel = (mpts + prepared.skill_bonus(mod_path)).min(m.ultimate);
            skill_sources.push((
                mod_path.clone(),
                ev.skill_at(m, mlevel).to_vec(),
                format!("{} pts + {} gear", mpts, prepared.skill_bonus(mod_path)),
            ));
        }
    }
    // Per-type totals, in the pipeline's pooling semantics.
    let mut skill_min = [0.0f32; N_TYPES];
    let mut skill_max = [0.0f32; N_TYPES];
    let mut skill_single = [0.0f32; N_TYPES];
    for (record, stats, level_note) in &skill_sources {
        for t in 0..N_TYPES {
            let (mn, mx, single) = flat_of(stats, t as u8);
            if mn == 0.0 && mx == 0.0 && single == 0.0 {
                continue;
            }
            let avg = flat_avg(mn + single, mx + single);
            lines.push(LedgerLine {
                stage: "base",
                dmg_type: t as u8,
                key: format!("base:{}:skill:{}", t, record),
                source: format!(
                    "{} {} @{} ({})",
                    record,
                    fields_of(stats, t as u8),
                    level_note,
                    if single != 0.0 {
                        "single-value"
                    } else {
                        "min/max"
                    }
                ),
                value: avg,
            });
            skill_min[t] += mn;
            skill_max[t] += if mx > 0.0 { mx } else { mn };
            skill_single[t] += single;
        }
        // Flat elemental damage splits 1/3 into each of fire, cold, and
        // lightning (official rule).
        let elemental = |idx: u16| {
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
        let emn = elemental(r.ele_flat_min);
        let emx = elemental(r.ele_flat_max);
        let esg = elemental(r.ele_flat);
        if emn != 0.0 || emx != 0.0 || esg != 0.0 {
            let avg = flat_avg(emn + esg, emx + esg);
            for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
                lines.push(LedgerLine {
                    stage: "base",
                    dmg_type: t,
                    key: format!("base:{}:skill:{}", t, record),
                    source: format!(
                        "{} offensiveElementalMin/Max @{} (1/3 each)",
                        record, level_note
                    ),
                    value: avg / 3.0,
                });
                skill_min[t as usize] += emn / 3.0;
                skill_max[t as usize] += (if emx > 0.0 { emx } else { emn }) / 3.0;
                skill_single[t as usize] += esg / 3.0;
            }
        }
    }
    // Item skill modifiers.
    for modifier in &inputs.item_modifiers {
        for t in 0..N_TYPES {
            let (mn, mx, single) = flat_of(&modifier.stats, t as u8);
            if mn == 0.0 && mx == 0.0 && single == 0.0 {
                continue;
            }
            let avg = flat_avg(mn + single, mx + single);
            lines.push(LedgerLine {
                stage: "base",
                dmg_type: t as u8,
                key: format!("base:{}:itemmod:{}", t, modifier.modifier_skill),
                source: format!(
                    "{} -> {} {} (item skill modifier)",
                    modifier.modifier_skill,
                    modifier.modified_skill,
                    fields_of(&modifier.stats, t as u8)
                ),
                value: avg,
            });
            skill_min[t] += mn;
            skill_max[t] += if mx > 0.0 { mx } else { mn };
            skill_single[t] += single;
        }
        let elemental = |idx: u16| {
            if idx == u16::MAX {
                0.0
            } else {
                modifier
                    .stats
                    .iter()
                    .filter(|(i, _)| *i == idx)
                    .map(|(_, v)| *v)
                    .sum()
            }
        };
        let emn = elemental(r.ele_flat_min);
        let emx = elemental(r.ele_flat_max);
        let esg = elemental(r.ele_flat);
        if emn != 0.0 || emx != 0.0 || esg != 0.0 {
            let avg = flat_avg(emn + esg, emx + esg);
            for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
                lines.push(LedgerLine {
                    stage: "base",
                    dmg_type: t,
                    key: format!("base:{}:itemmod:{}", t, modifier.modifier_skill),
                    source: format!(
                        "{} -> {} offensiveElementalMin/Max (item skill modifier, 1/3 each)",
                        modifier.modifier_skill, modifier.modified_skill
                    ),
                    value: avg / 3.0,
                });
                skill_min[t as usize] += emn / 3.0;
                skill_max[t as usize] += (if emx > 0.0 { emx } else { emn }) / 3.0;
                skill_single[t as usize] += esg / 3.0;
            }
        }
    }
    // Global flat from fold sources (the weapon item's own flat enters via
    // the weapon pool and is excluded here).
    let mut sources = fold_sources_prepared(prepared, ev, cfg);
    // Each folded payload window is its own attributable source,
    // so the pct/resist stages reconcile exactly against the weighted
    // pipeline base (per-source attribution sums to the full fold).
    if let Some(fold) = &buff_fold {
        for term in &fold.terms {
            if term.stats.is_empty() {
                continue;
            }
            let kind = match term.kind {
                Some(crate::procstream::PayloadKind::PlayerBuff) => "player buff",
                _ => "enemy debuff",
            };
            sources.push(SourceFold {
                name: format!(
                    "proc payload {} ({} window, uptime {:.3})",
                    term.skill, kind, term.uptime
                ),
                stats: term.stats.clone(),
            });
        }
    }
    let weapon_item = build
        .gear
        .items
        .get(&Slot::MainHand)
        .cloned()
        .map(|p| format!("gear {} {}", Slot::MainHand.name(), p));
    let offhand_weapon = build.gear.items.get(&Slot::OffHand).cloned().filter(|p| {
        ev.items
            .by_path
            .get(p)
            .and_then(|&id| ev.items.items.get(id as usize))
            .is_some_and(|i| i.attack_speed_tag.is_some())
    });
    let offhand_name = offhand_weapon.map(|p| format!("gear {} {}", Slot::OffHand.name(), p));
    let mut global_min = [0.0f32; N_TYPES];
    let mut global_max = [0.0f32; N_TYPES];
    let mut global_single = [0.0f32; N_TYPES];
    for source in &sources {
        if Some(&source.name) == weapon_item.as_ref() || Some(&source.name) == offhand_name.as_ref()
        {
            continue;
        }
        for t in 0..N_TYPES {
            let (mn, mx, single) = flat_of(&source.stats, t as u8);
            if mn == 0.0 && mx == 0.0 && single == 0.0 {
                continue;
            }
            let avg = flat_avg(mn + single, mx + single);
            lines.push(LedgerLine {
                stage: "base",
                dmg_type: t as u8,
                key: format!("base:{}:global:{}", t, source.name),
                source: format!(
                    "{} {} (global flat)",
                    source.name,
                    fields_of(&source.stats, t as u8)
                ),
                value: avg,
            });
            global_min[t] += mn;
            global_max[t] += if mx > 0.0 { mx } else { mn };
            global_single[t] += single;
        }
        let elemental = |idx: u16| {
            if idx == u16::MAX {
                0.0
            } else {
                source
                    .stats
                    .iter()
                    .filter(|(i, _)| *i == idx)
                    .map(|(_, v)| *v)
                    .sum()
            }
        };
        let emn = elemental(r.ele_flat_min);
        let emx = elemental(r.ele_flat_max);
        let esg = elemental(r.ele_flat);
        if emn != 0.0 || emx != 0.0 || esg != 0.0 {
            let avg = flat_avg(emn + esg, emx + esg);
            for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
                lines.push(LedgerLine {
                    stage: "base",
                    dmg_type: t,
                    key: format!("base:{}:global:{}", t, source.name),
                    source: format!(
                        "{} offensiveElementalMin/Max (global flat, 1/3 each)",
                        source.name
                    ),
                    value: avg / 3.0,
                });
                global_min[t as usize] += emn / 3.0;
                global_max[t as usize] += (if emx > 0.0 { emx } else { emn }) / 3.0;
                global_single[t as usize] += esg / 3.0;
            }
        }
    }
    // Weapon pool (only when the skill has weapon damage).
    let mut weapon_pool = [0.0f32; N_TYPES];
    if let Some(path) = build.gear.items.get(&Slot::MainHand).cloned()
        && let Some(item) = ev
            .items
            .by_path
            .get(&path)
            .and_then(|&id| ev.items.items.get(id as usize))
    {
        for t in 0..N_TYPES {
            let (mn, mx, single) = flat_of(&item.stats, t as u8);
            if mn == 0.0 && mx == 0.0 && single == 0.0 {
                continue;
            }
            let avg = flat_avg(mn + single, mx + single);
            weapon_pool[t] = avg * hr.wpct_factor;
            lines.push(LedgerLine {
                stage: "base",
                dmg_type: t as u8,
                key: format!("base:{}:weapon:{}", t, path),
                source: format!(
                    "{} {} (weapon pool, x{:.1}% weapon damage)",
                    path,
                    fields_of(&item.stats, t as u8),
                    hr.wpct_factor * 100.0
                ),
                value: weapon_pool[t],
            });
        }
    }

    // ---- conversion stage ----
    // Skill conversions carry their source record; gear conversions theirs.
    let mut conv_sourced: Vec<(String, u8, u8, f32)> = Vec::new();
    for (src, dst, pct) in &skill.conversions {
        conv_sourced.push((skill.path.clone(), *src, *dst, *pct));
    }
    for mod_path in &skill.modifiers {
        let Some(&mpts) = build.skills.points.get(mod_path) else {
            continue;
        };
        if mpts == 0 {
            continue;
        }
        if let Some(m) = ev.find_skill(mod_path) {
            for c in &m.conversions {
                conv_sourced.push((mod_path.clone(), c.0, c.1, c.2));
            }
        }
    }
    for modifier in &inputs.item_modifiers {
        for c in &modifier.conversions {
            conv_sourced.push((modifier.modifier_skill.clone(), c.0, c.1, c.2));
        }
    }
    // The shapeshift form's transmuter converts its granted attack (the same
    // rule `collect_skill_inputs` applies for the pipeline).
    if let Some(shape) = ev.trees.iter().flat_map(|t| &t.skills).find(|s| {
        s.granted_attack.as_deref() == Some(skill.path.as_str())
            && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
    }) {
        for mod_path in &shape.modifiers {
            let Some(&mpts) = build.skills.points.get(mod_path) else {
                continue;
            };
            if mpts == 0 {
                continue;
            }
            if let Some(m) = ev.find_skill(mod_path) {
                let targets_granted = m.sub_skill.as_deref().is_some_and(|p| p == skill.path);
                let is_form_effect = !m.conversions.is_empty();
                if !targets_granted && !is_form_effect {
                    continue;
                }
                for c in &m.conversions {
                    conv_sourced.push((mod_path.clone(), c.0, c.1, c.2));
                }
            }
        }
    }
    let mut pre_pct = [0.0f32; N_TYPES];
    let mut converted_in = [0.0f32; N_TYPES];
    let mut d = [0.0f32; N_TYPES];
    for t in 0..N_TYPES {
        d[t] = hr.flat[t] + hr.global_flat[t] + hr.weapon[t] * hr.wpct_factor;
        pre_pct[t] = d[t];
    }
    for t in 0..N_TYPES {
        for (source, src, dst, pct) in &conv_sourced {
            if *src == t as u8 {
                let amount = d[t] * pct / 100.0;
                d[t] -= amount;
                pre_pct[t] -= amount;
                converted_in[*dst as usize] += amount;
                lines.push(LedgerLine {
                    stage: "conversion",
                    dmg_type: t as u8,
                    key: format!("conv:{}:{}:{}", t, dst, source),
                    source: format!(
                        "{}: {:.0}% {} -> {} of {:.1}",
                        source,
                        pct,
                        damage::type_name(*src),
                        damage::type_name(*dst),
                        d[t] + amount
                    ),
                    value: amount,
                });
            }
        }
        for (source, src, dst, pct) in &gear_convs {
            if *src == t as u8 {
                let amount = d[t] * pct / 100.0;
                d[t] -= amount;
                pre_pct[t] -= amount;
                converted_in[*dst as usize] += amount;
                lines.push(LedgerLine {
                    stage: "conversion",
                    dmg_type: t as u8,
                    key: format!("conv:{}:{}:{}", t, dst, source),
                    source: format!(
                        "{}: {:.0}% {} -> {} of {:.1}",
                        source,
                        pct,
                        damage::type_name(*src),
                        damage::type_name(*dst),
                        d[t] + amount
                    ),
                    value: amount,
                });
            }
        }
        // Armor piercing: converts only the weapon-damage pool.
        if t as u8 == damage::PHYS && hr.ap_pct > 0.0 {
            let pool = hr.global_flat[t] + hr.weapon[t] * hr.wpct_factor;
            let amount = pool * hr.ap_pct / 100.0;
            d[t] -= amount;
            pre_pct[t] -= amount;
            converted_in[damage::PIERCE as usize] += amount;
            let ap_source = build
                .gear
                .items
                .get(&Slot::MainHand)
                .cloned()
                .unwrap_or_default();
            lines.push(LedgerLine {
                stage: "conversion",
                dmg_type: t as u8,
                key: format!("conv:{}:{}:armorpiercing", t, damage::PIERCE),
                source: format!(
                    "{} armor piercing: {:.0}% of weapon-damage pool {:.1} -> {}",
                    ap_source,
                    hr.ap_pct,
                    pool,
                    damage::type_name(damage::PIERCE)
                ),
                value: amount,
            });
        }
    }

    // ---- pct stage ----
    // Character-side % bonuses, per source.
    let mut pct_per_type: Vec<Vec<(String, f32)>> = vec![Vec::new(); N_TYPES];
    let mut pct_elemental: Vec<(String, f32)> = Vec::new();
    let mut pct_global: Vec<(String, f32)> = Vec::new();
    let mut gated_per_type: Vec<Vec<(String, f32)>> = vec![Vec::new(); N_TYPES];
    for source in &sources {
        let routing = ev.bonus_routing(&source.stats);
        for &(idx, v) in &source.stats {
            if v.abs() < 1e-6 {
                continue;
            }
            if let Some(types) = routing.target(idx) {
                let value = v * routing.ev_factor(idx);
                for &t in types {
                    gated_per_type[t as usize].push((source.name.clone(), value));
                }
                continue;
            }
            if routing.machinery.contains(&idx) {
                continue;
            }
            for t in 0..N_TYPES {
                if r.pct[t] != u16::MAX && idx == r.pct[t] {
                    pct_per_type[t].push((source.name.clone(), v));
                }
            }
            if idx
                == ev
                    .vocab
                    .get("offensiveElementalModifier")
                    .unwrap_or(u16::MAX)
            {
                pct_elemental.push((source.name.clone(), v));
            }
            if idx == r.dmg_mult || idx == r.total_dmg {
                pct_global.push((source.name.clone(), v));
            }
        }
    }
    let mut pct_eff = [0.0f32; N_TYPES];
    for t in 0..N_TYPES {
        for (src, v) in &pct_per_type[t] {
            lines.push(LedgerLine {
                stage: "pct",
                dmg_type: t as u8,
                key: format!("pct:{}:{}", t, src),
                source: format!("{} offensive{}Modifier", src, damage::field_name(t as u8)),
                value: *v,
            });
        }
        let base_sum: f32 = pct_per_type[t].iter().map(|(_, v)| v).sum();
        pct_eff[t] = base_sum.max(0.0); // pipeline clamps the per-type pool
    }
    for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
        for (src, v) in &pct_elemental {
            lines.push(LedgerLine {
                stage: "pct",
                dmg_type: t,
                key: format!("pct:{}:elemental:{}", t, src),
                source: format!("{} offensiveElementalModifier", src),
                value: *v,
            });
            pct_eff[t as usize] += v;
        }
    }
    for (src, v) in &pct_global {
        for t in 0..N_TYPES {
            lines.push(LedgerLine {
                stage: "pct",
                dmg_type: t as u8,
                key: format!("pct:{}:global:{}", t, src),
                source: format!(
                    "{} offensiveDamageMultModifier/offensiveTotalDamageModifier",
                    src
                ),
                value: *v,
            });
            pct_eff[t] += v;
        }
    }
    for t in 0..N_TYPES {
        for (src, v) in &gated_per_type[t] {
            lines.push(LedgerLine {
                stage: "pct",
                dmg_type: t as u8,
                key: format!("pct:{}:chance:{}", t, src),
                source: format!("{} chance-gated modifier (expected value)", src),
                value: *v,
            });
        }
        pct_eff[t] += gated_per_type[t].iter().map(|(_, v)| *v).sum::<f32>();
    }
    // Skill-side terms, per record. A chance-gated modifier is handled by
    // the additive expected-value line below, not as a bare term.
    for (record, stats, _) in &skill_sources {
        let routing = ev.bonus_routing(stats);
        let mut per_t = [0.0f32; N_TYPES];
        for &(i, v) in stats {
            if !routing.is_empty()
                && (routing.machinery.contains(&i) || routing.target(i).is_some())
            {
                continue;
            }
            for t in 0..N_TYPES {
                if r.pct[t] != u16::MAX && i == r.pct[t] {
                    per_t[t] += v;
                }
            }
            if i == ev
                .vocab
                .get("offensiveElementalModifier")
                .unwrap_or(u16::MAX)
                && routing.target(i).is_none()
            {
                for &t in &[damage::FIRE, damage::COLD, damage::LIGHTNING] {
                    per_t[t as usize] += v;
                }
            }
        }
        for t in 0..N_TYPES {
            let v = per_t[t];
            if v.abs() > 1e-6 {
                lines.push(LedgerLine {
                    stage: "pct",
                    dmg_type: t as u8,
                    key: format!("pct:{}:term:{}", t, record),
                    source: format!(
                        "{} offensive{}Modifier (skill-side term)",
                        record,
                        damage::field_name(t as u8)
                    ),
                    value: v,
                });
                pct_eff[t] += v.abs(); // the pipeline applies |term|
            }
        }
    }
    // Chance-gated skill-local modifiers join the same additive pool. Their
    // values were expected-value weighted while collecting SkillInputs.
    for t in 0..N_TYPES {
        let value = inputs.bonus[t];
        if value.abs() > 1e-6 {
            lines.push(LedgerLine {
                stage: "pct",
                dmg_type: t as u8,
                key: format!("pct:{}:chance-gated-skill", t),
                source: format!("chance-gated skill modifier expected value ({:.1})", value,),
                value,
            });
            pct_eff[t] += value;
        }
    }
    // Per-type hit: (own pool after conversion + converted-in) x (1 + pct/100),
    // reproducing compute_hit exactly.
    let mut hit = [0.0f32; N_TYPES];
    for t in 0..N_TYPES {
        let mult = 1.0 + pct_eff[t] / 100.0;
        hit[t] = (pre_pct[t] + converted_in[t]) * mult;
        lines.push(LedgerLine {
            stage: "hit",
            dmg_type: t as u8,
            key: format!("hit:{}", t),
            source: format!(
                "hit[{}] = ({:.1} own + {:.1} converted-in) x (1 + {:.2}% / 100)",
                damage::type_name(t as u8),
                pre_pct[t],
                converted_in[t],
                pct_eff[t]
            ),
            value: hit[t],
        });
    }

    // ---- resist stage ----
    for t in 0..N_TYPES {
        for source in &sources {
            for &(idx, v) in &source.stats {
                if v != 0.0 && r.rr_pct[idx as usize] == t as u8 {
                    lines.push(LedgerLine {
                        stage: "resist",
                        dmg_type: t as u8,
                        key: format!("resist:stack:{}:{}", t, source.name),
                        source: format!(
                            "{} \"-X% Resistance\" ({})",
                            source.name,
                            ev.vocab.name(idx)
                        ),
                        value: v,
                    });
                }
                // The proc-debuff slots route through
                // `rr_debuff` (negative value -> stack RR), mirroring
                // compute_rr's consumption.
                if v < 0.0 && r.rr_debuff[idx as usize].contains(&(t as u8)) {
                    lines.push(LedgerLine {
                        stage: "resist",
                        dmg_type: t as u8,
                        key: format!("resist:stack:{}:{} (debuff slot)", t, source.name),
                        source: format!(
                            "{} enemy resist debuff ({})",
                            source.name,
                            ev.vocab.name(idx)
                        ),
                        value: -v,
                    });
                }
            }
        }
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = ev.find_skill(path) else {
                continue;
            };
            if Evaluator::is_permanent_sheet_skill(skill) {
                continue;
            }
            if skill.rr_freezebound && !target.freeze_eligible {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            for &(i, v) in ev.skill_at(skill, level) {
                if v < 0.0
                    && let Some(tt) = r.resists.iter().position(|idx| *idx == i)
                    && tt == t
                {
                    lines.push(LedgerLine {
                        stage: "resist",
                        dmg_type: t as u8,
                        key: format!("resist:stack:{}:debuff:{}", t, skill.path),
                        source: format!(
                            "{} defensive{} debuff @lvl {}",
                            skill.path,
                            damage::field_name(t as u8),
                            level
                        ),
                        value: -v,
                    });
                }
            }
        }
        // Pet-debuff RR (e.g. Thermite Mines): the pet's debuff stats are
        // overlaid into the evaluation base as "-X% Resistance".
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = ev.find_skill(path) else {
                continue;
            };
            let Some(debuff) = &skill.pet_debuff else {
                continue;
            };
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            let Some(stats) = debuff.get((level as usize).saturating_sub(1).min(debuff.len() - 1))
            else {
                continue;
            };
            for &(i, v) in stats {
                if v < 0.0 {
                    for &tt in r.rr_debuff[i as usize] {
                        if tt == t as u8 {
                            lines.push(LedgerLine {
                                stage: "resist",
                                dmg_type: t as u8,
                                key: format!("resist:stack:{}:pet:{}", t, skill.path),
                                source: format!(
                                    "{} pet debuff @lvl {} ({})",
                                    skill.path,
                                    level,
                                    ev.vocab.name(i)
                                ),
                                value: -v,
                            });
                        }
                    }
                }
            }
        }
        if rr.reduced[t] != 0.0 {
            lines.push(LedgerLine {
                stage: "resist",
                dmg_type: t as u8,
                key: format!("resist:reduced:{}", t),
                source: format!(
                    "strongest \"% Reduced\" for {}: {:.1}%",
                    damage::type_name(t as u8),
                    rr.reduced[t]
                ),
                value: rr.reduced[t],
            });
        }
        if rr.flat[t] != 0.0 {
            lines.push(LedgerLine {
                stage: "resist",
                dmg_type: t as u8,
                key: format!("resist:flat:{}", t),
                source: format!(
                    "strongest \"X Reduced\" for {}: {:.1}",
                    damage::type_name(t as u8),
                    rr.flat[t]
                ),
                value: rr.flat[t],
            });
        }
    }

    // ---- crit / rate stages ----
    let crit_mult = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct);
    lines.push(LedgerLine {
        stage: "crit",
        dmg_type: 255,
        key: "crit:mult".to_string(),
        source: format!(
            "crit_mult(OA {:.0}, target DA {:.0}, crit damage {:.1}%)",
            sheet.oa, target.da, sheet.crit_damage_pct
        ),
        value: crit_mult,
    });
    let global_cdr = if r.cooldown_reduction == u16::MAX {
        0.0
    } else {
        base[r.cooldown_reduction as usize]
    };
    let rate_terms = ev.compute_rate_prepared(
        prepared,
        &sheet,
        &inputs.stats,
        skill,
        hr.is_weapon_skill,
        hr.base_aps,
        global_cdr,
    );
    lines.push(LedgerLine {
        stage: "rate",
        dmg_type: 255,
        key: "rate:cooldown".to_string(),
        source: format!(
            "skillCooldownTime {:.3}s @{} -> post-CDR {:.3}s (local {:.1}%, global {:.1}%)",
            rate_terms.raw_cooldown,
            inputs.level,
            rate_terms.cooldown,
            rate_terms.local_cooldown_reduction,
            global_cdr
        ),
        value: rate_terms.cooldown,
    });
    let mut reset_sources: Vec<String> = Vec::new();
    if rate_terms.reset_chance > 0.0 {
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = ev.find_skill(path) else {
                continue;
            };
            if skill.exclusive {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            let mut chance = 0.0;
            let mut reduction = 0.0;
            for &(i, v) in ev.skill_at(skill, level) {
                if i == r.cooldown_reduction {
                    reduction = v;
                } else if ev.vocab.name(i) == "skillCooldownReductionChance" {
                    chance = v;
                }
            }
            if chance > 0.0 && reduction >= 100.0 {
                reset_sources.push(format!("{path} @lvl {level} (chance {chance}%)"));
            }
        }
    }
    lines.push(LedgerLine {
        stage: "rate",
        dmg_type: 255,
        key: "rate:rate".to_string(),
        source: format!(
            "rate = {:.4}/s (1/cooldown{})",
            rate_terms.rate,
            if rate_terms.reset_chance > 0.0 {
                format!(
                    "; reset q {:.2} (sum {:.1}) from [{}], cast time {:.3}s, chain {:.2})",
                    rate_terms.reset_chance,
                    rate_terms.reset_chance_sum,
                    reset_sources.join(", "),
                    rate_terms.cast_time,
                    rate_terms.reset_chain_casts
                )
            } else {
                ")".to_string()
            }
        ),
        value: rate_terms.rate,
    });

    // ---- final: per-type mitigation and DPS ----
    // Weapon-pool mains distribute their damage across the attack mix (WPS
    // at their renormalized chances, the basic attack, and the charged
    // finale); RATA adds the retaliation share to each hit.
    let is_weapon_pool_main = matches!(
        skill.type_name.as_str(),
        "Skill_WeaponPool_BasicAttack"
            | "Skill_WeaponPool_ChargedFinale"
            | "Skill_WeaponPool_Default"
    ) || skill.type_name.starts_with("Skill_WPAttack");
    let attack_mix = if is_weapon_pool_main {
        ev.compute_attack_mix_prepared(
            prepared,
            &folded,
            &folded_pool,
            skill,
            combat_stats,
            &gear_convs_plain,
            inputs.level,
        )
    } else {
        Vec::new()
    };
    let rata = ev.compute_retaliation_prepared(prepared, &folded);
    let rata_pct = ev.rata_pct(&inputs.stats);
    let mut final_per_type = [0.0f32; N_TYPES];
    let mut per_hit = [0.0f32; N_TYPES];
    let mut total = 0.0f32;
    let mut dot_per_type = [0.0f32; N_TYPES];
    if attack_mix.is_empty() {
        // RATA is real combat damage (mirrors `main_skill_dps_inner`); the
        // sheet-mode per-hit excludes it via the tooltip re-scale.
        let mut pre = hr.hit;
        if rata_pct > 0.0 {
            for t in 0..N_TYPES {
                pre[t] += rata[t] * rata_pct / 100.0;
            }
        }
        for t in 0..N_TYPES {
            let resist =
                damage::effective_resist(target.resists[t], rr.stack[t], rr.reduced[t], rr.flat[t]);
            let post_resist = pre[t] * (1.0 - resist);
            let mut fv = post_resist;
            if t as u8 == damage::PHYS {
                fv *= damage::armor_factor_post_resist(
                    target.armor,
                    target.absorption / 100.0,
                    post_resist,
                );
            }
            final_per_type[t] = fv;
            per_hit[t] = pre[t];
            total += fv;
            lines.push(LedgerLine {
                stage: "resist",
                dmg_type: t as u8,
                key: format!("resist:{}:effective", t),
                source: format!(
                    "{}: hit {:.1} x (1 - {:.2}% effective resist) = {:.1} post-resistance hit{}, armor factor {:.3}",
                    damage::type_name(t as u8),
                    pre[t],
                    resist * 100.0,
                    post_resist,
                    if t as u8 == damage::PHYS {
                        ", then target armor"
                    } else {
                        ""
                    },
                    if t as u8 == damage::PHYS {
                        damage::armor_factor_post_resist(
                            target.armor,
                            target.absorption / 100.0,
                            post_resist,
                        )
                    } else {
                        1.0
                    }
                ),
                value: fv,
            });
        }
    } else {
        let rata = ev.compute_retaliation_prepared(prepared, &folded);
        for row in &attack_mix {
            let mut pre = row.hit;
            if row.rata_pct > 0.0 {
                for t in 0..N_TYPES {
                    pre[t] += rata[t] * row.rata_pct / 100.0;
                }
            }
            lines.push(LedgerLine {
                stage: "mix",
                dmg_type: 255,
                key: format!("mix:{}", row.path),
                source: format!(
                    "{} x {:.1}% of default attacks (hit {:.1})",
                    row.path,
                    row.weight * 100.0,
                    pre.iter().sum::<f32>()
                ),
                value: pre.iter().sum::<f32>() * row.weight,
            });
            for t in 0..N_TYPES {
                let resist = damage::effective_resist(
                    target.resists[t],
                    rr.stack[t],
                    rr.reduced[t],
                    rr.flat[t],
                );
                let post_resist = pre[t] * (1.0 - resist);
                let mut fv = post_resist * row.weight;
                if t as u8 == damage::PHYS {
                    fv *= damage::armor_factor_post_resist(
                        target.armor,
                        target.absorption / 100.0,
                        post_resist,
                    );
                }
                final_per_type[t] += fv;
                per_hit[t] += pre[t] * row.weight;
                total += fv;
            }
        }
    }
    // DoT stage: per-source stacks (independent per source, saturated by the
    // application rate) in the official order after the direct hit.
    for (source, stats) in &inputs.dot_sources {
        for t in 0..N_TYPES {
            let min_idx = r.dot_min[t];
            let max_idx = r.dot_max[t];
            let dur_idx = r.dot_duration[t];
            if min_idx == u16::MAX && max_idx == u16::MAX {
                continue;
            }
            let mut mn = 0.0f32;
            let mut mx = 0.0f32;
            let mut source_pct = 0.0f32;
            let mut duration = 0.0f32;
            for &(i, v) in stats {
                if min_idx != u16::MAX && i == min_idx {
                    mn += v;
                } else if max_idx != u16::MAX && i == max_idx {
                    mx += v;
                } else if r.dot_pct[t] != u16::MAX && i == r.dot_pct[t] {
                    source_pct += v;
                } else if dur_idx != u16::MAX && i == dur_idx {
                    duration = v;
                }
            }
            if mn == 0.0 && mx == 0.0 {
                continue;
            }
            if duration <= 0.0 {
                continue;
            }
            let global_pct = if r.dot_pct[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_pct[t] as usize]
            };
            let global_dur_mod = if r.dot_duration_mod[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_duration_mod[t] as usize]
            };
            let per_second = (mn + if mx > 0.0 { mx } else { mn }) * 0.5;
            let scaled = per_second * (1.0 + (global_pct + source_pct) / 100.0);
            // Same clamp as `compute_dot`: a -100%+ duration modifier must
            // close the window (zero contribution), never invert it.
            let duration = duration * (1.0 + global_dur_mod.clamp(-100.0, f32::MAX) / 100.0);
            let sat = (rate_terms.rate * duration).min(1.0);
            let resist =
                damage::effective_resist(target.resists[t], rr.stack[t], rr.reduced[t], rr.flat[t]);
            let sustained = scaled * sat * (1.0 - resist);
            dot_per_type[t] += sustained;
            lines.push(LedgerLine {
                stage: "dot",
                dmg_type: t as u8,
                key: format!("dot:{}:{}", t, source),
                source: format!(
                    "{} offensiveSlow{}Min/Max {:.1}/s x {:.2}s x {:.0}% uptime (rate {:.3}, sat {:.2}) -> {:.1}/s sustained",
                    source,
                    damage::field_name(t as u8),
                    scaled,
                    duration,
                    sat * 100.0,
                    rate_terms.rate,
                    sat,
                    sustained
                ),
                value: sustained,
            });
        }
    }
    let dot_total: f32 = dot_per_type.iter().sum();
    let mut dps = total * crit_mult * rate_terms.rate + dot_total * crit_mult;
    lines.push(LedgerLine {
        stage: "dps",
        dmg_type: 255,
        key: "dps:total".to_string(),
        source: format!(
            "dps = {:.1} x crit_mult {:.4} x rate {:.4} + dot {:.1} x crit_mult {:.4}",
            total, crit_mult, rate_terms.rate, dot_total, crit_mult
        ),
        value: dps,
    });

    // ---- modeled auto-cast trigger streams ----
    // The evaluator's static `result.dps` includes the modeled trigger
    // streams (devotion stars + item-granted auto-cast procs); schedule
    // them with the identical helper so the ledger reconciles exactly
    // (every term attributable, no residual fudge). Attack triggers
    // read the same isolated main-skill rate the pipeline used; defensive
    // families the documented encounter assumptions.
    {
        let mut stream_leech = gd_model::leech::LeechReport::default();
        let trigger_sheet = gd_model::charsheet::compute_sheet_refs(&folded, &ev.sheet_refs);
        let summary = ev.static_trigger_stream(
            build,
            target,
            &folded,
            &folded_pool,
            &trigger_sheet,
            rate_terms.rate,
            &mut stream_leech,
        );
        for (path, term_dps) in &summary.terms {
            lines.push(LedgerLine {
                stage: "dps",
                dmg_type: 255,
                key: format!("trigger-stream:{path}"),
                source: format!("{path} expected-frequency trigger stream"),
                value: *term_dps as f32,
            });
        }
        dps += summary.total_dps as f32;
    }

    // ---- residual check: the ledger's own sums must equal the pipeline ----
    let mut problems = Vec::new();
    for t in 0..N_TYPES {
        let pipe_flat = hr.flat[t] + hr.global_flat[t] + hr.weapon[t] * hr.wpct_factor;
        let line_flat = skill_single[t]
            + global_single[t]
            + flat_avg(skill_min[t], skill_max[t])
            + flat_avg(global_min[t], global_max[t])
            + weapon_pool[t];
        if (line_flat - pipe_flat).abs() > 0.05 * pipe_flat.abs().max(1.0) {
            problems.push(format!(
                "{}: ledger base terms sum {:.1}, pipeline flat pool {:.1} (s{} g{} w{} | hr f{} gf{} w{} | base {} {} {} | itemmod {} {} {} | lg {} {})",
                damage::type_name(t as u8),
                line_flat,
                pipe_flat,
                skill_single[t] + flat_avg(skill_min[t], skill_max[t]),
                global_single[t] + flat_avg(global_min[t], global_max[t]),
                weapon_pool[t],
                hr.flat[t],
                hr.global_flat[t],
                hr.weapon[t] * hr.wpct_factor,
                if r.flat_min[t] == u16::MAX { f32::NAN } else { base[r.flat_min[t] as usize] },
                if r.flat_max[t] == u16::MAX { f32::NAN } else { base[r.flat_max[t] as usize] },
                if r.flat[t] == u16::MAX { f32::NAN } else { base[r.flat[t] as usize] },
                inputs.itemmod_flat_min[t], inputs.itemmod_flat_max[t], inputs.itemmod_flat_single[t],
                global_min[t], global_max[t],
            ));
        }
        if (pre_pct[t] - hr.pre_pct[t]).abs() > 0.05 * hr.pre_pct[t].abs().max(1.0) {
            problems.push(format!(
                "{}: ledger pre-pct {:.1}, pipeline pre-pct {:.1}",
                damage::type_name(t as u8),
                pre_pct[t],
                hr.pre_pct[t]
            ));
        }
        if (hit[t] - hr.hit[t]).abs() > 0.05 * hr.hit[t].abs().max(1.0) {
            problems.push(format!(
                "{}: ledger hit {:.1}, pipeline hit {:.1}",
                damage::type_name(t as u8),
                hit[t],
                hr.hit[t]
            ));
        }
        let pipe_pct = hr.pct[t] + hr.global_pct + hr.terms[t].abs() + hr.bonus[t];
        if (pct_eff[t] - pipe_pct).abs() > 0.05 * pipe_pct.abs().max(1.0) {
            let my_per_type: f32 = pct_per_type[t].iter().map(|(_, v)| v).sum();
            let my_global: f32 = pct_global.iter().map(|(_, v)| v).sum();
            problems.push(format!(
                "{}: ledger pct {:.1}, pipeline pct pool {:.1} (hr.pct {:.1} vs my per-type {:.1}; global {:.1} vs my {:.1}; ele {:.1} vs my {:.1}; terms {:.1})",
                damage::type_name(t as u8),
                pct_eff[t],
                pipe_pct,
                hr.pct[t],
                my_per_type,
                hr.global_pct,
                my_global,
                base[ev.vocab.get("offensiveElementalModifier").unwrap_or(u16::MAX) as usize],
                pct_elemental.iter().map(|(_, v)| v).sum::<f32>(),
                hr.terms[t]
            ));
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }

    Ok(DamageLedger {
        lines,
        hit: hr.hit,
        final_per_type,
        crit_mult,
        rate: rate_terms.rate,
        dps,
    })
}

/// Verify the ledger against the full evaluator on the same build: DPS and
/// the per-type breakdown must match `Evaluator::evaluate_target` exactly.
pub fn verify_against_evaluator(
    ev: &Evaluator,
    build: &Build,
    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<(), String> {
    let prepared = ev.prepare_gear_bonuses(build);
    verify_against_evaluator_prepared(
        &prepared,
        ev,
        skill_path,
        target,
        combat_stats,
        include_set_bonuses,
        cfg,
    )
}

fn verify_against_evaluator_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &Evaluator,

    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
) -> Result<(), String> {
    let ledger = build_ledger_prepared(
        prepared,
        ev,
        skill_path,
        target,
        combat_stats,
        include_set_bonuses,
        cfg,
    )?;
    let result = ev.evaluate_target_prepared(prepared.build(), Some(skill_path), target, cfg);
    let mut problems = Vec::new();
    if (ledger.dps - result.dps).abs() > 0.05 * result.dps.abs().max(1.0) {
        problems.push(format!(
            "ledger dps {:.1} != evaluator dps {:.1}",
            ledger.dps, result.dps
        ));
    }
    for t in 0..N_TYPES {
        if (ledger.final_per_type[t] - result.dmg_breakdown[t]).abs()
            > 0.05 * result.dmg_breakdown[t].abs().max(1.0)
        {
            problems.push(format!(
                "ledger {} {:.1} != evaluator {:.1}",
                damage::type_name(t as u8),
                ledger.final_per_type[t],
                result.dmg_breakdown[t]
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// The capture-comparison extraction over a build's main skill: the
/// protocol's per-term table (docs/capture-protocol.md) plus the full
/// ledger it derives from. The ledger must reconcile with the evaluator
/// exactly; any residual is an error, never a fudge factor.
///
/// Term keys (stable identities the manifest's `game_derived` map keys
/// into; the game side is filled by the CLI from the manifest, never
/// inferred):
/// - `raw_skill_damage.{type}` — the skill + tree modifiers' own flat
///   damage at the effective level;
/// - `flat_modifier_pool.{type}` — item skill modifiers + global (non
///   weapon) flat damage;
/// - `converted_{src}_to_{type}` — flat damage converted into the type;
/// - `pct_pool.{type}` — the effective % damage pool of the type
///   (offensive{Type}Modifier + elemental + global + skill-side terms);
/// - `total_damage_multiplier` — offensiveDamageMultModifier +
///   offensiveTotalDamageModifier;
/// - `final_tooltip_min.{type}` / `final_tooltip_max.{type}` — the
///   tooltip's displayed per-hit range (post-% pool, pre-resist/pre-crit).
#[derive(Debug, Clone)]
pub struct CaptureTerms {
    /// The fixed protocol terms.
    pub terms: Vec<CaptureTerm>,
    /// Every ledger line (the "+ any ledger terms" rows of the table).
    pub ledger: DamageLedger,
    /// Ledger dps minus evaluator dps (zero by contract).
    pub dps_residual: f32,
}

/// One row of the capture-comparison table: canonical key, display label,
/// and the model's value.
#[derive(Debug, Clone)]
pub struct CaptureTerm {
    pub key: String,
    pub label: String,
    pub model: f32,
}

/// Extract the compare-capture terms of a build's main skill. Runs the
/// ledger's own verification first, so a nonzero residual fails the
/// extraction before any term is reported.
pub fn capture_terms(
    ev: &Evaluator,
    build: &Build,
    skill_path: &str,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Result<CaptureTerms, String> {
    let prepared = ev.prepare_gear_bonuses(build);
    capture_terms_prepared(&prepared, ev, skill_path, target, cfg)
}

fn capture_terms_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ev: &Evaluator,

    skill_path: &str,
    target: &TargetProfile,
    cfg: &CharConfig,
) -> Result<CaptureTerms, String> {
    let build = prepared.build();
    verify_against_evaluator_prepared(prepared, ev, skill_path, target, &[], true, cfg)?;
    let ledger = build_ledger_prepared(prepared, ev, skill_path, target, &[], true, cfg)?;
    let result = ev.evaluate_target_prepared(prepared.build(), Some(skill_path), target, cfg);

    // The final-tooltip min/max rows need the pipeline's min/max sides,
    // which only the HitResult carries.
    let skill = ev
        .find_action_skill(skill_path)
        .ok_or_else(|| format!("main skill {skill_path} not indexed"))?;
    let mut scratch = Vec::new();
    let (folded, folded_pool, folded_combat) =
        crate::build::fold_build_base_prepared(prepared, cfg);
    let inputs =
        ev.collect_skill_inputs_prepared(prepared, &folded, skill, &folded_combat, &mut scratch);
    let base = scratch.as_slice();
    let gear_convs = ev.gear_conversions(build, true);
    let hr = ev.compute_hit(
        base,
        &folded_pool,
        &inputs,
        &gear_convs,
        build,
        inputs.level,
        skill,
    );

    let type_key = |t: u8| gd_model::capture::type_key(t);
    let type_name = |t: u8| damage::type_name(t);
    let sum_lines = |prefix: &str| -> f32 {
        ledger
            .lines
            .iter()
            .filter(|l| l.key.starts_with(prefix))
            .map(|l| l.value)
            .sum()
    };
    let has_content = |t: u8| {
        // A type is in the table when the skill deals any of it: flat
        // damage, converted-in damage, or a nonzero final range. A % pool
        // on a type with no damage at all contributes nothing to the
        // tooltip and renders no rows.
        hr.hit[t as usize] != 0.0
            || ledger.lines.iter().any(|l| {
                l.dmg_type == t && matches!(l.stage, "base" | "conv") && l.value.abs() > 1e-4
            })
    };
    let clean = |v: f32| if v == 0.0 { 0.0 } else { v };

    let mut terms: Vec<CaptureTerm> = Vec::new();
    let active: Vec<u8> = (0..N_TYPES as u8).filter(|&t| has_content(t)).collect();
    if active.is_empty() {
        return Err(format!(
            "main skill {skill_path} has no damage terms; nothing to compare"
        ));
    }
    for &t in &active {
        let tk = type_key(t);
        let tn = type_name(t);
        terms.push(CaptureTerm {
            key: format!("raw_skill_damage.{tk}"),
            label: format!("raw skill damage ({tn})"),
            model: clean(sum_lines(&format!("base:{t}:skill:"))),
        });
        terms.push(CaptureTerm {
            key: format!("flat_modifier_pool.{tk}"),
            label: format!("flat modifier pool ({tn})"),
            model: clean(
                sum_lines(&format!("base:{t}:itemmod:")) + sum_lines(&format!("base:{t}:global:")),
            ),
        });
        for src in 0..N_TYPES as u8 {
            let v = sum_lines(&format!("conv:{src}:{t}:"));
            if v.abs() > 1e-4 {
                terms.push(CaptureTerm {
                    key: format!("converted_{}_to_{}", type_key(src), tk),
                    label: format!("converted {} -> {tn}", type_name(src)),
                    model: clean(v),
                });
            }
        }
        terms.push(CaptureTerm {
            key: format!("pct_pool.{tk}"),
            label: format!("{tn} percentage pool"),
            model: clean(sum_lines(&format!("pct:{t}:"))),
        });
        terms.push(CaptureTerm {
            key: format!("final_tooltip_min.{tk}"),
            label: format!("final tooltip minimum ({tn})"),
            model: clean(hr.hit_min[t as usize]),
        });
        terms.push(CaptureTerm {
            key: format!("final_tooltip_max.{tk}"),
            label: format!("final tooltip maximum ({tn})"),
            model: clean(hr.hit_max[t as usize]),
        });
    }
    terms.push(CaptureTerm {
        key: "total_damage_multiplier".to_string(),
        label:
            "total-damage multiplier (offensiveDamageMultModifier + offensiveTotalDamageModifier)"
                .to_string(),
        model: clean(hr.global_pct),
    });
    let dps_residual = ledger.dps - result.dps;
    Ok(CaptureTerms {
        terms,
        ledger,
        dps_residual,
    })
}

/// Align two ledgers by line key.
#[derive(Debug, Clone, Default)]
pub struct LedgerDiff {
    /// (key, from, to, delta) for lines present in both ledgers.
    pub changed: Vec<(String, f32, f32, f32)>,
    pub added: Vec<(String, f32)>,
    pub removed: Vec<(String, f32)>,
}

pub fn diff(a: &DamageLedger, b: &DamageLedger) -> LedgerDiff {
    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let bmap: std::collections::HashMap<&str, &LedgerLine> =
        b.lines.iter().map(|l| (l.key.as_str(), l)).collect();
    for la in &a.lines {
        match bmap.get(la.key.as_str()) {
            Some(lb) => {
                if (la.value - lb.value).abs() > 1e-4 {
                    changed.push((la.key.clone(), la.value, lb.value, lb.value - la.value));
                }
            }
            None => removed.push((la.key.clone(), la.value)),
        }
    }
    let amap: std::collections::HashMap<&str, ()> =
        a.lines.iter().map(|l| (l.key.as_str(), ())).collect();
    for lb in &b.lines {
        if !amap.contains_key(lb.key.as_str()) {
            added.push((lb.key.clone(), lb.value));
        }
    }
    LedgerDiff {
        changed,
        added,
        removed,
    }
}

/// One controlled experiment: change a single input between build A and
/// build B and verify every ledger delta is attributable.
pub struct ExperimentReport {
    pub name: String,
    pub ok: bool,
    /// Per-line deltas: (key, from, to, delta).
    pub deltas: Vec<(String, f32, f32, f32)>,
    pub problems: Vec<String>,
}

/// Run one controlled experiment.
///
/// `changed_records` and `changed_fields` declare the single input that
/// differs between the builds. Attribution rules:
/// 1. every changed base/conversion/pct TERM line must trace to a declared
///    record + field;
/// 2. both ledgers must reconcile with the evaluator (derived stages change
///    exactly as the pipeline identity dictates).
#[allow(clippy::too_many_arguments)]
pub fn run_controlled_experiment(
    ev: &Evaluator,
    build_a: &Build,
    build_b: &Build,
    skill_path: &str,
    target: &TargetProfile,
    combat_stats: &[SparseStat],
    include_set_bonuses: bool,
    cfg: &CharConfig,
    name: &str,
    changed_records: &[&str],
    changed_fields: &[&str],
) -> ExperimentReport {
    let mut problems = Vec::new();
    let build = |b: &Build, tag: &str| {
        build_ledger(
            ev,
            b,
            skill_path,
            target,
            combat_stats,
            include_set_bonuses,
            cfg,
        )
        .map_err(|e| format!("ledger {tag} failed: {e}"))
    };
    let (ledger_a, ledger_b) = match (build(build_a, "A"), build(build_b, "B")) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) => {
            return ExperimentReport {
                name: name.to_string(),
                ok: false,
                deltas: Vec::new(),
                problems: vec![e],
            };
        }
        (_, Err(e)) => {
            return ExperimentReport {
                name: name.to_string(),
                ok: false,
                deltas: Vec::new(),
                problems: vec![e],
            };
        }
    };
    if let Err(e) = verify_against_evaluator(
        ev,
        build_b,
        skill_path,
        target,
        combat_stats,
        include_set_bonuses,
        cfg,
    ) {
        problems.push(format!("ledger B vs evaluator: {e}"));
    }
    let d = diff(&ledger_a, &ledger_b);
    let lookup = |key: &str| {
        ledger_b
            .lines
            .iter()
            .find(|l| l.key == key)
            .map(|l| l.source.clone())
            .or_else(|| {
                ledger_a
                    .lines
                    .iter()
                    .find(|l| l.key == key)
                    .map(|l| l.source.clone())
            })
            .unwrap_or_default()
    };
    for (key, _) in &d.added {
        let source = lookup(key);
        if !changed_records.iter().any(|r| source.contains(r)) {
            problems.push(format!(
                "added line {key} does not trace to a declared record: {source}"
            ));
        }
    }
    for (key, _) in &d.removed {
        let source = lookup(key);
        if !changed_records.iter().any(|r| source.contains(r)) {
            problems.push(format!(
                "removed line {key} does not trace to a declared record: {source}"
            ));
        }
    }
    for (key, from, to, delta) in &d.changed {
        let is_term =
            key.starts_with("base:") || key.starts_with("conv:") || key.starts_with("pct:");
        if !is_term {
            continue;
        }
        let source = ledger_b
            .lines
            .iter()
            .find(|l| &l.key == key)
            .map(|l| l.source.clone())
            .unwrap_or_default();
        let attr = changed_records.iter().any(|r| source.contains(r))
            && (changed_fields.is_empty() || changed_fields.iter().any(|f| source.contains(f)));
        if !attr {
            problems.push(format!(
                "term {key} changed {from:.2} -> {to:.2} (delta {delta:.2}) but no declared record+field is in its source: {source}"
            ));
        }
    }
    ExperimentReport {
        name: name.to_string(),
        ok: problems.is_empty(),
        deltas: d.changed,
        problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::build_spec::Build;
    use gd_model::charsheet::CharConfig;
    use gd_model::items::{Classification, Item, ItemDb, ItemSkillModifier, Slot};
    use gd_model::skills::ClassTree;
    use gd_model::vocab::StatVocab;
    use std::collections::HashMap;

    fn empty_skill() -> gd_model::skills::Skill {
        gd_model::skills::Skill {
            path: String::new(),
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
            clear_meta: ClearMeta::default(),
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

    fn item(path: &str, slot: Slot) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: String::new(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: Vec::new(),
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
        }
    }

    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(std::collections::HashMap::new())),
            star_stats: Box::leak(Box::new(std::collections::HashMap::new())),
            affinity: Box::leak(Box::new(std::collections::HashMap::new())),
            devotion_names: Box::leak(Box::new(std::collections::HashMap::new())),
            procs: Box::leak(Box::new(std::collections::HashMap::new())),
            sets: Box::leak(Box::new(std::collections::HashMap::new())),
            skill_index: std::collections::HashMap::new(),
            item_sets: std::collections::HashMap::new(),
            refs: crate::build::StatRefs::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        ev
    }

    fn make_skill(path: &str, level_stats: Vec<Vec<SparseStat>>) -> gd_model::skills::Skill {
        let ultimate = level_stats.len() as u8;
        gd_model::skills::Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: ultimate,
            ultimate,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats,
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
            clear_meta: ClearMeta::default(),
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

    /// Synthetic fixture mirroring the conversion-order test, extended
    /// with a global flat source: 100 physical base, 100% phys->fire local
    /// conversion, +100% physical and +300% fire skill-side terms, and a
    /// +50 flat fire item -> the 100 physical converts to fire; (100 fire +
    /// 50 item fire) x (1 + 300%) = 600 fire; the +100% physical is inert.
    fn fixture() -> (StatVocab, Vec<ClassTree>, ItemDb, Build) {
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let phys_pct = vocab.intern("offensivePhysicalModifier");
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let main_path = "records/skills/main.dbr";
        let mut main = make_skill(
            main_path,
            vec![vec![
                (phys_min, 100.0),
                (phys_max, 100.0),
                (phys_pct, 100.0),
                (fire_pct, 300.0),
            ]],
        );
        main.conversions = vec![(damage::PHYS, damage::FIRE, 100.0)];
        let trees = vec![ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let mut items = ItemDb {
            items: Vec::new(),
            by_path: std::collections::HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: std::collections::HashMap::new(),
            ascended_tables: std::collections::HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: std::collections::HashMap::new(),
            augment_by_path: std::collections::HashMap::new(),
            component_by_path: std::collections::HashMap::new(),
            affix_by_path: std::collections::HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        let mut helm = item("helm", Slot::Head);
        helm.classification = Classification::Magical;
        helm.stats.push((fire_min, 50.0));
        helm.stats.push((fire_max, 50.0));
        items.items.push(helm);
        items.by_path.insert("helm".to_string(), 0);
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.gear.items.insert(Slot::Head, "helm".to_string());
        (vocab, trees, items, build)
    }

    fn target0() -> TargetProfile {
        TargetProfile::from_resists(&[0.0; N_TYPES])
    }

    fn physical_fixture() -> (StatVocab, Vec<ClassTree>, ItemDb, Build) {
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let path = "records/skills/physical.dbr";
        let main = make_skill(path, vec![vec![(phys_min, 1_000.0)]]);
        let trees = vec![ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let items = ItemDb {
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
        };
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        (vocab, trees, items, build)
    }

    #[test]
    fn ledger_reproduces_the_pipeline_and_every_line_is_sourced() {
        let (vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let ev = evaluator(&trees, &vocab, &items);
        verify_against_evaluator(
            &ev,
            &build,
            "records/skills/main.dbr",
            &target0(),
            &[],
            false,
            &cfg,
        )
        .expect("ledger == evaluator");
        let ledger = build_ledger(
            &ev,
            &build,
            "records/skills/main.dbr",
            &target0(),
            &[],
            false,
            &cfg,
        )
        .expect("ledger builds");
        assert_eq!(ledger.final_per_type[damage::PHYS as usize], 0.0);
        // 100 phys converts to fire; (100 + 50 item) x 4 = 600.
        assert!(
            (ledger.final_per_type[damage::FIRE as usize] - 600.0).abs() < 0.01,
            "fire was {}",
            ledger.final_per_type[damage::FIRE as usize]
        );
        for line in &ledger.lines {
            assert!(!line.source.is_empty(), "every line has a source chain");
        }
    }

    #[test]
    fn scoped_main_skill_flat_does_not_inflate_trigger_proc() {
        let (vocab, trees, mut items, mut build) = fixture();
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let main_path = "records/skills/main.dbr";
        let proc_path = "records/skills/devotion/test_proc.dbr";
        items.items[0].stats.clear();
        items.items[0].skill_modifiers.push(ItemSkillModifier {
            modified_skill: main_path.to_string(),
            modifier_skill: "records/skills/itemmodifier/test.dbr".to_string(),
            stats: vec![(fire_min, 50.0), (fire_max, 50.0)],
            conversions: Vec::new(),
        });
        build.devotions.stars.push(proc_path.to_string());

        let mut ev = evaluator(&trees, &vocab, &items);
        ev.procs = Box::leak(Box::new(HashMap::from([(
            proc_path.to_string(),
            gd_model::procs::ProcSkill {
                skill: proc_path.to_string(),
                trigger: gd_model::procs::ProcTrigger::OnAttack,
                chance: 100.0,
                icd: 0.0,
                duration: 0.0,
                buff_stats: Vec::new(),
                damage_stats: vec![(fire_min, 10.0), (fire_max, 10.0)],
                type_name: "Skill_AttackProjectileAreaEffect".to_string(),
                has_damage: true,
                level: 1,
            },
        )])));
        let target = target0();
        let cfg = CharConfig::default();
        let ledger =
            build_ledger(&ev, &build, main_path, &target, &[], false, &cfg).expect("ledger builds");

        // The scoped +50 Fire flat affects the main hit, but the proc is a
        // separate 10 Fire hit once per main-skill attack.
        assert!((ledger.hit[damage::FIRE as usize] - 600.0).abs() < 0.01);
        let proc_dps = ledger
            .lines
            .iter()
            .find(|line| line.key == format!("trigger-stream:{proc_path}"))
            .expect("trigger proc has a ledger row")
            .value;
        let expected_proc_dps = 10.0 * ledger.crit_mult * ledger.rate;
        assert!(proc_dps > 0.0);
        assert!((proc_dps - expected_proc_dps).abs() < 0.01);

        let result = ev.evaluate_target(&build, Some(main_path), &target, &cfg);
        assert!((ledger.dps - result.dps).abs() < 0.001);
    }

    #[test]
    fn scoped_main_skill_oa_does_not_activate_build_wide_crit_proc_buff() {
        let (mut vocab, trees, mut items, mut build) = fixture();
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        let oa = vocab.intern("characterOffensiveAbility");
        let main_path = "records/skills/main.dbr";
        let proc_path = "records/skills/devotion/test_proc_buff.dbr";
        items.items[0].stats.clear();
        build.devotions.stars.push(proc_path.to_string());
        let procs = Box::leak(Box::new(HashMap::from([(
            proc_path.to_string(),
            gd_model::procs::ProcSkill {
                skill: proc_path.to_string(),
                trigger: gd_model::procs::ProcTrigger::OnCrit,
                chance: 100.0,
                icd: 0.0,
                duration: 3.0,
                buff_stats: vec![(oa, 5_000.0)],
                damage_stats: vec![(fire_min, 10.0), (fire_max, 10.0)],
                type_name: "Skill_BuffAttackRadiusFire".to_string(),
                has_damage: true,
                level: 1,
            },
        )])));

        let mut base_ev = evaluator(&trees, &vocab, &items);
        base_ev.procs = procs;
        let mut target = target0();
        target.da = 1_500.0;
        let cfg = CharConfig::default();
        let base = build_ledger(&base_ev, &build, main_path, &target, &[], false, &cfg)
            .expect("base ledger builds");
        drop(base_ev);

        items.items[0].skill_modifiers.push(ItemSkillModifier {
            modified_skill: main_path.to_string(),
            modifier_skill: "records/skills/itemmodifier/test_oa.dbr".to_string(),
            stats: vec![(oa, 5_000.0)],
            conversions: Vec::new(),
        });
        let mut scoped_ev = evaluator(&trees, &vocab, &items);
        scoped_ev.procs = procs;

        let (wide_base, _, combat_stats) = crate::build::fold_build_base(&scoped_ev, &build, &cfg);
        let wide_sheet = gd_model::charsheet::compute_sheet_refs(&wide_base, &scoped_ev.sheet_refs);
        let mut local_base = Vec::new();
        let skill = scoped_ev
            .find_action_skill(main_path)
            .expect("main skill indexed");
        scoped_ev.collect_skill_inputs(&wide_base, &build, skill, &combat_stats, &mut local_base);
        let local_sheet =
            gd_model::charsheet::compute_sheet_refs(&local_base, &scoped_ev.sheet_refs);
        assert!(gd_model::damage::crit_chance(local_sheet.oa, target.da) > 0.0);
        let raw_rate = scoped_ev
            .evaluate_target(&build, Some(main_path), &target, &cfg)
            .rate;
        assert!(
            !scoped_ev
                .static_buff_fold(&build, &target, &wide_sheet, raw_rate as f64)
                .has_stats()
        );
        assert!(
            scoped_ev
                .static_buff_fold(&build, &target, &local_sheet, raw_rate as f64)
                .has_stats()
        );

        let scoped = build_ledger(&scoped_ev, &build, main_path, &target, &[], false, &cfg)
            .expect("scoped ledger builds");

        // The build-wide sheet has no crit chance against this target, so its
        // OnCrit buff cannot activate. Scoped OA still changes the main hit.
        let proc_key = format!("trigger-stream:{proc_path}");
        assert!(!base.lines.iter().any(|line| line.key == proc_key));
        assert!(!scoped.lines.iter().any(|line| line.key == proc_key));
        assert!((base.rate - scoped.rate).abs() < 1e-6);
        assert!(scoped.crit_mult > base.crit_mult);
    }

    #[test]
    fn ledger_applies_physical_resistance_before_armor() {
        let (vocab, trees, items, build) = physical_fixture();
        let ev = evaluator(&trees, &vocab, &items);
        let mut target = TargetProfile::default();
        target.resists[damage::PHYS as usize] = 50.0;
        target.armor = 400.0;
        target.absorption = 100.0;

        let ledger = build_ledger(
            &ev,
            &build,
            "records/skills/physical.dbr",
            &target,
            &[],
            false,
            &CharConfig::default(),
        )
        .expect("physical ledger builds");

        assert!(
            (ledger.final_per_type[damage::PHYS as usize] - 100.0).abs() < 1e-3,
            "ledger dealt {} physical instead of 100",
            ledger.final_per_type[damage::PHYS as usize]
        );
    }

    /// The ledger's DoT stage applies the same
    /// duration-modifier clamp as `compute_dot` — a -100%-or-worse global
    /// duration modifier closes the window (zero sustained damage), it can
    /// never invert it into negative damage.
    #[test]
    fn ledger_dot_duration_modifier_closes_the_window_at_minus_100_percent() {
        let mut vocab = StatVocab::new();
        let dur_mod = vocab.intern("offensiveSlowFireDurationModifier");
        let dot_min = vocab.intern("offensiveSlowFireMin");
        let dot_dur = vocab.intern("offensiveSlowFireDurationMin");
        let path = "records/skills/dot.dbr";
        let main = make_skill(path, vec![vec![(dot_min, 100.0), (dot_dur, 2.0)]]);
        let trees = vec![ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let mut items = ItemDb {
            items: Vec::new(),
            by_path: HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: HashMap::new(),
            ascended_tables: HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: HashMap::new(),
            augment_by_path: HashMap::new(),
            component_by_path: HashMap::new(),
            affix_by_path: HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        // A -250% global duration modifier: beyond the -100% floor.
        let mut helm = item("helm", Slot::Head);
        helm.classification = Classification::Magical;
        helm.stats.push((dur_mod, -250.0));
        items.items.push(helm);
        items.by_path.insert("helm".to_string(), 0);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        build.gear.items.insert(Slot::Head, "helm".to_string());
        let ev = evaluator(&trees, &vocab, &items);

        let ledger = build_ledger(
            &ev,
            &build,
            path,
            &target0(),
            &[],
            false,
            &CharConfig::default(),
        )
        .expect("dot ledger builds");

        // The DoT stage's own lines: a closed window contributes exactly 0.
        let dot_lines: f32 = ledger
            .lines
            .iter()
            .filter(|l| l.stage == "dot")
            .map(|l| l.value)
            .sum();
        assert!(
            dot_lines >= 0.0 && dot_lines.abs() < 1e-4,
            "a closed window deals exactly 0, never negative: {dot_lines}"
        );
        // No negative terms leak into the headline either (the skill has no
        // direct damage, so dps is the dot contribution times crit).
        assert!(
            ledger.dps >= 0.0 && ledger.dps.abs() < 1e-4,
            "headline dps must not go negative: {}",
            ledger.dps
        );
    }

    /// the capture-comparison terms on the conversion fixture —
    /// raw skill damage, flat pool, converted,
    /// % pool, total-damage multiplier, final tooltip min/max) carry the
    /// model's values, the min/max sides average to the pipeline hit, and
    /// the ledger reconciles with the evaluator.
    #[test]
    fn capture_terms_reconcile_the_conversion_fixture() {
        let (vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let ev = evaluator(&trees, &vocab, &items);
        let ct = capture_terms(&ev, &build, "records/skills/main.dbr", &target0(), &cfg)
            .expect("capture terms");
        assert!(ct.dps_residual.abs() < 1e-3, "residual {}", ct.dps_residual);
        let get = |key: &str| {
            ct.terms
                .iter()
                .find(|t| t.key == key)
                .map(|t| t.model)
                .unwrap_or_else(|| panic!("missing term {key}"))
        };
        assert_eq!(get("raw_skill_damage.physical"), 100.0);
        assert_eq!(get("flat_modifier_pool.fire"), 50.0);
        assert_eq!(get("converted_physical_to_fire"), 100.0);
        assert_eq!(get("pct_pool.fire"), 300.0);
        assert_eq!(get("pct_pool.physical"), 100.0);
        assert_eq!(get("final_tooltip_min.fire"), 600.0);
        assert_eq!(get("final_tooltip_max.fire"), 600.0);
        assert_eq!(get("total_damage_multiplier"), 0.0);
        assert_eq!(get("final_tooltip_min.physical"), 0.0);
        assert_eq!(get("final_tooltip_max.physical"), 0.0);

        // The min/max sides average to the ledger's per-type hit exactly
        // (single-value flat on both sides: min == max here).
        let hit_fire = ct
            .ledger
            .lines
            .iter()
            .find(|l| l.key == format!("hit:{}", damage::FIRE))
            .expect("hit line")
            .value;
        let avg = (get("final_tooltip_min.fire") + get("final_tooltip_max.fire")) / 2.0;
        assert!((avg - hit_fire).abs() < 1e-3, "avg {avg} vs hit {hit_fire}");
    }

    /// capture_terms refuses a skill with no damage terms (a pure
    /// utility skill cannot produce a tooltip comparison).
    #[test]
    fn capture_terms_rejects_damageless_skills() {
        let (mut vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let life = vocab.intern("characterLife");
        let mut dud = make_skill("records/skills/dud.dbr", vec![vec![(life, 10.0)]]);
        dud.type_name = "Skill_Passive".to_string();
        let mut trees = trees;
        trees[0].skills.push(dud);
        let ev = evaluator(&trees, &vocab, &items);
        let mut b = build;
        b.skills.points.clear();
        b.gear.items.clear();
        b.skills
            .points
            .insert("records/skills/dud.dbr".to_string(), 1);
        let err = capture_terms(&ev, &b, "records/skills/dud.dbr", &target0(), &cfg)
            .expect_err("no damage terms");
        assert!(err.contains("no damage terms"), "{err}");
    }

    /// provenance: every folded stat's sources sum to its value in the
    /// full fold, and the render answers `why is <stat> <value>?`.
    #[test]
    fn stat_provenance_sources_sum_to_the_folded_value() {
        let (mut vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let ev = evaluator(&trees, &vocab, &items);
        // The fixture's fire-min comes only from the helm (the main skill is
        // Skill_Targeted: its flat is evaluation-local and never enters the
        // folded base).
        let p = stat_provenance(&ev, &build, &cfg, "offensiveFireMin");
        assert_eq!(p.sources.len(), 1, "{:?}", p.sources);
        assert_eq!(p.sources[0].1, 50.0);
        assert_eq!(p.total, 50.0);
        let (base, _, _) = crate::build::fold_build_base(&ev, &build, &cfg);
        let idx = vocab.get("offensiveFireMin").unwrap();
        assert_eq!(base[idx as usize], p.total);
        // A stat with a skill source: add a permanent passive that grants
        // life, so characterLife has a character-base source and a skill
        // source.
        let life = vocab.intern("characterLife");
        let mut passive = make_skill("records/skills/passive.dbr", vec![vec![(life, 100.0)]]);
        passive.type_name = "Skill_Passive".to_string();
        let mut trees = trees;
        // A second, empty tree so the build's classes are distinct and the
        // first tree is folded exactly once.
        trees.push(ClassTree {
            id: 1,
            name: "Second".to_string(),
            mastery: empty_skill(),
            skills: Vec::new(),
        });
        trees[0].skills.push(passive);
        let ev = evaluator(&trees, &vocab, &items);
        let b = build.clone();
        let mut b2 = b.clone();
        b2.classes = [0, 1];
        b2.skills
            .points
            .insert("records/skills/passive.dbr".to_string(), 1);
        let b = b2;
        let p = stat_provenance(&ev, &b, &cfg, "characterLife");
        assert_eq!(p.total, 350.0, "250 character base + 100 passive");
        assert_eq!(p.sources.len(), 2, "{:?}", p.sources);
        assert!(
            p.sources
                .iter()
                .any(|(n, v)| *v == 250.0 && n == "character base")
        );
        assert!(
            p.sources
                .iter()
                .any(|(n, v)| *v == 100.0 && n.contains("records/skills/passive.dbr")),
            "{:?}",
            p.sources
        );
        let (base, _, _) = crate::build::fold_build_base(&ev, &b, &cfg);
        assert_eq!(base[life as usize], p.total);
        // A stat with no source renders an explicit empty answer.
        let empty = stat_provenance(&ev, &b, &cfg, "characterLifeRegen");
        assert!(empty.sources.is_empty());
    }

    /// pin: an allocated modifier of a permanent sheet skill folds at
    /// its full-build level inside its parent's source, so the per-source
    /// sum reconciles with the full fold (the level-0 bug under-reported by
    /// the modifier's level delta).
    #[test]
    fn fold_sources_folds_allocated_modifiers_at_their_full_level() {
        let mut vocab = StatVocab::new();
        let da = vocab.intern("characterDefensiveAbility");
        let parent_path = "records/skills/parent.dbr";
        let mod_path = "records/skills/mod.dbr";
        let mut parent = make_skill(parent_path, vec![vec![]]);
        parent.type_name = "Skill_BuffSelfToggled".to_string();
        parent.modifiers = vec![mod_path.to_string()];
        let mut modifier = make_skill(
            mod_path,
            vec![vec![(da, 10.0)], vec![(da, 30.0)], vec![(da, 60.0)]],
        );
        modifier.type_name = "Skill_Modifier".to_string();
        let trees = vec![
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![parent, modifier],
            },
            ClassTree {
                id: 1,
                name: "Second".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = ItemDb {
            items: Vec::new(),
            by_path: std::collections::HashMap::new(),
            augments: Vec::new(),
            components: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            relic_bonuses: Vec::new(),
            relic_bonus_tables: std::collections::HashMap::new(),
            ascended_tables: std::collections::HashMap::new(),
            by_slot: std::array::from_fn(|_| Vec::new()),
            sets: std::collections::HashMap::new(),
            augment_by_path: std::collections::HashMap::new(),
            component_by_path: std::collections::HashMap::new(),
            affix_by_path: std::collections::HashMap::new(),
            grants: gd_model::procs::GrantDb::default(),
            not_player_usable: std::collections::HashSet::new(),
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        };
        let ev = evaluator(&trees, &vocab, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Default::default()
        };
        build.skills.points.insert(parent_path.to_string(), 1);
        build.skills.points.insert(mod_path.to_string(), 3);
        let cfg = CharConfig::default();
        let (base, _, _) = crate::build::fold_build_base(&ev, &build, &cfg);
        let full_da = base[da as usize];
        let sources = fold_sources(&ev, &build, &cfg);
        let parent_fold = sources
            .iter()
            .find(|f| f.name.contains(parent_path))
            .expect("parent source");
        let parent_da: f32 = parent_fold
            .stats
            .iter()
            .filter(|(i, _)| *i == da)
            .map(|(_, v)| v)
            .sum();
        assert_eq!(parent_da, 60.0, "the modifier must fold at its full level");
        let sum: f32 = sources
            .iter()
            .flat_map(|f| f.stats.iter().copied())
            .filter(|(i, _)| *i == da)
            .map(|(_, v)| v)
            .sum();
        assert_eq!(
            sum, full_da,
            "the per-source sum must reconcile with the full fold"
        );
    }

    /// Each entry has its own evaluator and counters; parallel tests cannot
    /// affect these deltas. Preparation is measured at the public boundary.
    #[test]
    fn prepared_snapshot_entry_points_skip_hits_and_empty_work() {
        let (vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let target = target0();
        let path = "records/skills/main.dbr";

        for mode in 0..3 {
            crate::proccredit::clear_thread_memo();
            let ev = evaluator(&trees, &vocab, &items);
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            let before = ev.bonus_cache.counters();
            let mut score = || match mode {
                0 => ev.score_target(&base, &[], &build, &target, &[]),
                1 => ev.score_target_with_sets(&base, &[], &build, &target, &[], &mut scratch),
                _ => ev
                    .score_targets_with_sets(
                        &base,
                        &[],
                        &build,
                        std::slice::from_ref(&target),
                        &[],
                        &mut scratch,
                    )
                    .remove(0),
            };
            let first = score();
            let cold = ev.bonus_cache.counters();
            assert_eq!((cold.0 - before.0, cold.1 - before.1), (1, 1));
            let second = score();
            assert_eq!(
                ev.bonus_cache.counters(),
                cold,
                "score hit must not prepare"
            );
            assert_eq!(first.dps.to_bits(), second.dps.to_bits());
            assert_eq!(ev.cache.stats().score_hits, 1);
        }

        let ev = evaluator(&trees, &vocab, &items);
        let before = ev.bonus_cache.counters();
        let first = ev.evaluate_target(&build, Some(path), &target, &cfg);
        let cold = ev.bonus_cache.counters();
        assert_eq!((cold.0 - before.0, cold.1 - before.1), (1, 1));
        let second = ev.evaluate_target(&build, Some(path), &target, &cfg);
        assert_eq!(
            ev.bonus_cache.counters(),
            cold,
            "full-evaluation hit must not prepare"
        );
        assert_eq!(first.dps.to_bits(), second.dps.to_bits());
        assert_eq!(ev.cache.stats().fold_hits, 1);

        let ev = evaluator(&trees, &vocab, &items);
        let first =
            build_ledger_cached(&ev, &build, path, &target, &[], true, &cfg).expect("cold ledger");
        let cold = ev.bonus_cache.counters();
        assert!(cold.0 > 0, "cold ledger exercises snapshot queries");
        let second =
            build_ledger_cached(&ev, &build, path, &target, &[], true, &cfg).expect("warm ledger");
        assert_eq!(
            ev.bonus_cache.counters(),
            cold,
            "ledger hit must not prepare"
        );
        assert_eq!(first.dps.to_bits(), second.dps.to_bits());
        assert_eq!(ev.cache.stats().ledger_hits, 1);

        for enabled in [false, true] {
            let mut ev = evaluator(&trees, &vocab, &items);
            if !enabled {
                ev.cache.disable();
            }
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            assert!(
                ev.score_targets_with_sets(&base, &[], &build, &[], &[], &mut scratch)
                    .is_empty()
            );
            assert!(
                ev.evaluate_targets(&build, Some(path), &[], &cfg)
                    .is_empty()
            );
            assert_eq!(
                ev.bonus_cache.counters(),
                (0, 0),
                "empty targets never prepare"
            );
        }

        let ev = evaluator(&trees, &vocab, &items);
        assert_eq!(
            ev.refs.mana_limit_reserve,
            u16::MAX,
            "fixture lacks reserve field"
        );
        assert_eq!(
            ev.refs.cooldown_charges,
            u16::MAX,
            "fixture lacks charge field"
        );
        assert_eq!(ev.toggle_reserved(&build, &[]), 0.0);
        assert_eq!(
            ev.dependency_charge_bonus(&build, ev.find_skill(path).unwrap()),
            0.0
        );
        assert_eq!(
            ev.bonus_cache.counters(),
            (0, 0),
            "missing-field exits never prepare"
        );
    }

    /// ledger cache: identical (build, skill, target) requests hit; a
    /// skill-state or gear-state change misses.
    #[test]
    fn ledger_cache_serves_repeats_and_misses_on_state_changes() {
        let (vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        let ev = evaluator(&trees, &vocab, &items);
        let a = build_ledger_cached(
            &ev,
            &build,
            "records/skills/main.dbr",
            &target0(),
            &[],
            true,
            &cfg,
        )
        .expect("ledger builds");
        let b = build_ledger_cached(
            &ev,
            &build,
            "records/skills/main.dbr",
            &target0(),
            &[],
            true,
            &cfg,
        )
        .expect("ledger builds");
        assert_eq!(a.dps, b.dps);
        let after_repeat = ev.cache.stats();
        assert_eq!(after_repeat.ledger_requests, 2);
        assert_eq!(after_repeat.ledger_hits, 1, "repeat request hits");
        // A skill-state change (an extra skill point) misses.
        let mut b2 = build.clone();
        let path = "records/skills/main.dbr";
        b2.skills.points.insert(path.to_string(), 2);
        let _ = build_ledger_cached(&ev, &b2, path, &target0(), &[], true, &cfg)
            .expect("ledger builds");
        let after_skill = ev.cache.stats();
        assert_eq!(after_skill.ledger_requests, 3);
        assert_eq!(after_skill.ledger_hits, 1, "a new skill state misses");
        // A gear-state change misses too.
        let mut b3 = build.clone();
        b3.gear
            .items
            .insert(Slot::Shoulders, "records/items/shoulders.dbr".to_string());
        let _ = build_ledger_cached(&ev, &b3, path, &target0(), &[], true, &cfg);
        let after_gear = ev.cache.stats();
        assert_eq!(after_gear.ledger_requests, 4);
        assert_eq!(after_gear.ledger_hits, 1);
        // A different main skill misses.
        let _ = build_ledger_cached(
            &ev,
            &build,
            "records/skills/other.dbr",
            &target0(),
            &[],
            true,
            &cfg,
        );
        let after_skill_switch = ev.cache.stats();
        assert_eq!(after_skill_switch.ledger_requests, 5);
        assert_eq!(after_skill_switch.ledger_hits, 1);
    }

    /// The ledger must use the requested roll identity instead of reusing a
    /// stale cached value across nominal/imported/nominal requests.
    #[test]
    fn ledger_cache_uses_the_expected_imported_roll_values() {
        let (vocab, trees, mut items, build) = fixture();
        // Give the helm a roll range so the roll identity changes the ledger.
        items
            .items
            .iter_mut()
            .find(|i| i.path == "helm")
            .expect("fixture helm")
            .jitter = 25.0;
        let cfg = CharConfig::default();
        let skill = "records/skills/main.dbr";
        let mut ev = evaluator(&trees, &vocab, &items);
        let fire_hit_of = |ev: &Evaluator| {
            build_ledger_cached(ev, &build, skill, &target0(), &[], true, &cfg)
                .expect("ledger builds")
                .final_per_type[damage::FIRE as usize]
        };
        let nominal = fire_hit_of(&ev);
        assert!((nominal - 600.0).abs() < 0.01);
        ev.roll_mode = gd_model::rolls::RollMode::Imported;
        ev.imported_slot_rolls = Arc::new(HashMap::from([(
            Slot::Head,
            HashMap::from([
                (vocab.get("offensiveFireMin").unwrap(), 60.0),
                (vocab.get("offensiveFireMax").unwrap(), 60.0),
            ]),
        )]));
        let imported = fire_hit_of(&ev);
        assert!((imported - 640.0).abs() < 0.01);
        ev.roll_mode = gd_model::rolls::RollMode::Nominal;
        ev.imported_slot_rolls = Arc::new(HashMap::new());
        let nominal_again = fire_hit_of(&ev);
        assert!((nominal_again - 600.0).abs() < 0.01);
    }

    #[test]
    fn controlled_diff_attributes_every_term_delta_to_the_changed_input() {
        let (vocab, trees, mut items, build) = fixture();
        let cfg = CharConfig::default();
        let mut b2 = build.clone();
        let mut extra = item("extra", Slot::Shoulders);
        extra.classification = Classification::Magical;
        let fire_min = vocab.get("offensiveFireMin").unwrap();
        let fire_max = vocab.get("offensiveFireMax").unwrap();
        extra.stats.push((fire_min, 25.0));
        extra.stats.push((fire_max, 25.0));
        items.items.push(extra);
        items
            .by_path
            .insert("extra".to_string(), items.items.len() as u32 - 1);
        b2.gear.items.insert(Slot::Shoulders, "extra".to_string());
        let ev = evaluator(&trees, &vocab, &items);
        let report = run_controlled_experiment(
            &ev,
            &build,
            &b2,
            "records/skills/main.dbr",
            &target0(),
            &[],
            false,
            &cfg,
            "flat fire +25",
            &["extra"],
            &["offensiveFireMin", "offensiveFireMax"],
        );
        assert!(report.ok, "problems: {:?}", report.problems);
        // The added flat fire must move the fire hit by 25 x (1 + 300%) = 100.
        let hit_delta = report
            .deltas
            .iter()
            .find(|(k, _, _, _)| k == "hit:2")
            .map(|(_, _, _, d)| *d)
            .expect("fire hit line changed");
        assert!(
            (hit_delta - 100.0).abs() < 0.01,
            "fire hit delta was {hit_delta}"
        );
    }

    #[test]
    fn rank_change_terms_trace_to_the_skill_record() {
        let (vocab, trees, items, build) = fixture();
        let cfg = CharConfig::default();
        // level_stats has a single level; extend to 2 levels so a rank change
        // is meaningful.
        let phys_min = vocab.get("offensivePhysicalMin").unwrap();
        let phys_max = vocab.get("offensivePhysicalMax").unwrap();
        let lvl2: Vec<SparseStat> = trees[0].skills[0].level_stats[0]
            .iter()
            .map(|&(i, v)| {
                (
                    i,
                    if i == phys_min || i == phys_max {
                        v + 50.0
                    } else {
                        v
                    },
                )
            })
            .collect();
        let mut trees2 = trees;
        trees2[0].skills[0].level_stats = vec![trees2[0].skills[0].level_stats[0].clone(), lvl2];
        let ev = evaluator(&trees2, &vocab, &items);
        let mut b1 = build.clone();
        b1.skills
            .points
            .insert("records/skills/main.dbr".to_string(), 1);
        let mut b2 = build.clone();
        b2.skills
            .points
            .insert("records/skills/main.dbr".to_string(), 2);
        let report = run_controlled_experiment(
            &ev,
            &b1,
            &b2,
            "records/skills/main.dbr",
            &target0(),
            &[],
            false,
            &cfg,
            "rank 1 -> 2",
            &["records/skills/main.dbr"],
            &[
                "offensivePhysicalMin",
                "offensivePhysicalMax",
                "offensivePhysicalModifier",
                "offensiveFireModifier",
            ],
        );
        assert!(report.ok, "problems: {:?}", report.problems);
    }

    /// The installed-data experiments: the 12 controlled tooltip-audit
    /// experiments on Grenado. Skipped when the game data is not installed.
    #[cfg(debug_assertions)]
    #[test]
    fn twelve_grenado_experiments_are_attributable_on_installed_data_live_data() {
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
        let mut items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
        let target = target0();

        let naked = |level: u8| -> Build {
            let mut b = Build {
                level: 100,
                classes: [2, 5],
                mastery: [50, 50],
                ..Default::default()
            };
            b.skills.points.insert(grenado.to_string(), level);
            b
        };

        // Phase 1: build every experiment variant + its synthetic items,
        // mutating the item db before the evaluator borrows it.
        let mut variants: Vec<(String, Build, Vec<String>, Vec<String>)> = Vec::new();
        let push_item = |items: &mut ItemDb, name: &str, mut it: Item| {
            it.path = name.to_string();
            it.name = name.to_string();
            items.items.push(it);
            items
                .by_path
                .insert(name.to_string(), items.items.len() as u32 - 1);
            name.to_string()
        };
        let magic = |path: &str, slot: Slot| -> Item {
            let mut it = item(path, slot);
            it.classification = Classification::Magical;
            it
        };

        // 2. +100% phys / +100% fire items
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-pct", Slot::Head);
            helm.stats
                .push((vocab.intern("offensivePhysicalModifier"), 100.0));
            helm.stats
                .push((vocab.intern("offensiveFireModifier"), 100.0));
            let p = push_item(&mut items, "experiment-pct", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "pct damage +100% phys +100% fire".to_string(),
                b,
                vec![p],
                vec![
                    "offensivePhysicalModifier".into(),
                    "offensiveFireModifier".into(),
                ],
            ));
        }
        // 3. global conversion item
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-conv", Slot::Head);
            helm.conversions.push((damage::PHYS, damage::FIRE, 50.0));
            let p = push_item(&mut items, "experiment-conv", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "global conversion 50% phys->fire".to_string(),
                b,
                vec![p],
                vec!["conversionInType".into()],
            ));
        }
        // 4. flat item skill modifier: +2 Grenado (naked at 14 -> 16)
        {
            let mut b = naked(14);
            let mut helm = magic("experiment-skillbonus", Slot::Head);
            helm.skill_bonuses.push((grenado.to_string(), 2));
            let p = push_item(&mut items, "experiment-skillbonus", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "item +2 Grenado (level 14 -> 16)".to_string(),
                b,
                vec![p.clone(), grenado.to_string()],
                vec!["offensivePhysicalMin".into(), "offensivePhysicalMax".into()],
            ));
        }
        // 5. % total damage item
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-total", Slot::Head);
            helm.stats
                .push((vocab.intern("offensiveTotalDamageModifier"), 50.0));
            let p = push_item(&mut items, "experiment-total", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "% total damage +50%".to_string(),
                b,
                vec![p],
                vec!["offensiveTotalDamageModifier".into()],
            ));
        }
        // 6. crit damage modifier item
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-crit", Slot::Head);
            helm.stats
                .push((vocab.intern("offensiveCritDamageModifier"), 100.0));
            let p = push_item(&mut items, "experiment-crit", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "crit damage +100%".to_string(),
                b,
                vec![p],
                vec!["offensiveCritDamageModifier".into()],
            ));
        }
        // 8. cooldown change item
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-cd", Slot::Head);
            helm.stats.push((vocab.intern("skillCooldownTime"), -0.5));
            let p = push_item(&mut items, "experiment-cd", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "cooldown -0.5s item".to_string(),
                b,
                vec![p],
                vec!["skillCooldownTime".into()],
            ));
        }
        // 11. life-leech item
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-leech", Slot::Head);
            helm.stats.push((vocab.intern("offensiveLifeLeech"), 10.0));
            let p = push_item(&mut items, "experiment-leech", helm);
            b.gear.items.insert(Slot::Head, p.clone());
            variants.push((
                "life-leech +10%".to_string(),
                b,
                vec![p],
                vec!["offensiveLifeLeech".into()],
            ));
        }
        // 12. multiple item modifiers on the same skill
        {
            let mut b = naked(16);
            let mut helm = magic("experiment-mod1", Slot::Head);
            helm.skill_modifiers
                .push(gd_model::items::ItemSkillModifier {
                    modified_skill: grenado.to_string(),
                    modifier_skill: "experiment-mod1/mod.dbr".to_string(),
                    stats: vec![(vocab.intern("offensiveLightningMin"), 30.0)],
                    conversions: Vec::new(),
                });
            let p1 = push_item(&mut items, "experiment-mod1", helm);
            let mut mod2 = magic("experiment-mod2", Slot::Shoulders);
            mod2.skill_modifiers
                .push(gd_model::items::ItemSkillModifier {
                    modified_skill: grenado.to_string(),
                    modifier_skill: "experiment-mod2/mod.dbr".to_string(),
                    stats: vec![(vocab.intern("offensiveLightningMax"), 70.0)],
                    conversions: Vec::new(),
                });
            let p2 = push_item(&mut items, "experiment-mod2", mod2);
            b.gear.items.insert(Slot::Head, p1.clone());
            b.gear.items.insert(Slot::Shoulders, p2.clone());
            variants.push((
                "two item modifiers on Grenado".to_string(),
                b,
                vec![p1, p2],
                vec![
                    "offensiveLightningMin".into(),
                    "offensiveLightningMax".into(),
                ],
            ));
        }

        // Phase 2: evaluator over the finished item db.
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
            skill_index: std::collections::HashMap::new(),
            item_sets: std::collections::HashMap::new(),
            refs: crate::build::StatRefs::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();
        let mut reports = Vec::new();

        // 1. naked rank sweep 1..=16
        for level in 1..16u8 {
            let a = naked(level);
            let b = naked(level + 1);
            let rep = run_controlled_experiment(
                &ev,
                &a,
                &b,
                grenado,
                &target,
                &[],
                false,
                &cfg,
                &format!("naked rank {level} -> {}", level + 1),
                &[grenado],
                &["offensivePhysicalMin", "offensivePhysicalMax"],
            );
            if !rep.ok {
                reports.push(format!("{}: {:?}", rep.name, rep.problems));
            }
        }
        // 2-6, 8, 11-12: item experiments
        for (name, b, records, fields) in &variants {
            let base_b = naked(if name.contains("+2 Grenado") { 14 } else { 16 });
            let rep = run_controlled_experiment(
                &ev,
                &base_b,
                b,
                grenado,
                &target,
                &[],
                false,
                &cfg,
                name,
                &records.iter().map(String::as_str).collect::<Vec<_>>(),
                &fields.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            if !rep.ok {
                reports.push(format!("{}: {:?}", rep.name, rep.problems));
            }
        }
        // 7. Spirit/Cunning: attribute reallocation changes OA -> crit roll
        {
            let mut a = naked(16);
            let mut b = naked(16);
            a.attributes = [0, 0, 0];
            b.attributes = [0, 10, 0]; // +10 cunning -> +5 OA (0.5 cunning per OA)
            let rep = run_controlled_experiment(
                &ev,
                &a,
                &b,
                grenado,
                &target,
                &[],
                false,
                &cfg,
                "cunning +10 (OA +5)",
                &["character base"],
                &["characterDexterity"],
            );
            if !rep.ok {
                reports.push(format!("{}: {:?}", rep.name, rep.problems));
            }
        }
        // 9. direct vs DoT: Grenado has no DoT stage; its terms are all
        //    direct. Verify no DoT term appears in the ledger.
        {
            let ledger = build_ledger(&ev, &naked(16), grenado, &target, &[], false, &cfg)
                .expect("naked ledger");
            for line in &ledger.lines {
                assert!(
                    !line.source.contains("Electrocute") && !line.source.contains("offensiveLife"),
                    "DoT terms must not appear on the direct-damage Grenado ledger: {}",
                    line.source
                );
            }
        }
        // 10. weapon-damage scaling: Grenado is 0% weapon damage; equipping a
        //     weapon must not change the ledger.
        {
            let weapon_path = items
                .items
                .iter()
                .find(|i| i.slot == Slot::MainHand)
                .map(|i| i.path.clone())
                .expect("a weapon exists");
            let mut b = naked(16);
            b.gear.items.insert(Slot::MainHand, weapon_path.clone());
            let rep = run_controlled_experiment(
                &ev,
                &naked(16),
                &b,
                grenado,
                &target,
                &[],
                false,
                &cfg,
                "equip weapon on 0%-WD skill",
                &[weapon_path.as_str()],
                &["offensivePhysicalMin"],
            );
            if !rep.ok {
                reports.push(format!("{}: {:?}", rep.name, rep.problems));
            }
        }

        assert!(
            reports.is_empty(),
            "{} experiment(s) failed:\n{}",
            reports.len(),
            reports.join("\n")
        );
    }
}
