//! M20 roll corpus: the (item instance, rolled value, data min/max) triples
//! that seed-to-roll reconstruction would be validated against, plus the
//! distribution fit over the observed positions.
//!
//! The corpus is collected through M11's save import: every equipped item's
//! base + affix + relic-bonus stats that carry a nonzero
//! `lootRandomizerJitter` are enumerated against the data-derived roll range
//! (`nominal * (1 ± jitter/100)`), and every triple is pinned by the M1 data
//! fingerprint of the load it was collected under.
//!
//! **Observation status (2026-08-05)**: the v4-layout saves the importer can
//! read store only the per-item roll *seeds* (`seed`, `componentSeed`,
//! `augmentSeed`), never the rolled values, and the v11-layout saves (the
//! level-100 Sorcerer among them) are still uncracked. No in-game per-item
//! tooltip captures exist in this repo. So the collected corpus is a
//! *potential* corpus: N triples whose `roll` field is `None`. The fit
//! machinery is real and runs whenever a source attaches observed values;
//! with an empty observation set it reports exactly that and the verdict is
//! (b) "not enough evidence; staying on M11 modes".

use std::collections::BTreeMap;
use std::collections::HashMap;

use crate::items::{Item, ItemDb};
use crate::rolls::RollMode;
use crate::save::{SAVE_SLOT_ORDER, SaveCharacter, SaveEquipmentSlot};
use crate::vocab::StatVocab;

/// Where a triple's stat sits on the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StatSource {
    BaseItem,
    Prefix,
    Suffix,
    RelicBonus,
}

impl StatSource {
    pub fn label(self) -> &'static str {
        match self {
            StatSource::BaseItem => "base",
            StatSource::Prefix => "prefix",
            StatSource::Suffix => "suffix",
            StatSource::RelicBonus => "relic-bonus",
        }
    }
}

/// Coarse stat families for the per-family corpus breakdown. The classifier
/// follows the model's field conventions (`offensive*` damage, `defensive*`
/// sheet defense, `defensive{TypeName}` resistances per `charsheet.rs`,
/// `character*` sheet stats, `*Resist*`/RR resists, `skill*` skill
/// mechanics); anything else falls into `Other`. This is a reporting
/// taxonomy, not a claim about which stats the evaluator consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StatFamily {
    Damage,
    Defense,
    Resist,
    Speed,
    Energy,
    Skill,
    Other,
}

/// The ten damage-type names the resist fields are named after
/// (`defensive{Type}` per `crate::damage::TYPE_NAMES`).
const DAMAGE_TYPES: [&str; 10] = [
    "Physical",
    "Pierce",
    "Fire",
    "Cold",
    "Lightning",
    "Aether",
    "Chaos",
    "Vitality",
    "Poison",
    "Bleeding",
];

impl StatFamily {
    pub fn label(self) -> &'static str {
        match self {
            StatFamily::Damage => "damage",
            StatFamily::Defense => "defense",
            StatFamily::Resist => "resist",
            StatFamily::Speed => "speed",
            StatFamily::Energy => "energy",
            StatFamily::Skill => "skill",
            StatFamily::Other => "other",
        }
    }

    pub fn classify(name: &str) -> StatFamily {
        if name.starts_with("offensive") {
            // offensive*ReductionPercent (target-resist debuffs) and
            // offensiveTotalResistance sit in the resist family; the flat and
            // percent damage fields are the rest.
            if name.contains("Resistance") || name.contains("ReductionPercent") {
                StatFamily::Resist
            } else {
                StatFamily::Damage
            }
        } else if name.starts_with("retaliation") || name.starts_with("conversionPercentage") {
            StatFamily::Damage
        } else if name.starts_with("augmentSkill") {
            StatFamily::Skill
        } else if let Some(rest) = name.strip_prefix("defensive") {
            let type_named = rest
                .trim_end_matches("Modifier")
                .trim_end_matches("MaxResist");
            if rest.contains("Resist")
                || rest.contains("Resistance")
                || rest.starts_with("Slow")
                || DAMAGE_TYPES.iter().any(|t| type_named.starts_with(t))
            {
                StatFamily::Resist
            } else {
                StatFamily::Defense
            }
        } else if name.starts_with("character") {
            if name.contains("Speed") {
                StatFamily::Speed
            } else if name.contains("Mana") || name.contains("Energy") {
                StatFamily::Energy
            } else {
                StatFamily::Defense
            }
        } else if name.starts_with("skill") {
            StatFamily::Skill
        } else if name.contains("Resist") || name.starts_with("resist") {
            StatFamily::Resist
        } else if name.contains("Mana") || name.contains("Energy") {
            StatFamily::Energy
        } else {
            StatFamily::Other
        }
    }
}

/// One (save item instance, rolled value, data min/max) triple.
#[derive(Debug, Clone, PartialEq)]
pub struct CorpusTriple {
    /// Character name + save path identifying the item instance.
    pub save_label: String,
    pub slot: String,
    pub base: String,
    pub prefix: String,
    pub suffix: String,
    /// The item's roll seed as stored in the save.
    pub seed: u32,
    /// The component's roll seed (`componentSeed` in the save).
    pub component_seed: u32,
    /// The augment's roll seed (`augmentSeed` in the save).
    pub augment_seed: u32,
    pub source: StatSource,
    /// Field name of the stat that rolls.
    pub stat: String,
    pub family: StatFamily,
    pub nominal: f32,
    pub min: f32,
    pub max: f32,
    pub jitter_pct: f32,
    /// The observed rolled value. Save imports attach `None` (saves store
    /// seeds, not values); a capture source (in-game tooltip dumps, a cracked
    /// value-carrying save format) attaches `Some`.
    pub roll: Option<f32>,
    /// M1 data fingerprint + version of the load this triple was collected
    /// under.
    pub data_fingerprint: String,
    pub game_version: String,
}

impl CorpusTriple {
    /// The observed roll's position in the data-defined range,
    /// `(roll - min) / (max - min)`, when an observation exists.
    pub fn position(&self) -> Option<f64> {
        let roll = self.roll?;
        let width = self.max - self.min;
        if width == 0.0 || !width.is_finite() {
            return None;
        }
        Some(((roll - self.min) / width) as f64)
    }

    /// A deterministic sort key so reports are byte-stable.
    fn key(&self) -> (String, String, u8, String, u32) {
        (
            self.save_label.clone(),
            self.slot.clone(),
            self.source as u8,
            self.stat.clone(),
            self.seed,
        )
    }
}

/// Everything the collector needs for one save.
pub struct CorpusInput<'a> {
    pub save: &'a SaveCharacter,
    pub save_label: String,
    pub items: &'a ItemDb,
    pub vocab: &'a StatVocab,
    pub data_fingerprint: String,
    pub game_version: String,
}

/// Collect the corpus of an imported save: every jittered stat on every
/// equipped item, with the data-defined range and the (unobserved) roll.
/// Returns the triples and per-slot warnings for unresolvable records.
pub fn collect_corpus(input: CorpusInput<'_>) -> (Vec<CorpusTriple>, Vec<String>) {
    let mut triples = Vec::new();
    let mut warnings = Vec::new();

    let mut affixes: HashMap<&str, &Item> = HashMap::new();
    for affix in input
        .items
        .prefixes
        .iter()
        .chain(input.items.suffixes.iter())
        .chain(input.items.relic_bonuses.iter())
    {
        affixes.insert(affix.path.as_str(), affix);
    }

    let mut slots: Vec<(String, &SaveEquipmentSlot)> = Vec::new();
    for (name, entry) in SAVE_SLOT_ORDER.iter().zip(input.save.equipment.iter()) {
        slots.push(((*name).to_string(), entry));
    }
    for (index, entry) in input.save.weapons1.iter().enumerate() {
        let name = if index == 0 { "Main Hand" } else { "Off Hand" };
        slots.push((name.to_string(), entry));
    }

    let emit = |triples: &mut Vec<CorpusTriple>,
                slot: &str,
                item: &crate::save::SaveItem,
                record: &Item,
                source: StatSource| {
        if record.jitter == 0.0 {
            return;
        }
        for &(idx, value) in &record.stats {
            if value == 0.0 {
                continue;
            }
            let (min, max) = RollMode::Nominal.range(value, record.jitter);
            let stat = input.vocab.name(idx).to_string();
            triples.push(CorpusTriple {
                save_label: input.save_label.clone(),
                slot: slot.to_string(),
                base: item.base_name.clone(),
                prefix: item.prefix_name.clone(),
                suffix: item.suffix_name.clone(),
                seed: item.seed,
                component_seed: item.component_seed,
                augment_seed: item.augment_seed,
                source,
                stat: stat.clone(),
                family: StatFamily::classify(&stat),
                nominal: value,
                min,
                max,
                jitter_pct: record.jitter,
                roll: None,
                data_fingerprint: input.data_fingerprint.clone(),
                game_version: input.game_version.clone(),
            });
        }
    };

    for (slot, entry) in &slots {
        if !entry.used || entry.item.base_name.is_empty() {
            continue;
        }
        let item = &entry.item;
        let base = input
            .items
            .by_path
            .get(&item.base_name)
            .and_then(|&id| input.items.items.get(id as usize));
        let prefix = affixes.get(item.prefix_name.as_str()).copied();
        let suffix = affixes.get(item.suffix_name.as_str()).copied();
        let relic_bonus = if slot == "Relic" {
            affixes.get(item.relic_bonus.as_str()).copied()
        } else {
            None
        };

        match base {
            Some(record) => emit(&mut triples, slot, item, record, StatSource::BaseItem),
            None if !item.base_name.is_empty() => warnings.push(format!(
                "{}: base item {} not in the item database",
                slot, item.base_name
            )),
            None => {}
        }
        match prefix {
            Some(record) => emit(&mut triples, slot, item, record, StatSource::Prefix),
            None if !item.prefix_name.is_empty() => warnings.push(format!(
                "{}: prefix {} not in the affix database",
                slot, item.prefix_name
            )),
            None => {}
        }
        match suffix {
            Some(record) => emit(&mut triples, slot, item, record, StatSource::Suffix),
            None if !item.suffix_name.is_empty() => warnings.push(format!(
                "{}: suffix {} not in the affix database",
                slot, item.suffix_name
            )),
            None => {}
        }
        match relic_bonus {
            Some(record) => emit(&mut triples, slot, item, record, StatSource::RelicBonus),
            None if !item.relic_bonus.is_empty() => warnings.push(format!(
                "{}: relic bonus {} not in the affix database",
                slot, item.relic_bonus
            )),
            None => {}
        }
    }

    triples.sort_by_key(CorpusTriple::key);
    (triples, warnings)
}

/// Two-sided Kolmogorov-Smirnov statistic and asymptotic p-value against the
/// uniform(0,1) distribution, over observed roll positions. `None` when there
/// is nothing to test.
pub fn ks_uniform(positions: &[f64]) -> Option<(f64, f64)> {
    if positions.is_empty() {
        return None;
    }
    let mut x: Vec<f64> = positions
        .iter()
        .copied()
        .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
        .collect();
    if x.is_empty() {
        return None;
    }
    x.sort_by(f64::total_cmp);
    let mut d: f64 = 0.0;
    let n = x.len() as f64;
    for (i, &v) in x.iter().enumerate() {
        let i = i as f64;
        // Supremum over the empirical CDF vs the uniform CDF at every step.
        d = d.max((i / n - v).abs()).max(((i + 1.0) / n - v).abs());
    }
    let lambda = n.sqrt() * d;
    let mut p = 0.0;
    for k in 1..=100 {
        let term = (-2.0 * (k as f64).powi(2) * lambda * lambda).exp();
        p += if k % 2 == 1 { term } else { -term };
        if term < 1e-14 {
            break;
        }
    }
    let p = (2.0 * p).clamp(0.0, 1.0);
    Some((d, p))
}

/// The held-out fit: positions are split deterministically (by triple key
/// hash) into a fit half and a validation half, and the KS result is reported
/// for both. With no fitted parameters the halves are interchangeable; the
/// split keeps the validation honest when the distribution family is later
/// estimated on the fit half.
pub fn fit_positions(triples: &[CorpusTriple]) -> FitReport {
    let mut all: Vec<f64> = Vec::new();
    let mut fit: Vec<f64> = Vec::new();
    let mut hold: Vec<f64> = Vec::new();
    for triple in triples {
        let Some(p) = triple.position() else {
            continue;
        };
        all.push(p);
        let key = triple.key();
        if key_hash(&key).is_multiple_of(2) {
            fit.push(p);
        } else {
            hold.push(p);
        }
    }
    let mean = |v: &[f64]| -> Option<f64> {
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    };
    let std = |v: &[f64]| -> Option<f64> {
        let m = mean(v)?;
        let var = v.iter().map(|p| (p - m) * (p - m)).sum::<f64>() / v.len() as f64;
        Some(var.sqrt())
    };
    FitReport {
        n_observed: all.len(),
        ks_all: ks_uniform(&all),
        ks_fit: ks_uniform(&fit),
        ks_held_out: ks_uniform(&hold),
        mean_position: mean(&all),
        std_position: std(&all),
    }
}

/// Deterministic hash of a triple key, used for the fit/hold-out split.
fn key_hash(key: &(String, String, u8, String, u32)) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for byte in key.0.bytes().chain(key.1.bytes()) {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h ^= u64::from(key.2);
    h = h.wrapping_mul(0x1000_0000_01b3);
    for byte in key.3.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h ^= u64::from(key.4);
    h
}

/// Result of [`fit_positions`]: the KS statistics and position moments.
#[derive(Debug, Clone, Default)]
pub struct FitReport {
    /// Triples with an observed roll (the only ones the fit can use).
    pub n_observed: usize,
    /// KS statistic + p-value over all observed positions.
    pub ks_all: Option<(f64, f64)>,
    /// KS statistic + p-value over the deterministic fit half.
    pub ks_fit: Option<(f64, f64)>,
    /// KS statistic + p-value over the deterministic held-out half.
    pub ks_held_out: Option<(f64, f64)>,
    pub mean_position: Option<f64>,
    pub std_position: Option<f64>,
}

/// Jitter census over the loaded affix records: how many records carry each
/// nonzero `lootRandomizerJitter` percent. This is the data-defined roll
/// range evidence — the ranges themselves come from the records, not from a
/// fit.
pub fn jitter_census(
    prefixes: &[Item],
    suffixes: &[Item],
    relic_bonuses: &[Item],
) -> Vec<(f32, usize)> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    for record in prefixes.iter().chain(suffixes).chain(relic_bonuses) {
        if record.jitter != 0.0 {
            *counts.entry(record.jitter.to_bits()).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .map(|(bits, n)| (f32::from_bits(bits), n))
        .collect()
}

// ---- the four-question roll analysis (M21a) ----

/// Pearson correlation over two samples; `None` when either sample has
/// zero variance or fewer than two points.
pub fn pearson(x: &[f64], y: &[f64]) -> Option<f64> {
    let n = x.len().min(y.len());
    if n < 2 {
        return None;
    }
    let mx = x.iter().take(n).sum::<f64>() / n as f64;
    let my = y.iter().take(n).sum::<f64>() / n as f64;
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let dx = x[i] - mx;
        let dy = y[i] - my;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx == 0.0 || syy == 0.0 {
        return None;
    }
    Some(sxy / (sxx * syy).sqrt())
}

/// Rank a sample with average ranks for ties (Spearman's rank transform).
fn ranks(vals: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..vals.len()).collect();
    order.sort_by(|&a, &b| vals[a].total_cmp(&vals[b]));
    let mut out = vec![0.0; vals.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i + 1;
        while j < order.len() && vals[order[j]] == vals[order[i]] {
            j += 1;
        }
        let avg = (i + 1 + j) as f64 / 2.0; // mean of ranks i+1 ..= j
        for &k in &order[i..j] {
            out[k] = avg;
        }
        i = j;
    }
    out
}

/// Spearman rank correlation between two samples; `None` when either sample
/// has constant values (all ranks tied) or fewer than two points.
pub fn spearman(x: &[f64], y: &[f64]) -> Option<f64> {
    let n = x.len().min(y.len());
    if n < 2 {
        return None;
    }
    let (rx, ry) = (ranks(&x[..n]), ranks(&y[..n]));
    if rx.iter().all(|r| *r == rx[0]) || ry.iter().all(|r| *r == ry[0]) {
        return None;
    }
    pearson(&rx, &ry)
}

/// The M21a four-question analysis over observed rolls: uniformity within
/// the data range (KS), quantization to a discrete grid, same-item
/// cross-stat correlation (independent vs sequential draws), and
/// seed-dependence. Every statistic is computed only from triples with an
/// observed roll; with too few observations the caller reports
/// insufficiency instead of quoting these numbers.
#[derive(Debug, Clone, Default)]
pub struct RollAnalysis {
    /// Observed rolls analyzed.
    pub n: usize,
    /// Two-sided KS statistic + asymptotic p-value against uniform(0,1)
    /// over observed positions.
    pub ks_uniform: Option<(f64, f64)>,
    /// Number of distinct positions (after 1e-6 rounding).
    pub distinct_positions: usize,
    /// True when fewer than half of the positions are distinct: the rolls
    /// land on a discrete grid, not a continuum.
    pub quantized: bool,
    /// Typical grid step between consecutive distinct positions (median of
    /// the sorted unique gaps), when quantized.
    pub quantized_step: Option<f64>,
    /// Number of same-item stat pairs with >= 5 item instances.
    pub cross_stat_pairs: usize,
    /// Mean Pearson r of same-item cross-stat position pairs.
    pub cross_stat_mean_r: Option<f64>,
    /// Mean absolute Pearson r of those pairs.
    pub cross_stat_mean_abs_r: Option<f64>,
    /// Spearman(seed, position) over all observed triples.
    pub seed_spearman: Option<f64>,
    /// Spearman(seed, position) per family, for families with >= 20
    /// observed triples.
    pub seed_family_spearman: Vec<(StatFamily, f64)>,
}

/// Minimum observations for the four-question analysis (the M21a brief:
/// with fewer than this, report "insufficient — need N more", no
/// inference).
pub const ROLL_ANALYSIS_MIN: usize = 100;

/// Minimum per-family count for a per-family seed statistic.
const FAMILY_MIN: usize = 20;

/// Minimum item-instance count for a same-item stat pair correlation.
const PAIR_MIN: usize = 5;

/// The stat identity used for cross-stat pairing: the canonical capture key
/// when the field is a damage field, else the field name lowercased.
fn stat_key(t: &CorpusTriple) -> String {
    crate::capture::canonical_stat(&t.stat).unwrap_or_else(|| t.stat.to_ascii_lowercase())
}

/// Run the four-question analysis. Statistic fields are `None`/empty when
/// the data cannot support them (e.g. all seeds equal, no co-occurring
/// stat pairs); `n` reports exactly how many observed rolls were used.
pub fn analyze_rolls(triples: &[CorpusTriple]) -> RollAnalysis {
    let observed: Vec<&CorpusTriple> = triples.iter().filter(|t| t.roll.is_some()).collect();
    let n = observed.len();
    let mut out = RollAnalysis {
        n,
        ..Default::default()
    };
    if n == 0 {
        return out;
    }

    // 1. Uniformity: KS against uniform(0,1) over positions.
    let positions: Vec<f64> = observed.iter().filter_map(|t| t.position()).collect();
    out.ks_uniform = ks_uniform(&positions);

    // 2. Quantization: distinct positions vs the observation count.
    let mut uniq: Vec<f64> = positions.clone();
    uniq.sort_by(f64::total_cmp);
    uniq.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
    out.distinct_positions = uniq.len();
    out.quantized = uniq.len() * 2 < n;
    if out.quantized && uniq.len() > 1 {
        let mut gaps: Vec<f64> = uniq.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_by(f64::total_cmp);
        out.quantized_step = Some(gaps[gaps.len() / 2]);
    }

    // 3. Same-item cross-stat correlation: for stat pairs co-occurring on
    //    >= PAIR_MIN item instances, Pearson over the items' positions.
    let mut items: BTreeMap<(String, String, u32), Vec<&CorpusTriple>> = BTreeMap::new();
    for t in &observed {
        items
            .entry((t.save_label.clone(), t.slot.clone(), t.seed))
            .or_default()
            .push(t);
    }
    let mut pairs: HashMap<(String, String), Vec<(f64, f64)>> = HashMap::new();
    for group in items.values() {
        let stats: Vec<(String, f64)> = group
            .iter()
            .filter_map(|t| Some((stat_key(t), t.position()?)))
            .collect();
        for i in 0..stats.len() {
            for j in (i + 1)..stats.len() {
                let (a, pa) = &stats[i];
                let (b, pb) = &stats[j];
                if a == b {
                    continue;
                }
                let key = if a < b {
                    (a.clone(), b.clone())
                } else {
                    (b.clone(), a.clone())
                };
                pairs.entry(key).or_default().push((*pa, *pb));
            }
        }
    }
    let mut rs: Vec<f64> = Vec::new();
    for xy in pairs.values() {
        if xy.len() < PAIR_MIN {
            continue;
        }
        let (xs, ys): (Vec<f64>, Vec<f64>) = xy.iter().copied().unzip();
        if let Some(r) = pearson(&xs, &ys) {
            rs.push(r);
        }
    }
    out.cross_stat_pairs = rs.len();
    if !rs.is_empty() {
        out.cross_stat_mean_r = Some(rs.iter().sum::<f64>() / rs.len() as f64);
        out.cross_stat_mean_abs_r = Some(rs.iter().map(|r| r.abs()).sum::<f64>() / rs.len() as f64);
    }

    // 4. Seed-dependence: Spearman(seed, position) overall and per family
    //    (>= FAMILY_MIN observations).
    let seeds: Vec<f64> = observed.iter().map(|t| f64::from(t.seed)).collect();
    out.seed_spearman = spearman(&seeds, &positions);
    let mut by_family: BTreeMap<StatFamily, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for (i, t) in observed.iter().enumerate() {
        if let Some(p) = t.position() {
            by_family.entry(t.family).or_default().0.push(seeds[i]);
            by_family.entry(t.family).or_default().1.push(p);
        }
    }
    for (family, (fs, ps)) in by_family {
        if fs.len() >= FAMILY_MIN
            && let Some(r) = spearman(&fs, &ps)
        {
            out.seed_family_spearman.push((family, r));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::{Classification, Slot};
    use crate::vocab::SparseStat;

    fn vocab() -> StatVocab {
        let mut v = StatVocab::new();
        v.intern("offensiveFire");
        v.intern("offensiveFireModifier");
        v.intern("defensiveLife");
        v.intern("characterLifeRegenModifier");
        v.intern("characterAttackSpeedModifier");
        v.intern("characterManaModifier");
        v.intern("defensiveDexterity");
        v.intern("offensiveTotalResistance");
        v.intern("defensiveAllResistance");
        v.intern("skillCooldownReduction");
        v.intern("bleedingResistance");
        v.intern("unknownThing");
        v
    }

    #[test]
    fn family_classifier_covers_the_installed_field_scheme() {
        let cases = [
            ("offensiveFire", StatFamily::Damage),
            ("offensiveFireModifier", StatFamily::Damage),
            ("offensivePhysicalMin", StatFamily::Damage),
            ("offensiveLightningMax", StatFamily::Damage),
            ("offensiveCritDamageModifier", StatFamily::Damage),
            ("offensiveTotalResistance", StatFamily::Resist),
            ("offensiveFireReductionPercent", StatFamily::Resist),
            ("defensiveLife", StatFamily::Defense),
            ("defensiveLifeModifier", StatFamily::Defense),
            ("defensiveDexterity", StatFamily::Defense),
            ("defensiveOffensive", StatFamily::Defense),
            ("defensiveProtection", StatFamily::Defense),
            ("defensiveAbsorptionModifier", StatFamily::Defense),
            ("defensiveAllResistance", StatFamily::Resist),
            ("defensiveAllMaxResist", StatFamily::Resist),
            ("defensiveElementalResistance", StatFamily::Resist),
            ("defensiveFire", StatFamily::Resist),
            ("defensiveFireModifier", StatFamily::Resist),
            ("defensiveFireMaxResist", StatFamily::Resist),
            ("defensiveBleeding", StatFamily::Resist),
            ("defensiveChaos", StatFamily::Resist),
            ("defensiveSlowLifeLeach", StatFamily::Resist),
            ("defensiveSlowLifeLeachDuration", StatFamily::Resist),
            ("characterLife", StatFamily::Defense),
            ("characterLifeRegenModifier", StatFamily::Defense),
            ("characterOffensiveAbilityModifier", StatFamily::Defense),
            ("characterAttackSpeedModifier", StatFamily::Speed),
            ("characterRunSpeedModifier", StatFamily::Speed),
            ("characterSpellCastSpeedMaxModifier", StatFamily::Speed),
            ("characterManaModifier", StatFamily::Energy),
            ("characterManaRegen", StatFamily::Energy),
            ("characterManaLimitReserveModifier", StatFamily::Energy),
            ("skillCooldownReduction", StatFamily::Skill),
            ("skillManaCostReduction", StatFamily::Skill),
            ("augmentSkillLevel1", StatFamily::Skill),
            ("retaliationGlobalChance", StatFamily::Damage),
            ("retaliationSlowAttackSpeedMin", StatFamily::Damage),
            ("bleedingResistance", StatFamily::Resist),
            ("unknownThing", StatFamily::Other),
        ];
        for (name, expected) in cases {
            assert_eq!(StatFamily::classify(name), expected, "{name}");
        }
    }

    fn affix(path: &str, jitter: f32, stats: Vec<SparseStat>) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: "LootRandomizer".to_string(),
            name: String::new(),
            slot: Slot::Amulet,
            level: 70,
            attribute_scale: 0.0,
            classification: Classification::Magical,
            stats,
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            two_hand: false,
        }
    }

    #[test]
    fn collector_enumerates_jittered_stats_with_the_data_range() {
        let vocab = vocab();
        let fire = vocab.get("offensiveFire").unwrap();
        let life = vocab.get("defensiveLife").unwrap();

        let items = ItemDb {
            prefixes: vec![affix(
                "records/items/lootaffixes/prefix/test01.dbr",
                20.0,
                vec![(fire, 100.0)],
            )],
            suffixes: vec![affix(
                "records/items/lootaffixes/suffix/test02.dbr",
                20.0,
                vec![(life, 300.0)],
            )],
            ..Default::default()
        };

        let save = SaveCharacter {
            name: "Tester".to_string(),
            equipment: vec![SaveEquipmentSlot {
                used: true,
                item: crate::save::SaveItem {
                    base_name: "records/items/gear/slot0.dbr".to_string(),
                    prefix_name: "records/items/lootaffixes/prefix/test01.dbr".to_string(),
                    suffix_name: "records/items/lootaffixes/suffix/test02.dbr".to_string(),
                    seed: 0x1234,
                    component_seed: 0x5678,
                    augment_seed: 0x9abc,
                    ..Default::default()
                },
            }],
            ..Default::default()
        };

        let (triples, warnings) = collect_corpus(CorpusInput {
            save: &save,
            save_label: "Tester /tmp/save.gdc".to_string(),
            items: &items,
            vocab: &vocab,
            data_fingerprint: "f".repeat(64),
            game_version: "test".to_string(),
        });

        // The base item does not resolve; the two affixes do.
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("slot0.dbr"));
        assert_eq!(triples.len(), 2);
        let prefix_triple = triples
            .iter()
            .find(|t| t.source == StatSource::Prefix)
            .unwrap();
        assert_eq!(prefix_triple.stat, "offensiveFire");
        assert_eq!(prefix_triple.nominal, 100.0);
        assert!(
            (prefix_triple.min - 80.0).abs() < 1e-3 && (prefix_triple.max - 120.0).abs() < 1e-3,
            "range {:?}",
            (prefix_triple.min, prefix_triple.max)
        );
        assert_eq!(prefix_triple.jitter_pct, 20.0);
        assert_eq!(prefix_triple.seed, 0x1234);
        assert_eq!(prefix_triple.component_seed, 0x5678);
        assert_eq!(prefix_triple.augment_seed, 0x9abc);
        assert_eq!(prefix_triple.family, StatFamily::Damage);
        assert_eq!(prefix_triple.roll, None);
        assert_eq!(prefix_triple.data_fingerprint.len(), 64);
        let suffix_triple = triples
            .iter()
            .find(|t| t.source == StatSource::Suffix)
            .unwrap();
        assert!(
            (suffix_triple.min - 240.0).abs() < 1e-3 && (suffix_triple.max - 360.0).abs() < 1e-3,
            "range {:?}",
            (suffix_triple.min, suffix_triple.max)
        );
        assert_eq!(suffix_triple.family, StatFamily::Defense);
    }

    #[test]
    fn collector_skips_fixed_stats_and_unresolved_affixes() {
        let vocab = vocab();
        let fire = vocab.get("offensiveFire").unwrap();
        let items = ItemDb {
            prefixes: vec![affix(
                "records/items/lootaffixes/prefix/fixed.dbr",
                0.0,
                vec![(fire, 100.0)],
            )],
            suffixes: Vec::new(),
            ..Default::default()
        };
        let save = SaveCharacter {
            name: "T".to_string(),
            equipment: vec![SaveEquipmentSlot {
                used: true,
                item: crate::save::SaveItem {
                    base_name: "records/items/gear/slot0.dbr".to_string(),
                    prefix_name: "records/items/lootaffixes/prefix/fixed.dbr".to_string(),
                    suffix_name: "records/items/lootaffixes/suffix/nonexistent.dbr".to_string(),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };
        let (triples, warnings) = collect_corpus(CorpusInput {
            save: &save,
            save_label: "T /tmp/s.gdc".to_string(),
            items: &items,
            vocab: &vocab,
            data_fingerprint: "f".repeat(64),
            game_version: "test".to_string(),
        });
        // Jitter 0: no triple. Unresolved suffix: one warning.
        assert!(triples.is_empty());
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().any(|w| w.contains("nonexistent.dbr")));
    }

    #[test]
    fn ks_uniform_accepts_uniform_and_rejects_skewed_positions() {
        // Uniform positions: the test must not reject.
        let uniform: Vec<f64> = (0..200).map(|i| (i as f64 + 0.5) / 200.0).collect();
        let (d, p) = ks_uniform(&uniform).unwrap();
        assert!(d < 0.1, "uniform D = {d}");
        assert!(p > 0.05, "uniform p = {p}");

        // Skewed positions (mass at the top of the range): the test rejects.
        let skewed: Vec<f64> = (0..200).map(|i| ((i as f64) / 200.0).powi(3)).collect();
        let (d, p) = ks_uniform(&skewed).unwrap();
        assert!(d > 0.15, "skewed D = {d}");
        assert!(p < 0.05, "skewed p = {p}");

        assert!(ks_uniform(&[]).is_none());
    }

    #[test]
    fn fit_positions_uses_only_observed_triples_and_splits_held_out() {
        let mut triples: Vec<CorpusTriple> = Vec::new();
        for i in 0..100 {
            triples.push(CorpusTriple {
                save_label: "S".to_string(),
                slot: format!("slot{}", i % 14),
                base: format!("records/items/gear/{i}.dbr"),
                prefix: String::new(),
                suffix: String::new(),
                seed: i as u32,
                component_seed: 0,
                augment_seed: 0,
                source: StatSource::Prefix,
                stat: "offensiveFire".to_string(),
                family: StatFamily::Damage,
                nominal: 100.0,
                min: 80.0,
                max: 120.0,
                jitter_pct: 20.0,
                roll: Some(80.0 + 40.0 * (i % 100) as f32 / 99.0),
                data_fingerprint: "f".repeat(64),
                game_version: "test".to_string(),
            });
        }
        let report = fit_positions(&triples);
        assert_eq!(report.n_observed, 100);
        assert!(report.ks_all.is_some());
        assert!(report.ks_fit.is_some());
        assert!(report.ks_held_out.is_some());
        let (fit, hold) = (report.ks_fit.unwrap(), report.ks_held_out.unwrap());
        assert!(fit.1 > 0.05 && hold.1 > 0.05, "fit {fit:?} hold {hold:?}");
        let mean = report.mean_position.unwrap();
        assert!((mean - 0.5).abs() < 0.1, "mean {mean}");

        // Unobserved triples are excluded.
        let mut none: Vec<CorpusTriple> = triples.clone();
        for t in &mut none {
            t.roll = None;
        }
        let empty = fit_positions(&none);
        assert_eq!(empty.n_observed, 0);
        assert!(empty.ks_all.is_none());
        assert!(empty.mean_position.is_none());
    }

    #[test]
    fn jitter_census_counts_nonzero_jitter_per_value() {
        let vocab = vocab();
        let fire = vocab.get("offensiveFire").unwrap();
        let life = vocab.get("defensiveLife").unwrap();
        let prefixes = vec![
            affix("a.dbr", 20.0, vec![(fire, 1.0)]),
            affix("b.dbr", 20.0, vec![(life, 1.0)]),
            affix("c.dbr", 33.0, vec![(fire, 1.0)]),
            affix("d.dbr", 0.0, vec![(fire, 1.0)]),
        ];
        let census = jitter_census(&prefixes, &[], &[]);
        assert_eq!(
            census,
            vec![(20.0, 2), (33.0, 1)],
            "jitter 0 records are excluded"
        );
    }

    fn observed_triple(save: &str, slot: &str, seed: u32, stat: &str, roll: f32) -> CorpusTriple {
        CorpusTriple {
            save_label: save.to_string(),
            slot: slot.to_string(),
            base: "records/items/gear/x.dbr".to_string(),
            prefix: String::new(),
            suffix: String::new(),
            seed,
            component_seed: 0,
            augment_seed: 0,
            source: StatSource::Prefix,
            stat: stat.to_string(),
            family: StatFamily::classify(stat),
            nominal: 10.0,
            min: 5.0,
            max: 15.0,
            jitter_pct: 50.0,
            roll: Some(roll),
            data_fingerprint: "f".repeat(64),
            game_version: "test".to_string(),
        }
    }

    #[test]
    fn spearman_matches_hand_computed_monotone_and_random_cases() {
        // Perfectly monotone: r = 1.
        let x: Vec<f64> = (1..=10).map(|i| i as f64).collect();
        let y: Vec<f64> = x.iter().map(|v| v * 2.0 + 7.0).collect();
        assert!((spearman(&x, &y).unwrap() - 1.0).abs() < 1e-9);

        // Perfectly anti-monotone: r = -1.
        let y2: Vec<f64> = x.iter().rev().copied().collect();
        assert!((spearman(&x, &y2).unwrap() + 1.0).abs() < 1e-9);

        // Ties get average ranks; constant samples yield None.
        let ties = vec![1.0, 1.0, 2.0, 2.0, 3.0, 3.0];
        assert!(spearman(&ties, &x).is_some());
        assert!(spearman(&[1.0; 5], &x).is_none());
        assert!(spearman(&x, &[1.0; 5]).is_none());
        assert!(spearman(&[], &[]).is_none());
    }

    #[test]
    fn analysis_reports_uniformity_quantization_and_seed_behavior() {
        // 120 observed rolls: uniformly spread positions, quantized to a
        // 0.1 grid, seeds uncorrelated with position, two co-occurring
        // stats per item with an identical (correlated) pattern.
        let mut triples = Vec::new();
        for i in 0..60 {
            let pos = ((i % 10) as f64 + 0.5) / 10.0; // 0.05, 0.15, ... 0.95 grid
            let roll = 5.0 + pos * 10.0;
            let seed = i as u32; // deliberately NOT correlated with pos
            triples.push(observed_triple(
                "S",
                "Amulet",
                seed,
                "offensiveFire",
                roll as f32,
            ));
            triples.push(observed_triple(
                "S",
                "Amulet",
                seed,
                "offensiveLightning",
                roll as f32,
            ));
        }
        let a = analyze_rolls(&triples);
        assert_eq!(a.n, 120);
        let (d, p) = a.ks_uniform.unwrap();
        assert!(d < 0.15, "uniform positions D = {d}");
        assert!(p > 0.05, "uniform p = {p}");
        assert!(a.quantized, "0.1 grid is a quantization");
        assert!((a.quantized_step.unwrap() - 0.1).abs() < 1e-6);
        // Same-item cross-stat correlation: the two stats move together
        // exactly (identical rolls), so mean |r| = 1.
        assert_eq!(a.cross_stat_pairs, 1);
        assert!((a.cross_stat_mean_abs_r.unwrap() - 1.0).abs() < 1e-9);
        // Seeds are sequential but positions are a fixed grid: the rank
        // correlation is essentially zero.
        let sr = a.seed_spearman.unwrap();
        assert!(sr.abs() < 0.2, "seed spearman {sr}");
    }

    #[test]
    fn analysis_detects_seed_correlated_rolls_and_family_gating() {
        // Positions that INCREASE with the seed: strong seed-dependence.
        let mut triples = Vec::new();
        for i in 0..40 {
            let pos = i as f64 / 39.0;
            let roll = 5.0 + pos * 10.0;
            triples.push(observed_triple(
                "S",
                "Amulet",
                1000 + i,
                "offensiveFire",
                roll as f32,
            ));
        }
        let a = analyze_rolls(&triples);
        let sr = a.seed_spearman.unwrap();
        assert!(sr > 0.9, "monotone seed dependence r = {sr}");
        // The damage family has 40 >= FAMILY_MIN observations.
        assert!(
            a.seed_family_spearman
                .iter()
                .any(|(f, r)| *f == StatFamily::Damage && *r > 0.9)
        );

        // Family gating: a family with only 5 observations is not reported.
        let mut triples = Vec::new();
        for i in 0..5 {
            triples.push(observed_triple("S", "Amulet", i, "defensiveLife", 10.0));
        }
        let a = analyze_rolls(&triples);
        assert!(a.seed_family_spearman.is_empty());
    }

    #[test]
    fn analysis_returns_empty_statistics_without_observed_rolls() {
        let mut triples = Vec::new();
        for i in 0..10 {
            let mut t = observed_triple("S", "Amulet", i, "offensiveFire", 10.0);
            t.roll = None;
            triples.push(t);
        }
        let a = analyze_rolls(&triples);
        assert_eq!(a.n, 0);
        assert!(a.ks_uniform.is_none());
        assert!(!a.quantized);
        assert!(a.seed_spearman.is_none());
    }

    #[test]
    fn negative_nominal_range_orders_and_position_uses_sorted_endpoints() {
        let mut vocab = vocab();
        vocab.intern("defensiveProtectionModifier");
        let items = ItemDb {
            prefixes: vec![affix(
                "records/items/lootaffixes/prefix/neg.dbr",
                25.0,
                vec![(vocab.get("defensiveProtectionModifier").unwrap(), -40.0)],
            )],
            ..Default::default()
        };
        let save = SaveCharacter {
            name: "T".to_string(),
            equipment: vec![SaveEquipmentSlot {
                used: true,
                item: crate::save::SaveItem {
                    base_name: "records/items/gear/slot0.dbr".to_string(),
                    prefix_name: "records/items/lootaffixes/prefix/neg.dbr".to_string(),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };
        let (triples, _) = collect_corpus(CorpusInput {
            save: &save,
            save_label: "T /tmp/s.gdc".to_string(),
            items: &items,
            vocab: &vocab,
            data_fingerprint: "f".repeat(64),
            game_version: "test".to_string(),
        });
        let t = &triples[0];
        // -40 ± 25% spans -50..-30, endpoints sorted so min <= nominal <= max.
        assert!((t.min + 50.0).abs() < 1e-4);
        assert!((t.max + 30.0).abs() < 1e-4);
        assert!(t.min <= t.nominal && t.nominal <= t.max);
    }
}
