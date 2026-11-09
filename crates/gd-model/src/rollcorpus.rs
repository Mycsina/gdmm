//! roll corpus: the (item instance, rolled value, data min/max) triples
//! that seed-to-roll reconstruction is validated against, plus the
//! distribution fit over the observed positions.
//!
//! The corpus is collected through save import: every equipped item's
//! base + affix + relic-bonus stats that carry a nonzero
//! `lootRandomizerJitter` are enumerated against the data-derived roll range
//! (`nominal * (1 ± jitter/100)`), and every triple is pinned by the data
//! fingerprint of the load it was collected under. Stats that scale with
//! the item's offensive scale (`attributeScalePercent` + affix
//! `lootRandomizerScale`) carry the scaled game-displayed bounds instead
//! (see [`CorpusTriple::scale_pct`]).
//!
//! The saves the importer can read store only the per-item roll *seeds*
//! (`seed`, `componentSeed`,
//! `augmentSeed`), never the rolled values, and the v11-layout saves are
//! now cracked but equally seed-only. So `roll` (the observation slot)
//! stays `None` and the fit machinery reports insufficiency. seed
//! engine ([`crate::rollengine`]) is wired in here: every triple whose
//! item's records are all resolvable and modeled carries the engine's
//! reconstructed value in `predicted` (kept separate from `roll` so the
//! observation-based fit never consumes engine output). Items with
//! unmodeled fields are reported via a warning and keep `predicted:
//! None`; relic-bonus sources are not rolled by the engine (no seed is
//! defined for them in the save layout) and also stay `None`.

use std::collections::BTreeMap;
use std::collections::HashMap;

use crate::items::{Item, ItemDb};
use crate::rolls::RollMode;
use crate::save::{SAVE_SLOT_ORDER, SaveCharacter, SaveEquipmentSlot, SaveItem};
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
    /// The item's offensive scale percent: `attributeScalePercent` from the
    /// base record plus `lootRandomizerScale` from the prefix and suffix
    /// (the seed engine's resolution, see [`crate::rollengine::roll_item`]).
    /// When nonzero and the stat is scale-eligible, `nominal`/`min`/`max`
    /// carry the scaled game-displayed bounds (`apply_scale`); `jitter_pct`
    /// stays the data jitter.
    pub scale_pct: f32,
    /// The observed rolled value. Save imports attach `None` (saves store
    /// seeds, not values); a capture source (in-game tooltip dumps, a cracked
    /// value-carrying save format) attaches `Some`.
    pub roll: Option<f32>,
    /// The seed-engine's reconstructed value for this stat: the
    /// exact value the game's PRNG stream rolls for this item instance
    /// under the ported draw order. `None` when the engine does not model
    /// the item (unmodeled fields, an unresolved record, or a
    /// relic-bonus source the engine does not roll). This is a prediction,
    /// not an observation — it is kept separate from `roll` so the
    /// observation-based fit machinery never sees engine output.
    pub predicted: Option<f32>,
    /// data fingerprint + version of the load this triple was collected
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
/// Each triple additionally carries the seed-engine's reconstructed
/// value for its stat (see [`CorpusTriple::predicted`]) whenever the
/// item's records are all resolvable and the engine models them.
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

    /// The seed-engine result for one slot's item: the per-field rolled
    /// values (when the engine models the item), the fields the engine
    /// does not model (when it bails), and how many of the
    /// base/prefix/suffix records contribute to each field.
    struct SlotRoll {
        values: Option<BTreeMap<String, f64>>,
        contributors: HashMap<String, usize>,
        unmodeled: Option<Vec<String>>,
    }

    /// The engine inputs for one record: its stats by name (conversions
    /// expanded into their `conversionPercentage` + in/out type text rows),
    /// plus the record's own roll context fields (`lootRandomizerJitter`
    /// for affixes; the `Class` text on the base record).
    fn record_inputs<'a>(
        record: &'a Item,
        vocab: &'a StatVocab,
        is_base: bool,
    ) -> Vec<crate::rollengine::InputStat<'a>> {
        let mut stats: Vec<crate::rollengine::InputStat<'a>> = record
            .stats
            .iter()
            .map(|&(idx, value)| crate::rollengine::InputStat {
                stat: vocab.name(idx),
                text: "",
                value: f64::from(value),
            })
            .collect();
        // The game's conversion store draws one value per valid (in, out)
        // type pair, jittered with the record's own percent; the type names
        // live in separate text rows. The corpus model resolves the pairs
        // but not the `conversionPercentage` vs `2` slot, so every
        // conversion is fed as slot 1 (draws and values stay aligned; a
        // slot-2 value lands under `conversionPercentage`).
        for &(in_type, out_type, pct) in &record.conversions {
            stats.push(crate::rollengine::InputStat {
                stat: "conversionPercentage",
                text: "",
                value: f64::from(pct),
            });
            stats.push(crate::rollengine::InputStat {
                stat: "conversionInType",
                text: crate::damage::type_name(in_type),
                value: 0.0,
            });
            stats.push(crate::rollengine::InputStat {
                stat: "conversionOutType",
                text: crate::damage::type_name(out_type),
                value: 0.0,
            });
        }
        if is_base {
            stats.push(crate::rollengine::InputStat {
                stat: "Class",
                text: &record.type_name,
                value: 0.0,
            });
        } else {
            stats.push(crate::rollengine::InputStat {
                stat: "lootRandomizerJitter",
                text: "",
                value: f64::from(record.jitter),
            });
        }
        stats
    }

    fn slot_roll(
        item: &SaveItem,
        base: Option<&Item>,
        prefix: Option<&Item>,
        suffix: Option<&Item>,
        vocab: &StatVocab,
    ) -> Option<SlotRoll> {
        let base = base?;
        let mut contributors: HashMap<String, usize> = HashMap::new();
        let mut count = |record: &Item| {
            for &(idx, _) in &record.stats {
                *contributors.entry(vocab.name(idx).to_string()).or_default() += 1;
            }
        };
        count(base);
        if let Some(p) = prefix {
            count(p);
        }
        if let Some(s) = suffix {
            count(s);
        }
        let base_in = record_inputs(base, vocab, true);
        let prefix_in = prefix.map(|p| record_inputs(p, vocab, false));
        let suffix_in = suffix.map(|s| record_inputs(s, vocab, false));
        let (values, unmodeled) = match crate::rollengine::roll_item(
            &base_in,
            item.seed,
            prefix_in.as_deref(),
            suffix_in.as_deref(),
        ) {
            Ok(v) => (Some(v), None),
            Err(crate::rollengine::Unmodeled(fields)) => (None, Some(fields)),
        };
        Some(SlotRoll {
            values,
            contributors,
            unmodeled,
        })
    }

    let emit = |triples: &mut Vec<CorpusTriple>,
                slot: &str,
                item: &SaveItem,
                record: &Item,
                source: StatSource,
                slot_roll: Option<&SlotRoll>,
                scale_pct: f32| {
        if record.jitter == 0.0 {
            return;
        }
        for &(idx, value) in &record.stats {
            if value == 0.0 {
                continue;
            }
            let stat = input.vocab.name(idx).to_string();
            let (min, max) = RollMode::Nominal.range(value, record.jitter);
            let (nominal, min, max) = if scale_pct > 0.0 && crate::rollengine::field_scales(&stat) {
                let sp = f64::from(scale_pct);
                (
                    crate::rollengine::apply_scale(f64::from(value), sp) as f32,
                    crate::rollengine::apply_scale(f64::from(min), sp) as f32,
                    crate::rollengine::apply_scale(f64::from(max), sp) as f32,
                )
            } else {
                (value, min, max)
            };
            let predicted = slot_roll.and_then(|sr| {
                // The engine's value for a field is the MERGED total over
                // every contributing source; it only describes this
                // per-source triple when the field is contributed by
                // exactly one record.
                (sr.contributors.get(&stat).copied() == Some(1))
                    .then(|| sr.values.as_ref()?.get(&stat).map(|v| *v as f32))
                    .flatten()
            });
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
                nominal,
                min,
                max,
                jitter_pct: record.jitter,
                scale_pct,
                roll: None,
                predicted,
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

        let slot_roll = slot_roll(item, base, prefix, suffix, input.vocab);
        if let Some(fields) = slot_roll.as_ref().and_then(|sr| sr.unmodeled.as_ref()) {
            warnings.push(format!(
                "{slot}: seed roll unmodeled — fields {} not modeled by the roll engine \
                 (rolls left uncomputed)",
                fields.join(", ")
            ));
        }

        // The item's offensive scale: `attributeScalePercent` on the base
        // record plus `lootRandomizerScale` on the prefix and suffix,
        // mirroring the seed engine's resolution (rollengine::roll_item).
        // Scale-eligible stats display scaled; everything else keeps the
        // data bounds.
        let scale_pct = {
            let scale_field = |record: &Item, name: &str| {
                record
                    .stats
                    .iter()
                    .rev()
                    .find(|&&(idx, _)| input.vocab.name(idx) == name)
                    .map(|&(_, v)| v)
                    .unwrap_or(0.0)
            };
            base.map(|r| scale_field(r, "attributeScalePercent"))
                .unwrap_or(0.0)
                + prefix
                    .map(|r| scale_field(r, "lootRandomizerScale"))
                    .unwrap_or(0.0)
                + suffix
                    .map(|r| scale_field(r, "lootRandomizerScale"))
                    .unwrap_or(0.0)
        };

        match base {
            Some(record) => emit(
                &mut triples,
                slot,
                item,
                record,
                StatSource::BaseItem,
                slot_roll.as_ref(),
                scale_pct,
            ),
            None if !item.base_name.is_empty() => warnings.push(format!(
                "{}: base item {} not in the item database",
                slot, item.base_name
            )),
            None => {}
        }
        match prefix {
            Some(record) => emit(
                &mut triples,
                slot,
                item,
                record,
                StatSource::Prefix,
                slot_roll.as_ref(),
                scale_pct,
            ),
            None if !item.prefix_name.is_empty() => warnings.push(format!(
                "{}: prefix {} not in the affix database",
                slot, item.prefix_name
            )),
            None => {}
        }
        match suffix {
            Some(record) => emit(
                &mut triples,
                slot,
                item,
                record,
                StatSource::Suffix,
                slot_roll.as_ref(),
                scale_pct,
            ),
            None if !item.suffix_name.is_empty() => warnings.push(format!(
                "{}: suffix {} not in the affix database",
                slot, item.suffix_name
            )),
            None => {}
        }
        match relic_bonus {
            // The relic bonus is an affix-like record the engine does not
            // roll (no seed is defined for it in the save layout); its
            // triples keep `predicted: None`.
            Some(record) => emit(
                &mut triples,
                slot,
                item,
                record,
                StatSource::RelicBonus,
                None,
                scale_pct,
            ),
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

// ---- the four-question roll analysis ----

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

/// The four-question analysis over observed rolls: uniformity within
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

/// Minimum observations for the four-question analysis (the documented contract:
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
