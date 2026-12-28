//! A build: skills + devotions + gear, and its evaluation.

use std::collections::HashMap;
use std::sync::Arc;

// Debug-flag fast path: `std::env::var` per call is getenv + allocation,
// and a `LazyLock`/`Once`-based variant deadlocked the rayon pool (std
// `Once` in-process semaphore) — a plain thread-local bool is lock-free
// and initialized once per thread.
thread_local! {
    static GDMM_DEBUG: bool = std::env::var("GDMM_DEBUG").is_ok();
}

pub fn dbg_enabled() -> bool {
    GDMM_DEBUG.with(|d| *d)
}

/// Lazily-read debug flag: the per-eval hot path must never call
/// `std::env::var` (getenv + allocation per call).
use gd_model::charsheet::{self, CharConfig, Sheet};
use gd_model::clear::{self as clear_model, ClearMeta, ClearScore};
use gd_model::damage::{self, N_TYPES, TargetProfile};
use gd_model::items::{self, Item, ItemDb, ItemGrant, ItemSkillModifier, SLOTS, Slot};
use gd_model::leech::{LeechApplication, LeechDamageKind, LeechReport};
use gd_model::procs::{self, GrantClass, GrantReport, ProcSkill, ProcTrigger, ResolvedGrant};
use gd_model::skills::{ClassTree, Skill};
use gd_model::vocab::{SparseStat, StatVocab};

// The build specification (the 4 pure-data structs) lives in `build_spec`;
// re-exported so `crate::build::Build` keeps resolving for callers that
// have not been migrated to `gd_model::build_spec::` yet.
pub use gd_model::build_spec::*;

pub struct DpsContext<'a> {
    pub target: &'a TargetProfile,
    pub include_set_bonuses: bool,
}

/// Typed result of folding allocated class skills.
///
/// `combat_stats` contains only target-side effects that are active during a
/// modeled engagement (currently resolved pet debuffs). It must never be
/// passed to character-sheet derivation.
#[derive(Debug, Clone, Default)]
pub struct SkillFold {
    pub points_spent: u32,
    pub combat_stats: Vec<SparseStat>,
}

/// Provenance row of one uptime-weighted timed self-buff
/// (a `Skill_BuffSelfDuration` record with an authored window). The sheet
/// never shows these stats; the combat base carries them at the expected
/// uptime, and this row documents which cadence assumption produced it.
#[derive(Debug, Clone)]
pub struct TimedBuffRow {
    /// The skill record path (tree skill, linked buff record, or grant).
    pub skill: String,
    pub name: String,
    /// Where the record was picked up: "tree skill", "linked buff record",
    /// or "item grant".
    pub source: &'static str,
    pub uptime: f32,
    pub duration_seconds: f32,
    /// The assumed reapplication interval (cooldown + cast animation).
    pub interval_seconds: f32,
    /// The weighted folded fields with their names (`value x uptime`).
    pub stats: Vec<(String, f32)>,
}

/// The aggregate fold over every timed self-buff of a build: authored stat
/// records plus their uptimes, ready for [`Evaluator::apply_timed_buff_fold`].
#[derive(Debug, Clone, Default)]
pub struct TimedBuffFold {
    pub rows: Vec<TimedBuffRow>,
    /// One entry per folded record: its level-resolved authored stats, the
    /// expected uptime, and whether engine-local fields (the record's own
    /// cooldown/mana bookkeeping) are excluded like the corresponding fold
    /// site excludes them.
    terms: Vec<(Vec<SparseStat>, f32, bool)>,
}

impl TimedBuffFold {
    /// Whether any record actually folds.
    pub fn has_stats(&self) -> bool {
        !self.terms.is_empty()
    }
}

/// All stat indices the sheet/DPS pipeline reads, resolved once.
#[derive(Default)]
pub struct StatRefs {
    pub flat: [u16; N_TYPES],
    pub flat_min: [u16; N_TYPES],
    pub flat_max: [u16; N_TYPES],
    pub pct: [u16; N_TYPES],
    pub resists: [u16; N_TYPES],
    pub resists_mod: [u16; N_TYPES],
    pub max_resists: [u16; N_TYPES],
    /// Dense arrays over vocab indices (255 = no mapping). The three
    /// resistance-reduction families are kept separate per Grim Dawn's
    /// stacking rules:
    /// - `rr_pct` — "-X% Resistance": debuffs that stack additively.
    /// - `rr_reduced` — "X% Reduced Target's Resistance": only the strongest
    ///   value applies, multiplicatively.
    /// - `rr_flat` — "X Reduced Target's Resistance": only the strongest
    ///   value applies, last.
    pub rr_pct: Vec<u8>,
    pub rr_reduced: Vec<u8>,
    pub rr_flat: Vec<u8>,
    /// Debuff fields (negative defensive*Resistance): index -> affected types.
    pub rr_debuff: Vec<&'static [u8]>,
    pub dmg_mult: u16,
    pub total_dmg: u16,
    pub crit_dmg: u16,
    pub atk_speed: u16,
    pub total_speed: u16,
    pub cast_speed: u16,
    pub weapon_damage_pct: u16,
    pub weapon_damage_mult: u16,
    pub life_leech_min: u16,
    pub life_leech_max: u16,
    pub life_leech_chance: u16,
    pub two_h_factor: u16,
    pub cooldown: u16,
    pub cooldown_reduction: u16,
    pub cooldown_reduction_modifier: u16,
    /// Maximum stored charges of a cooldown-charge skill
    /// (`cooldownCharges`; u16::MAX when the field is absent).
    pub cooldown_charges: u16,
    pub mana_cost: u16,
    pub mana_cost_reduction: u16,
    pub mana_cost_reduction_modifier: u16,
    pub mana_limit_reserve: u16,
    pub mana_limit_reserve_modifier: u16,
    pub mana_limit_reserve_reduction: u16,
    pub mana_limit_reserve_reduction_modifier: u16,
    pub armor: u16,
    pub armor_mod: u16,
    pub absorption: u16,
    pub all_max: u16,
    /// Flat elemental damage fields (`offensiveElemental` + Min/Max): dealt
    /// as 1/3 fire + 1/3 cold + 1/3 lightning (official rule).
    pub ele_flat: u16,
    pub ele_flat_min: u16,
    pub ele_flat_max: u16,
    /// DoT fields per type: `offensiveSlow{Type}Min/Max` (damage per second),
    /// `offensiveSlow{Type}Modifier` (% DoT damage), `DurationMin` and
    /// `DurationModifier` (the DoT duration and its % extension).
    pub dot_min: [u16; N_TYPES],
    pub dot_max: [u16; N_TYPES],
    pub dot_pct: [u16; N_TYPES],
    pub dot_duration: [u16; N_TYPES],
    pub dot_duration_mod: [u16; N_TYPES],
    /// Retaliation fields per type: `retaliation{Type}Min/Max` (flat
    /// retaliation damage) and `retaliation{Type}Modifier` (% retaliation
    /// damage of the type).
    pub retal_min: [u16; N_TYPES],
    pub retal_max: [u16; N_TYPES],
    pub retal_pct: [u16; N_TYPES],
    /// Retaliation Added To Attack (RATA): the % of the retaliation pools a
    /// skill adds to its hit. Official rule: RATA damage scales with %
    /// retaliation bonuses only, never with regular % damage bonuses.
    pub retal_damage_pct: u16,
    /// `retaliationTotalDamageModifier` / `retaliationDamageMultModifier`:
    /// global % retaliation damage.
    pub retal_total_mod: u16,
    pub retal_mult: u16,
    /// `retaliationGlobalChance`: chance to retaliate on any incoming hit.
    pub retal_global_chance: u16,
    /// Chance-field routing table: chance-field vocab index -> the paired
    /// modifier field and its affected damage types. Built once from the
    /// vocabulary; a data set without chance fields yields an empty map.
    pub chance_routes: HashMap<u16, ChanceRoute>,
    /// Weapon-pool skill chance weight (`skillChanceWeight`), the displayed
    /// % chance of a WPS per basic attack.
    pub wps_chance: u16,
    /// Channeled-skill per-tick interval (`duration`, e.g. AAR's 0.25s) and
    /// the `timeBetweenAttacks` fallback in milliseconds.
    pub tick_duration: u16,
    pub time_between_attacks: u16,
    /// `skillActiveDuration`: the skill's active window (DoT uptime,
    /// shapeshift form duration).
    pub skill_active_duration: u16,
    /// `skillActiveManaCost`: per-second upkeep of an active form/channel.
    pub active_mana_cost: u16,
    /// `onHitActivationChance`: proc chance of on-hit retaliation attacks.
    pub on_hit_chance: u16,
    /// `skillChargeLevel`: charge-building hits before a charged finale.
    pub charge_level: u16,
}

pub struct Evaluator<'a> {
    pub trees: &'a [ClassTree],
    pub items: &'a ItemDb,
    pub vocab: &'a StatVocab,
    /// constellation path -> [star skill paths]
    pub constellations: &'a HashMap<String, Vec<String>>,
    /// star skill path -> level stats
    pub star_stats: &'a HashMap<String, Vec<SparseStat>>,
    /// constellation path -> per-affinity (given, required)
    pub affinity: &'a HashMap<String, [(f32, f32); 5]>,
    /// constellation path -> display name (identifies Crossroads variants)
    pub devotion_names: &'a HashMap<String, String>,
    /// star skill path -> proc metadata ( rotation-aware binding),
    /// parsed by `devotions::build_devotion_db`.
    pub procs: &'a HashMap<String, gd_model::procs::ProcSkill>,
    /// set path -> set record
    pub sets: &'a std::collections::HashMap<String, gd_model::items::SetRecord>,
    /// skill path -> &Skill (built lazily by `build_index`).
    pub skill_index: HashMap<String, usize>,
    /// item record path -> set paths the item belongs to, built once from
    /// the sets' member lists. Keeps `set_piece_counts` at O(equipped slots)
    /// instead of scanning every set per evaluation.
    pub item_sets: HashMap<String, Vec<String>>,
    /// Precomputed stat indices for the damage pipeline.
    pub refs: StatRefs,
    /// Precomputed sheet indices.
    pub sheet_refs: charsheet::SheetRefs,
    /// How item stats are read out of their roll ranges during folding.
    /// Affixes, addons, sets, and skill/attribute stats carry jitter 0 and are
    /// unaffected by the mode.
    pub roll_mode: gd_model::rolls::RollMode,
    /// reconstructed per-slot stat values (vocab index -> exact rolled
    /// value) for imported builds evaluated under `RollMode::Imported`
    /// ([`gd_model::build_spec::imported_slot_rolls`]). A slot present here
    /// folds its base/prefix/suffix sources from these merged values
    /// instead of the nominal per-source fold; empty outside Imported mode.
    /// The map is shared by reference into every cache entry, so a session
    /// must replace it wholesale (never mutate it in place) while the cache
    /// is live.
    pub imported_slot_rolls: Arc<HashMap<gd_model::items::Slot, HashMap<u16, f32>>>,
    /// game-data provenance fingerprint hash of the data this evaluator
    /// was built over (0 = unknown/synthetic data; in-process caches are
    /// per-evaluator, so a constant is sound). Real-data callers set
    /// `crate::hashes::hash_str(0, &store.provenance.fingerprint)`. Mixed
    /// into every cache key: an evaluation can never be served a result
    /// computed over other data or under other evaluator semantics.
    pub data_fingerprint: u64,
    /// Memoized SplitMix64 values of every model path (skills, items,
    /// affixes, addons, devotions): the canonical hashes read these
    /// instead of re-hashing path strings per evaluation.
    pub hash_values: HashMap<String, u64>,
    /// search-side evaluation cache (folded bases, fast-path scores,
    /// damage ledgers). Shared by every rayon worker of a search; the
    /// exhaustive solver constructs a disabled cache.
    pub cache: crate::cache::EvalCache,
    /// per-incumbent gear bonus snapshot: resolved +skill-level sources,
    /// rebuilt only when the gear source paths change between candidates.
    pub bonus_cache: crate::gearbonus::BonusCache,
}

/// Charge-skill per-use energy: the engine normalizes cooldown-charge
/// skills' tooltip cost to base skill cost / base skill cooldown at profile
/// load. The charge classification is data-driven (see
/// `Skill::is_charge_skill`).
pub fn charge_skill_cost(base_skill_cost: f32, base_cooldown: f32) -> f32 {
    base_skill_cost / base_cooldown.max(0.001)
}

/// The routing rule of one chance field: a non-zero
/// `offensive{Type}ModifierChance` entry routes its paired modifier into the
/// typed additive damage-percent pool with expected-value weighting.
#[derive(Debug, Clone)]
pub struct ChanceRoute {
    /// The paired `offensive{Type}Modifier` vocab index.
    pub modifier: u16,
    /// Affected damage types. The elemental chance field carries all three
    /// of fire/cold/lightning (the same fold rule as the bare elemental
    /// percent).
    pub types: Vec<u8>,
}

/// The routing plan [`Evaluator::bonus_routing`] derives for one stat
/// slice: which entries are chance-gated (and into which damage types,
/// with what authored chance) and which are chance machinery to skip when
/// scanning the Modifier stream.
#[derive(Debug, Default)]
pub(crate) struct BonusRouting {
    /// `(modifier vocab index, affected damage types, authored chance)`
    /// per gated modifier present in the slice. The chance is the gating
    /// slice's own `{field}ModifierChance` value (>0 here).
    pub routed: Vec<(u16, Vec<u8>, f32)>,
    /// Chance-field indices present in the slice.
    pub machinery: Vec<u16>,
}

impl BonusRouting {
    pub(crate) fn is_empty(&self) -> bool {
        self.routed.is_empty() && self.machinery.is_empty()
    }

    /// The affected types of a chance-gated modifier entry.
    pub(crate) fn target(&self, idx: u16) -> Option<&[u8]> {
        self.routed
            .iter()
            .find(|(m, _, _)| *m == idx)
            .map(|(_, types, _)| types.as_slice())
    }

    /// The expected-value weight of a chance-gated modifier entry: the
    /// engine's display accumulators scale every gated entry by
    /// chance/100 (`CombatDisplayAccumulator::GetChanceMultiplier`),
    /// while chances at or past 100 count as ungated
    /// (full value). Entries outside the plan weigh 1.0 (never called that
    /// way — callers pair it with [`Self::target`]).
    pub(crate) fn ev_factor(&self, idx: u16) -> f32 {
        match self.routed.iter().find(|(m, _, _)| *m == idx) {
            Some((_, _, chance)) if *chance < 100.0 => chance / 100.0,
            _ => 1.0,
        }
    }

    /// Whether one stat entry of this slice belongs to the Modifier
    /// stream: a chance-gated modifier value or the chance machinery itself.
    /// Stream
    /// entries never fold into the character pools — the engine's char
    /// accumulator only carries always-on stats, which is why the game
    /// sheet excludes Reckless Tempest's star while sibling stars fold.
    pub(crate) fn is_stream_entry(&self, idx: u16) -> bool {
        self.machinery.contains(&idx) || self.target(idx).is_some()
    }
}

/// Expected-value contribution of chance-gated modifiers, per damage type.
/// Deterministic evaluator and search paths use this one accumulator. Live
/// combat can retain Bernoulli-full variance in a future roll path, but no
/// such roll is modeled by the evaluator.
#[derive(Debug, Default)]
pub(crate) struct StreamBonus {
    pub bonus: [f32; N_TYPES],
}

impl<'a> Evaluator<'a> {
    /// The stat source for a slot's own record: under `RollMode::Imported`
    /// the reconstructed merged values (exact in-game rolls), otherwise
    /// the record's nominal stats. The pipeline reads the weapon pool
    /// through this so the global-flat subtraction mirrors the fold.
    fn slot_flat_stats<'b>(
        &'b self,
        slot: Slot,
        item: &'b Item,
    ) -> std::borrow::Cow<'b, [SparseStat]> {
        if self.roll_mode == gd_model::rolls::RollMode::Imported
            && let Some(map) = self.imported_slot_rolls.get(&slot)
        {
            let mut stats: Vec<SparseStat> = map.iter().map(|(&i, &v)| (i, v)).collect();
            stats.sort_unstable_by_key(|&(i, _)| i);
            std::borrow::Cow::Owned(stats)
        } else {
            std::borrow::Cow::Borrowed(&item.stats)
        }
    }

    /// Read imported values for the current build when the build carries
    /// per-slot seeds. This keeps changed improve candidates from reusing the
    /// baseline's rolled values for a different item or affix.
    fn slot_flat_stats_for_build<'b>(
        &'b self,
        slot: Slot,
        item: &'b Item,
        build: &Build,
    ) -> std::borrow::Cow<'b, [SparseStat]> {
        if self.roll_mode == gd_model::rolls::RollMode::Imported && !build.rolls.is_empty() {
            if let Some(maps) = self.cache.rolls_get_or(
                &build.gear.items,
                &build.gear.prefix,
                &build.gear.suffix,
                &build.rolls,
                || {
                    gd_model::build_spec::imported_slot_rolls(self.items, self.vocab, build)
                        .ok()
                        .map(Arc::new)
                },
            ) && let Some(map) = maps.get(&slot)
            {
                let mut stats: Vec<SparseStat> = map.iter().map(|(&i, &v)| (i, v)).collect();
                stats.sort_unstable_by_key(|&(i, _)| i);
                return std::borrow::Cow::Owned(stats);
            }
            return std::borrow::Cow::Borrowed(&item.stats);
        }
        self.slot_flat_stats(slot, item)
    }

    /// Accumulate the fixed/min-only flat contributions of one source into
    /// `min_only`: a value at a flat-min (or elemental-min) vocab index whose
    /// source carries NO corresponding max entry is a FIXED value in the
    /// engine (min = max). The fold writes it into the pooled min side only;
    /// the parallel pool records it so the DPS pipeline can add it back into
    /// the pooled max side — the pooled result then equals the source-aware
    /// ledger exactly. `roll` carries the slot's roll-mode terms when the
    /// source rolls (the pool tracks the same value written into `base`).
    #[allow(clippy::needless_range_loop)]
    fn accumulate_min_only(
        &self,
        min_only: &mut [f32],
        stats: &[SparseStat],
        roll: Option<(f32, Option<&HashMap<u16, f32>>)>,
    ) {
        if min_only.is_empty() {
            return;
        }
        let r = &self.refs;
        let apply = |i: u16, v: f32| match roll {
            Some((jitter, imported)) => {
                self.roll_mode
                    .apply(v, jitter, imported.and_then(|m| m.get(&i)).copied())
            }
            None => v,
        };
        for t in 0..N_TYPES {
            let mn = r.flat_min[t];
            if mn == u16::MAX {
                continue;
            }
            let mx = r.flat_max[t];
            let mn_sum: f32 = stats
                .iter()
                .filter(|(i, _)| *i == mn)
                .map(|(_, v)| *v)
                .sum();
            let mx_sum: f32 = if mx == u16::MAX {
                0.0
            } else {
                stats
                    .iter()
                    .filter(|(i, _)| *i == mx)
                    .map(|(_, v)| *v)
                    .sum()
            };
            // VALUE-based fixed detection (matches the ledger's per-source
            // rule `mx > 0 ? mx: mn`): a source whose max sum is absent or
            // non-positive is FIXED (min = max). Records authored with
            // `offensive{Type}Max = [0]` (Ulzuin's Presence) count here.
            if mn_sum != 0.0 && mx_sum <= 0.0 {
                min_only[mn as usize] += apply(mn, mn_sum);
            }
        }
        if r.ele_flat_min != u16::MAX {
            let mn_sum: f32 = stats
                .iter()
                .filter(|(i, _)| *i == r.ele_flat_min)
                .map(|(_, v)| *v)
                .sum();
            let mx_sum: f32 = if r.ele_flat_max == u16::MAX {
                0.0
            } else {
                stats
                    .iter()
                    .filter(|(i, _)| *i == r.ele_flat_max)
                    .map(|(_, v)| *v)
                    .sum()
            };
            if mn_sum != 0.0 && mx_sum <= 0.0 {
                min_only[r.ele_flat_min as usize] += apply(r.ele_flat_min, mn_sum);
            }
        }
    }

    /// Fold stats attached to one equipped slot. `defensiveBonusProtection`
    /// is local armor and therefore uses the same region weighting as the
    /// base armor piece (belt applies to every region); all other stats retain
    /// their ordinary global semantics. `jitter` is the stat source's
    /// `lootRandomizerJitter` percent; the evaluator's roll mode maps each
    /// value into the source's roll range. `imported` carries the
    /// reconstructed exact values for the folded source when present.
    /// `min_only` receives the source's fixed/min-only flat contributions
    /// (pass an empty slice to skip tracking).
    pub fn fold_slot_stats(
        &self,
        base: &mut [f32],
        min_only: &mut [f32],
        stats: &[SparseStat],
        slot: Slot,
        jitter: f32,
        imported: Option<&HashMap<u16, f32>>,
    ) {
        let bonus_armor = self.vocab.get("defensiveBonusProtection");
        let armor = self.vocab.get("defensiveProtection");
        let dbg = crate::build::dbg_enabled();
        let routing = self.bonus_routing(stats);
        let spd_names = [
            "characterRunSpeedModifier",
            "characterTotalSpeedModifier",
            "characterAttackSpeedModifier",
            "characterSpellCastSpeedModifier",
        ];
        for &(idx, value) in stats {
            if routing.is_stream_entry(idx) {
                continue;
            }
            let value =
                self.roll_mode
                    .apply(value, jitter, imported.and_then(|m| m.get(&idx)).copied());
            if dbg && value.abs() > 0.0 && spd_names.contains(&self.vocab.name(idx)) {
                println!(
                    "DEBUG spd write slot {:?} {} += {}",
                    slot,
                    self.vocab.name(idx),
                    value
                );
            }
            if dbg && value.abs() > 0.0 {
                let n = self.vocab.name(idx);
                if n == "offensiveLightningModifier"
                    || n == "offensiveFireModifier"
                    || n == "offensiveDamageModifier"
                    || n == "offensiveDamageMultModifier"
                    || n == "offensiveTotalDamageModifier"
                {
                    println!("DEBUG pct slot {:?} {} += {}", slot, n, value);
                }
            }
            if Some(idx) == bonus_armor {
                if let (Some(armor_idx), Some(weight)) = (armor, items::armor_slot_weight(slot)) {
                    base[armor_idx as usize] += value * weight;
                }
            } else {
                base[idx as usize] += value;
            }
        }
        if !min_only.is_empty() {
            self.accumulate_min_only(min_only, stats, Some((jitter, imported)));
        }
    }

    /// Build the skill path index + stat references (call once after
    /// construction).
    pub fn build_index(&mut self) {
        let mut map = HashMap::new();
        for (ti, t) in self.trees.iter().enumerate() {
            for (si, s) in t.skills.iter().enumerate() {
                map.insert(s.path.clone(), ti * 10_000 + si);
            }
        }
        self.skill_index = map;
        let mut item_sets: HashMap<String, Vec<String>> = HashMap::new();
        for (set_path, rec) in self.sets.iter() {
            for member in &rec.members {
                item_sets
                    .entry(member.clone())
                    .or_default()
                    .push(set_path.clone());
            }
        }
        self.item_sets = item_sets;
        // Memoize the canonical path values over every path a build can
        // reference, so the search hot path never re-hashes strings.
        let mut values: HashMap<String, u64> = HashMap::new();
        let mut put = |path: &str| {
            values
                .entry(path.to_string())
                .or_insert_with(|| crate::hashes::path_value(path));
        };
        for t in self.trees {
            put(&t.mastery.path);
            for s in &t.skills {
                put(&s.path);
                for m in &s.modifiers {
                    put(m);
                }
                for (_, link) in &s.links {
                    put(link);
                }
                if let Some(p) = &s.sub_skill {
                    put(p);
                }
                if let Some(p) = &s.granted_attack {
                    put(p);
                }
            }
        }
        for item in self
            .items
            .items
            .iter()
            .chain(self.items.prefixes.iter())
            .chain(self.items.suffixes.iter())
            .chain(self.items.augments.iter())
            .chain(self.items.components.iter())
            .chain(self.items.relic_bonuses.iter())
        {
            put(&item.path);
        }
        for c in self.constellations.keys() {
            put(c);
        }
        for star in self.star_stats.keys() {
            put(star);
        }
        self.hash_values = values;
        let i = |name: &str| self.vocab.get(name).unwrap_or(u16::MAX);
        let mut refs = StatRefs {
            flat: [0; N_TYPES],
            flat_min: [0; N_TYPES],
            flat_max: [0; N_TYPES],
            pct: [0; N_TYPES],
            resists: [0; N_TYPES],
            resists_mod: [0; N_TYPES],
            max_resists: [0; N_TYPES],
            chance_routes: HashMap::new(),
            rr_pct: Vec::new(),
            rr_reduced: Vec::new(),
            rr_flat: Vec::new(),
            rr_debuff: Vec::new(),
            dmg_mult: i("offensiveDamageMultModifier"),
            total_dmg: i("offensiveTotalDamageModifier"),
            crit_dmg: i("offensiveCritDamageModifier"),
            atk_speed: i("characterAttackSpeedModifier"),
            total_speed: i("characterTotalSpeedModifier"),
            cast_speed: i("characterSpellCastSpeedModifier"),
            weapon_damage_pct: i("weaponDamagePct"),
            weapon_damage_mult: i("weaponDamageMultiplier"),
            life_leech_min: i("offensiveLifeLeechMin"),
            life_leech_max: i("offensiveLifeLeechMax"),
            life_leech_chance: i("offensiveLifeLeechChance"),
            two_h_factor: i("2hWeaponDamageFactor"),
            cooldown: i("skillCooldownTime"),
            cooldown_reduction: i("skillCooldownReduction"),
            cooldown_reduction_modifier: i("skillCooldownReductionModifier"),
            cooldown_charges: i("cooldownCharges"),
            mana_cost: i("skillManaCost"),
            mana_cost_reduction: i("skillManaCostReduction"),
            mana_cost_reduction_modifier: i("skillManaCostReductionModifier"),
            mana_limit_reserve: i("characterManaLimitReserve"),
            mana_limit_reserve_modifier: i("characterManaLimitReserveModifier"),
            mana_limit_reserve_reduction: i("characterManaLimitReserveReduction"),
            mana_limit_reserve_reduction_modifier: i("characterManaLimitReserveReductionModifier"),
            armor: i("defensiveProtection"),
            armor_mod: i("defensiveProtectionModifier"),
            absorption: i("defensiveAbsorption"),
            all_max: i("defensiveAllMaxResist"),
            ele_flat: i("offensiveElemental"),
            ele_flat_min: i("offensiveElementalMin"),
            ele_flat_max: i("offensiveElementalMax"),
            dot_min: [0; N_TYPES],
            dot_max: [0; N_TYPES],
            dot_pct: [0; N_TYPES],
            dot_duration: [0; N_TYPES],
            dot_duration_mod: [0; N_TYPES],
            retal_min: [0; N_TYPES],
            retal_max: [0; N_TYPES],
            retal_pct: [0; N_TYPES],
            retal_damage_pct: i("retaliationDamagePct"),
            retal_total_mod: i("retaliationTotalDamageModifier"),
            retal_mult: i("retaliationDamageMultModifier"),
            retal_global_chance: i("retaliationGlobalChance"),
            wps_chance: i("skillChanceWeight"),
            tick_duration: i("duration"),
            time_between_attacks: i("timeBetweenAttacks"),
            skill_active_duration: i("skillActiveDuration"),
            active_mana_cost: i("skillActiveManaCost"),
            on_hit_chance: i("onHitActivationChance"),
            charge_level: i("skillChargeLevel"),
        };
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            refs.flat[t] = i(&format!("offensive{tn}"));
            refs.flat_min[t] = i(&format!("offensive{tn}Min"));
            refs.flat_max[t] = i(&format!("offensive{tn}Max"));
            refs.pct[t] = i(&format!("offensive{tn}Modifier"));
            refs.resists[t] = i(&format!("defensive{tn}"));
            refs.resists_mod[t] = i(&format!("defensive{tn}Modifier"));
            refs.max_resists[t] = i(&format!("defensive{tn}MaxResist"));
            refs.dot_min[t] = i(&format!("offensiveSlow{tn}Min"));
            refs.dot_max[t] = i(&format!("offensiveSlow{tn}Max"));
            refs.dot_pct[t] = i(&format!("offensiveSlow{tn}Modifier"));
            refs.dot_duration[t] = i(&format!("offensiveSlow{tn}DurationMin"));
            refs.dot_duration_mod[t] = i(&format!("offensiveSlow{tn}DurationModifier"));
            refs.retal_min[t] = i(&format!("retaliation{tn}Min"));
            refs.retal_max[t] = i(&format!("retaliation{tn}Max"));
            refs.retal_pct[t] = i(&format!("retaliation{tn}Modifier"));
        }
        // Map every `offensive{Type}ModifierChance`
        // field (plus the elemental variant) onto its paired modifier and
        // the synthetic bonus slots. Folders consult this table to route
        // chance-gated percent modifiers out of the character pool.
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            if let Some(chance) = self.vocab.get(&format!("offensive{tn}ModifierChance")) {
                refs.chance_routes.insert(
                    chance,
                    ChanceRoute {
                        modifier: refs.pct[t],
                        types: vec![t as u8],
                    },
                );
            }
        }
        if let Some(ele_chance) = self.vocab.get("offensiveElementalModifierChance")
            && let Some(ele_pct) = self.vocab.get("offensiveElementalModifier")
        {
            refs.chance_routes.insert(
                ele_chance,
                ChanceRoute {
                    modifier: ele_pct,
                    types: vec![damage::FIRE, damage::COLD, damage::LIGHTNING],
                },
            );
        }
        // Global damage modifiers use the same additive routing as typed
        // modifiers. `offensiveTotalDamageModifierChance` is the only
        // global variant present in the supported data vocabulary.
        if let Some(chance) = self.vocab.get("offensiveTotalDamageModifierChance")
            && refs.total_dmg != u16::MAX
        {
            refs.chance_routes.insert(
                chance,
                ChanceRoute {
                    modifier: refs.total_dmg,
                    types: (0..N_TYPES as u8).collect(),
                },
            );
        }
        // RR stat names map to damage types, split across Grim Dawn's three
        // resistance-reduction families:
        // - `offensive{Type}ReductionPercent` ("-X% Resistance", stacks) plus
        //   Elemental/Physical/Total variants.
        // - `offensive{Type}ResistanceReductionPercent` ("X% Reduced Target's
        //   Resistance", strongest only) plus Elemental/Physical/Total.
        // - `offensive{Type}ResistanceReductionAbsolute` ("X Reduced Target's
        //   Resistance", strongest only, applied last).
        refs.rr_pct.resize(self.vocab.len(), 255);
        refs.rr_reduced.resize(self.vocab.len(), 255);
        refs.rr_flat.resize(self.vocab.len(), 255);
        refs.rr_debuff.resize(self.vocab.len(), &[]);
        let all: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let elemental: &[u8] = &[damage::FIRE, damage::COLD, damage::LIGHTNING];
        let physical: &[u8] = &[damage::PHYS];
        // Grouped "X% Reduced"/"X Reduced" variants by affected type mask.
        for (suff, map) in [
            ("ResistanceReductionPercent", &mut refs.rr_reduced),
            ("ResistanceReductionAbsolute", &mut refs.rr_flat),
        ] {
            for t in 0..N_TYPES {
                let tn = damage::field_name(t as u8);
                if let Some(idx) = self.vocab.get(&format!("offensive{tn}{suff}")) {
                    map[idx as usize] = t as u8;
                }
            }
            for (base, types) in [
                ("offensiveElemental", elemental),
                ("offensivePhysical", physical),
                ("offensiveTotalResistance", all),
                ("offensiveTotal", all),
            ] {
                if let Some(idx) = self.vocab.get(&format!("{base}{suff}")) {
                    for &t in types {
                        map[idx as usize] = t;
                    }
                }
            }
        }
        // "-X% Resistance" (stacks additively), per-type and grouped.
        for t in 0..N_TYPES {
            let tn = damage::field_name(t as u8);
            if let Some(idx) = self.vocab.get(&format!("offensive{tn}ReductionPercent")) {
                refs.rr_pct[idx as usize] = t as u8;
            }
        }
        for (base, types) in [
            ("offensiveElementalReductionPercent", elemental),
            ("offensivePhysicalReductionPercent", physical),
            ("offensiveTotalResistanceReductionPercent", all),
            ("offensiveTotalReductionPercent", all),
        ] {
            if let Some(idx) = self.vocab.get(base) {
                for &t in types {
                    refs.rr_pct[idx as usize] = t;
                }
            }
        }
        // Enemy resist debuffs stored as NEGATIVE defensive resist fields on
        // skill debuff records (e.g. Thermite Mines' pet debuff). Negative
        // values are consumed as % RR for the affected types.
        if let Some(idx) = self.vocab.get("__petRrElemental") {
            refs.rr_debuff[idx as usize] = &[2, 3, 4]; // fire, cold, lightning
        }
        if let Some(idx) = self.vocab.get("__petRrAll") {
            refs.rr_debuff[idx as usize] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        }
        // The per-type proc-debuff slots the
        // uptime-weighted fold translates enemy `-X% defensive{Type}` values
        // onto (same consumption rule: negative value -> stack RR).
        const SINGLE_TYPE: [&[u8]; N_TYPES] =
            [&[0], &[1], &[2], &[3], &[4], &[5], &[6], &[7], &[8], &[9]];
        for (t, slice) in SINGLE_TYPE.iter().enumerate() {
            if let Some(idx) = self.vocab.get(gd_model::procs::PROC_RR_FIELDS[t]) {
                refs.rr_debuff[idx as usize] = slice;
            }
        }
        self.refs = refs;
        self.sheet_refs = charsheet::sheet_refs(self.vocab);
    }

    /// Canonical whole-build signature (see [`crate::hashes`]); the value
    /// table memoizes the path hashes so the search hot path pays only map
    /// lookups.
    pub fn build_signature(&self, build: &Build) -> crate::hashes::BuildSig {
        crate::hashes::build_signature_with(Some(&self.hash_values), build)
    }

    /// Canonical whole-build hash: `mix(signature(build))`.
    pub fn build_hash(&self, build: &Build) -> u64 {
        let sig = self.build_signature(build);
        crate::hashes::mix_components(&sig.components)
    }

    /// The canonical signature and hash in one pass (the cache key needs
    /// both).
    pub fn build_sig_and_hash(&self, build: &Build) -> (crate::hashes::BuildSig, u64) {
        let sig = self.build_signature(build);
        let h = crate::hashes::mix_components(&sig.components);
        (sig, h)
    }

    /// The canonical hash of a main-skill path (0 = no main skill).
    pub fn main_skill_hash(&self, main_skill: Option<&str>) -> u64 {
        main_skill
            .map(|p| crate::hashes::path_value_with(Some(&self.hash_values), p))
            .unwrap_or(0)
    }

    /// The canonical hash of a character config (the fold cache keys on it
    /// because `evaluate_targets` reads the caller-supplied config).
    pub fn cfg_hash(&self, cfg: &charsheet::CharConfig) -> u64 {
        let mut h = 0u64;
        for &v in [
            cfg.level as f32,
            cfg.physique,
            cfg.cunning,
            cfg.spirit,
            cfg.mastery[0],
            cfg.mastery[1],
        ]
        .iter()
        {
            h = crate::hashes::combine(h, v.to_bits() as u64);
        }
        h
    }

    /// The evaluation identity of this evaluator's current state: the roll
    /// mode, the actual imported rolls, and the game-data fingerprint.
    /// Every cache key mixes it in and every cache hit verifies it exactly,
    /// so a session that switches roll mode or imported rolls (or, in a
    /// future persistent cache, faces other data) never serves stale
    /// results.
    pub fn eval_identity(&self) -> crate::cache::EvalIdentity {
        crate::cache::EvalIdentity {
            roll_mode: self.roll_mode,
            imported_rolls: self.imported_slot_rolls.clone(),
            data_fingerprint: self.data_fingerprint,
        }
    }
}

impl<'a> Evaluator<'a> {
    pub fn try_tree(&self, class: u8) -> Option<&'a ClassTree> {
        self.trees.iter().find(|t| t.id == class)
    }

    pub fn tree(&self, class: u8) -> &'a ClassTree {
        self.try_tree(class).expect("class tree")
    }

    /// Per-level stats of a skill at the given total level.
    pub fn skill_at(&self, skill: &'a Skill, level: u8) -> &'a [SparseStat] {
        let lvl = (level as usize)
            .saturating_sub(1)
            .min(skill.level_stats.len() - 1);
        &skill.level_stats[lvl]
    }

    /// Resolve the same effective level used by the main-skill evaluator for
    /// a tree skill, item grant, or shapeshift-provided attack.
    pub fn effective_skill_level(&self, build: &Build, skill_path: &str) -> Option<u8> {
        let skill = self.find_action_skill(skill_path)?;
        let prepared = self.prepare_gear_bonuses(build);
        Some(self.effective_skill_level_prepared(&prepared, skill))
    }

    /// Resolve a selected main action from its mastery or the canonical
    /// item-grant registry or loaded native default action. Other linked-
    /// skill lookups remain tree-only.
    pub fn find_action_skill(&self, path: &str) -> Option<&'a Skill> {
        if path == gd_model::items::NATIVE_DEFAULT_ATTACK_PATH {
            return self
                .items
                .native_default_attack
                .as_ref()
                .filter(|skill| skill.path == path);
        }
        self.find_skill(path)
            .or_else(|| self.items.grants.skill(path))
    }

    /// Admit one configured main action using the same typed role, level, and
    /// equipped-grant resolution used by evaluation. With no build, this is
    /// a structural check for constructors that start from an empty seed;
    /// candidate evaluation passes a build to require its actual equipment.
    pub fn main_action_role(
        &self,
        build: Option<&Build>,
        classes: [u8; 2],
        path: &str,
        require_equipment: bool,
    ) -> Result<gd_model::skills::MainActionRole, String> {
        use gd_model::skills::MainActionRole;
        let native_default = self.items.native_default_attack.as_ref().filter(|skill| {
            skill.path == path
                && skill.path == gd_model::items::NATIVE_DEFAULT_ATTACK_PATH
                && skill.type_name == gd_model::items::NATIVE_DEFAULT_ATTACK_TYPE
        });
        if path == gd_model::items::NATIVE_DEFAULT_ATTACK_PATH && native_default.is_none() {
            return Err(format!(
                "native default weapon action {path:?} is unavailable: loaded Store record must match the canonical path and template"
            ));
        }
        let tree_skill = self
            .trees
            .iter()
            .filter(|tree| classes.contains(&tree.id))
            .flat_map(|tree| &tree.skills)
            .find(|skill| skill.path == path);
        let grant_skill = self.items.grants.skill(path);
        let Some(skill) = native_default.or(tree_skill).or(grant_skill) else {
            return Err(format!(
                "main action {path:?} is not in either selected mastery, an item grant, or the native default action"
            ));
        };
        let role = if let Some(build) = build {
            let rank = self.effective_skill_level(build, path).unwrap_or(0);
            gd_model::skills::main_action_role(skill, self.vocab, rank)
        } else {
            let max_rank = skill.ultimate.max(skill.max_level).max(1);
            (1..=max_rank)
                .map(|rank| gd_model::skills::main_action_role(skill, self.vocab, rank))
                .find(|role| !matches!(role, MainActionRole::NonAnchor(_)))
                .unwrap_or_else(|| gd_model::skills::main_action_role(skill, self.vocab, max_rank))
        };
        if let (Some(build), Some(_)) = (build, tree_skill)
            && build.skills.points.get(path).copied().unwrap_or(0) == 0
            && native_default.is_none()
        {
            let item_grant = self.resolved_grants(build).iter().any(|grant| {
                grant.skill == path && grant.class == gd_model::procs::GrantClass::Pressable
            });
            let form_grant = self
                .trees
                .iter()
                .filter(|tree| build.classes.contains(&tree.id))
                .flat_map(|tree| &tree.skills)
                .any(|form| {
                    form.grants_form_attack(path)
                        && build.skills.points.get(&form.path).copied().unwrap_or(0) > 0
                });
            if !item_grant && !form_grant {
                return Err(format!(
                    "main action {path:?} has no effective rank: invest in it or provide an equipped grant or allocated form"
                ));
            }
        }
        if tree_skill.is_none() && native_default.is_none() {
            if gd_model::procs::grant_class(skill) != gd_model::procs::GrantClass::Pressable {
                return Err(format!(
                    "main action {path:?} is not a player-castable active grant"
                ));
            }
            if require_equipment
                && !build.is_some_and(|build| {
                    self.resolved_grants(build).iter().any(|grant| {
                        grant.skill == path && grant.class == gd_model::procs::GrantClass::Pressable
                    })
                })
            {
                return Err(format!(
                    "main action {path:?} is not an active skill granted by equipped gear"
                ));
            }
        }
        if let MainActionRole::NonAnchor(reason) = role {
            return Err(format!("{}: {path}", reason.message()));
        }
        if role == MainActionRole::DefaultWeaponStream && require_equipment {
            let equipped_weapon = build
                .and_then(|build| build.gear.items.get(&Slot::MainHand))
                .and_then(|path| self.items.by_path.get(path))
                .and_then(|&id| self.items.items.get(id as usize))
                .is_some_and(|item| {
                    gd_model::items::item_fills_slot(item, Slot::MainHand)
                        && (gd_model::items::one_hand_weapon_kind(item).is_some() || item.two_hand)
                });
            if !equipped_weapon {
                return Err(format!(
                    "main action {path:?} requires an equipped compatible main-hand weapon"
                ));
            }
        }
        Ok(role)
    }

    pub(crate) fn effective_skill_level_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, 'a>,
        skill: &Skill,
    ) -> u8 {
        let build = prepared.build();
        let level = (build.skills.points.get(&skill.path).copied().unwrap_or(0)
            + prepared.skill_bonus(&skill.path))
        .min(skill.ultimate)
        .max(1);
        let level = if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0
            && !self.skill_index.contains_key(&skill.path)
        {
            self.resolved_grants(build)
                .iter()
                .find(|grant| grant.skill == skill.path)
                .map(|grant| {
                    (grant.level + prepared.skill_bonus(&skill.path))
                        .min(skill.ultimate.max(skill.max_level).max(1))
                        .max(1)
                })
                .unwrap_or(level)
        } else {
            level
        };
        if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0 {
            self.trees
                .iter()
                .flat_map(|tree| &tree.skills)
                .find(|shape| {
                    shape.grants_form_attack(&skill.path)
                        && build.skills.points.get(&shape.path).copied().unwrap_or(0) > 0
                })
                .map(|shape| {
                    (build.skills.points.get(&shape.path).copied().unwrap_or(0)
                        + prepared.skill_bonus(&shape.path))
                    .min(shape.ultimate)
                    .max(1)
                })
                .unwrap_or(level)
        } else {
            level
        }
    }

    pub(crate) fn max_charge_scale(&self, skill: &Skill, level: u8) -> Option<f32> {
        if skill.type_name != "Skill_WeaponPool_ChargedScaling" {
            return None;
        }
        let field = self.vocab.get(gd_model::skills::MAX_CHARGE_SCALE)?;
        self.skill_at(skill, level)
            .iter()
            .find_map(|&(i, value)| (i == field && value > 0.0).then_some(value))
    }

    /// Resolve the authored combo-charge cap for one skill and its allocated
    /// tree modifiers at an effective level.
    pub fn combo_generator_cap(&self, build: &Build, skill: &Skill, level: u8) -> u32 {
        let prepared = self.prepare_gear_bonuses(build);
        self.combo_generator_cap_prepared(&prepared, skill, level)
    }

    pub(crate) fn combo_generator_cap_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        skill: &Skill,
        level: u8,
    ) -> u32 {
        let build = prepared.build();
        let Some(index) = self.vocab.get("skillComboChargeLevel") else {
            return 0;
        };
        let value_at = |source: &Skill, source_level: u8| {
            self.skill_at(source, source_level)
                .iter()
                .filter(|(stat, _)| *stat == index)
                .map(|(_, value)| *value)
                .sum::<f32>()
        };
        let own = value_at(skill, level);
        let modifiers = skill
            .modifiers
            .iter()
            .filter_map(|path| {
                let points = build.skills.points.get(path).copied().unwrap_or(0);
                (points > 0).then(|| {
                    let modifier = self.find_skill(path)?;
                    let level = (points + prepared.skill_bonus(path))
                        .min(modifier.ultimate)
                        .max(1);
                    Some(value_at(modifier, level))
                })
            })
            .flatten()
            .sum::<f32>();
        (own + modifiers).round().max(0.0) as u32
    }

    pub fn leech_rate_from_stats(&self, stats: &[SparseStat], jitter: f32) -> (f32, f32) {
        let sum = |idx: u16| {
            if idx == u16::MAX {
                return 0.0;
            }
            stats
                .iter()
                .filter(|(i, _)| *i == idx)
                .map(|(_, v)| self.roll_mode.apply(*v, jitter, None))
                .sum::<f32>()
        };
        let min = sum(self.refs.life_leech_min);
        let max = sum(self.refs.life_leech_max);
        let pct = if min != 0.0 && max != 0.0 {
            0.5 * (min + max)
        } else {
            min + max
        };
        let chance = sum(self.refs.life_leech_chance);
        (pct.max(0.0), if chance > 0.0 { chance } else { 100.0 })
    }

    fn push_leech_source(
        &self,
        sources: &mut Vec<LeechRateSource>,
        source: String,
        stats: &[SparseStat],
    ) {
        let (pct, chance_pct) = self.leech_rate_from_stats(stats, 0.0);
        if pct > 0.0 {
            sources.push(LeechRateSource {
                source,
                pct,
                chance_pct,
            });
        }
    }

    /// Effective global equipment/passive ADCTH percent. Production records
    /// author fixed values in `offensiveLifeLeechMin`; `Max` is absent (the
    /// only nonzero Max in the installed FoA data is a sandbox test record).
    /// Chance-gated sources retain their source pairing: their authored rate
    /// is removed from the folded aggregate and re-added as its expectation.
    pub fn global_life_leech_pct(&self, base: &[f32], build: &Build) -> f32 {
        let prepared = self.prepare_gear_bonuses(build);
        self.global_life_leech_pct_prepared(&prepared, base)
    }

    pub(crate) fn global_life_leech_pct_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
    ) -> f32 {
        let build = prepared.build();
        let at = |idx: u16| {
            if idx == u16::MAX {
                0.0
            } else {
                base[idx as usize]
            }
        };
        let min = at(self.refs.life_leech_min);
        let max = at(self.refs.life_leech_max);
        let mut effective = if min != 0.0 && max != 0.0 {
            0.5 * (min + max)
        } else {
            min + max
        };
        if at(self.refs.life_leech_chance) <= 0.0 {
            return effective.max(0.0);
        }

        let mut correct = |stats: &[SparseStat], jitter: f32| {
            let (pct, chance) = self.leech_rate_from_stats(stats, jitter);
            if pct > 0.0 && chance < 100.0 {
                effective += pct * (chance / 100.0 - 1.0);
            }
        };
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                correct(&item.stats, item.jitter);
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    correct(&affix.stats, affix.jitter);
                }
            }
            if let Some(path) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(path)
            {
                correct(&affix.stats, 0.0);
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(augment) = self.find_augment(path)
            {
                correct(&augment.stats, 0.0);
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(component) = self.find_component(path)
            {
                correct(&component.stats, 0.0);
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path)
        {
            correct(&bonus.stats, bonus.jitter);
        }
        for (set_path, count) in self.set_piece_counts(build) {
            if let Some(stats) = self
                .sets
                .get(set_path)
                .and_then(|set| set.stats.get((count as usize).saturating_sub(1)))
            {
                correct(stats, 0.0);
            }
        }
        for (ci, class) in build.classes.iter().enumerate() {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            let mastery = build.mastery[ci];
            if mastery > 0 {
                let idx = (mastery as usize)
                    .saturating_sub(1)
                    .min(tree.mastery.level_stats.len() - 1);
                correct(&tree.mastery.level_stats[idx], 0.0);
            }
            for skill in &tree.skills {
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 || !Self::is_permanent_sheet_skill(skill) {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
                correct(self.skill_at(skill, level), 0.0);
                for (field, target) in &skill.links {
                    if field == "buffSkillName"
                        && let Some(buff) = self.find_skill(target)
                    {
                        let buff_level = (level + prepared.skill_bonus(target)).min(buff.ultimate);
                        correct(self.skill_at(buff, buff_level), 0.0);
                    }
                }
            }
        }
        let stars: Vec<&String> = if build.devotions.stars.is_empty() {
            build
                .devotions
                .constellations
                .iter()
                .filter_map(|c| self.constellations.get(c))
                .flatten()
                .collect()
        } else {
            build.devotions.stars.iter().collect()
        };
        for star in stars {
            if !star.ends_with("_skill.dbr")
                && let Some(stats) = self.star_stats.get(star)
            {
                correct(stats, 0.0);
            }
        }
        for grant in self.resolved_grants(build) {
            if !grant.class.folds_into_base() {
                continue;
            }
            let Some(skill) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            if Self::is_timed_record(skill) {
                continue;
            }
            let idx = (grant.level as usize)
                .saturating_sub(1)
                .min(skill.level_stats.len().saturating_sub(1));
            if let Some(stats) = skill.level_stats.get(idx) {
                correct(stats, 0.0);
            }
        }
        effective.max(0.0)
    }

    /// The single target-specific ADCTH contract used by static skills,
    /// WPS rows, rotation skills, and modeled devotion procs. `direct_dps`
    /// must already include the target's resistance, armor, OA, and crit
    /// effects. Global ADCTH is applied through the authored WD effect scale;
    /// local ADCTH applies to the full eligible direct-damage rate.
    #[allow(clippy::too_many_arguments)]
    pub fn leech_report_for_direct(
        &self,
        base: &[f32],
        build: &Build,
        damage_source: &str,
        damage_kind: LeechDamageKind,
        direct_dps: f32,
        weapon_effect_scale: f32,
        local_sources: &[LeechRateSource],
    ) -> LeechReport {
        let prepared = self.prepare_gear_bonuses(build);
        self.leech_report_for_direct_prepared(
            &prepared,
            base,
            damage_source,
            damage_kind,
            direct_dps,
            weapon_effect_scale,
            local_sources,
        )
    }

    pub(crate) fn leech_report_for_direct_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],

        damage_source: &str,
        damage_kind: LeechDamageKind,
        direct_dps: f32,
        weapon_effect_scale: f32,
        local_sources: &[LeechRateSource],
    ) -> LeechReport {
        let mut report = LeechReport::for_direct_source(direct_dps);
        for source in local_sources {
            report.add_rate(
                damage_source,
                &source.source,
                damage_kind,
                LeechApplication::SkillLocal,
                direct_dps,
                1.0,
                source.pct,
                source.chance_pct,
            );
        }
        let global_pct = self.global_life_leech_pct_prepared(prepared, base);
        if global_pct > 0.0 && weapon_effect_scale > 0.0 {
            report.add_rate(
                damage_source,
                "global equipment/passives",
                damage_kind,
                LeechApplication::GlobalWeaponDamage,
                direct_dps,
                weapon_effect_scale,
                global_pct,
                100.0,
            );
        }
        report
    }

    /// Item-granted skills that carry direct damage but are NOT evaluated
    /// on this path get explicit zero-healing leech terms: the
    /// game sheet excludes granted skills, so static mode excludes every
    /// auto-cast proc the trigger-stream scheduler did not model; rotation
    /// mode excludes only the procs outside the modeled streams and the
    /// WPS grants with no default-attack stream. `rotation` selects the
    /// mode; `outcomes` carries the scheduler's modeled grants (static
    /// mode passes what `static_trigger_stream` produced).
    pub fn add_unmodeled_item_skill_leech_exclusions(
        &self,
        build: &Build,
        report: &mut LeechReport,
        rotation: bool,
        outcomes: &crate::procstream::ProcStreamOutcomes,
    ) {
        for grant in self.resolved_grants(build) {
            let has_damage = self
                .items
                .grants
                .damage_flags
                .get(&grant.skill)
                .copied()
                .unwrap_or(false);
            match grant.class {
                GrantClass::AutoProc if has_damage => {
                    if outcomes.dps.contains_key(&grant.skill) {
                        continue;
                    }
                    let trigger = grant.trigger.unwrap_or(ProcTrigger::Other);
                    let reason = if !rotation && trigger == ProcTrigger::OnCastBuff {
                        "on-buff-cast trigger: static evaluation schedules no buff \
                         casts; no player ADCTH credited"
                            .to_string()
                    } else if let Some(why) = trigger.unsupported_reason() {
                        format!("{why}; no player ADCTH credited")
                    } else {
                        format!(
                            "{} trigger: no scheduled stream; no player ADCTH credited",
                            grant.trigger.map(|t| t.label()).unwrap_or("unparsed")
                        )
                    };
                    report.add_exclusion(&grant.skill, LeechDamageKind::Unknown, 0.0, reason);
                }
                GrantClass::Wps => {
                    // When the filler stream rolled
                    // this grant's pool chance, its direct damage (and
                    // player ADCTH) is already credited through the mix
                    // rows; only the uncredited cases keep an exclusion.
                    let credited = outcomes
                        .filler
                        .as_ref()
                        .is_some_and(|f| f.dps_by_grant.contains_key(&grant.skill));
                    if credited {
                        continue;
                    }
                    let reason = Self::wps_unsupported_reason(rotation, outcomes.filler.is_some());
                    report.add_exclusion(&grant.skill, LeechDamageKind::Unknown, 0.0, reason);
                }
                GrantClass::LowHealthBuff => {
                    let reason = "low-health trigger buff: inactive at full health (native \
                                  Skill_PassiveOnLifeBuffSelf equivalence); no player ADCTH \
                                  credited"
                        .to_string();
                    report.add_exclusion(&grant.skill, LeechDamageKind::Unknown, 0.0, reason);
                }
                _ => {}
            }
        }
    }

    /// The precise reason a weapon-pool grant is not credited on this
    /// path. `rotation` distinguishes the timeline modes;
    /// `filler_stream_present` distinguishes a completed filler stream whose
    /// plan lacks this grant from a rotation with no available filler stream.
    pub fn wps_unsupported_reason(rotation: bool, filler_stream_present: bool) -> String {
        if !rotation {
            "fires on default weapon attacks; static evaluation has no \
             timeline, so there is no default-attack filler stream on \
             this path; rotation mode schedules it"
                .to_string()
        } else if filler_stream_present {
            "fires on default weapon attacks; its record resolved with no \
             authored weapon-pool chance, so it cannot join the \
             default-attack filler stream"
                .to_string()
        } else {
            "fires on default weapon attacks; no default-attack filler \
             stream was available in this rotation"
                .to_string()
        }
    }

    /// Energy reserved by allocated toggles: the sum of each allocated
    /// class-tree skill's `characterManaLimitReserve` at its effective level.
    ///
    /// The reserve stat is the game's own toggle marker — always-on buffs,
    /// auras, stances, and exclusive toggles carry per-level reserve arrays
    /// (e.g. Vindictive Flame is `Skill_OnHitAttackRadius` yet reserves
    /// 25-130); modifier nodes attached to a toggle add their own reserve
    /// (e.g. Iskandra's Elemental Exchange modifiers). Passives, procs, and
    /// press-to-cast skills carry zero. Global `% reserve` modifiers and
    /// `% reserve reduction` stats from the folded base apply multiplicatively
    /// (no data source carries them today, so they contribute zero).
    pub fn toggle_reserved(&self, build: &Build, base: &[f32]) -> f32 {
        // Lazy: the missing-stat exit needs no snapshot.
        if self.refs.mana_limit_reserve == u16::MAX {
            return 0.0;
        }
        let prepared = self.prepare_gear_bonuses(build);
        self.toggle_reserved_prepared(&prepared, base)
    }

    pub(crate) fn toggle_reserved_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
    ) -> f32 {
        let build = prepared.build();
        if self.refs.mana_limit_reserve == u16::MAX {
            return 0.0;
        }
        let mut total = 0.0f32;
        for skill in self.trees.iter().flat_map(|t| &t.skills) {
            let Some(&pts) = build.skills.points.get(&skill.path) else {
                continue;
            };
            if pts == 0 {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path))
                .min(skill.ultimate)
                .max(1);
            total += self
                .skill_at(skill, level)
                .iter()
                .filter(|(i, _)| *i == self.refs.mana_limit_reserve)
                .map(|(_, v)| *v)
                .sum::<f32>();
        }
        // Granted toggles reserve energy exactly like native toggles
        // (e.g. Seal of Resonance reserves 300 while toggled on).
        for grant in self.resolved_grants(build) {
            if !matches!(grant.class, GrantClass::Toggle) {
                continue;
            }
            let Some(skill) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            let idx = (grant.level as usize)
                .saturating_sub(1)
                .min(skill.level_stats.len().saturating_sub(1));
            total += skill
                .level_stats
                .get(idx)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter(|(i, _)| *i == self.refs.mana_limit_reserve)
                .map(|(_, v)| *v)
                .sum::<f32>();
        }
        if total <= 0.0 {
            return 0.0;
        }
        let at = |idx: u16| {
            if idx == u16::MAX {
                0.0
            } else {
                base[idx as usize]
            }
        };
        let modifier = at(self.refs.mana_limit_reserve_modifier);
        let reduction = at(self.refs.mana_limit_reserve_reduction)
            + at(self.refs.mana_limit_reserve_reduction_modifier);
        (total
            * (1.0 + modifier.clamp(0.0, 100.0) / 100.0)
            * (1.0 - reduction.clamp(0.0, 100.0) / 100.0))
            .max(0.0)
    }

    /// Gather skill stats into the buffer. Returns total points spent.
    /// Sum of +skill-level bonuses from all equipped gear for a skill path.
    ///
    /// Sources resolve through the per-incumbent snapshot
    /// ([`crate::gearbonus::BonusCache`]): candidates sharing the same gear
    /// state reuse the resolved sources instead of re-walking them.
    pub fn gear_skill_bonus(&self, build: &Build, skill_path: &str) -> u8 {
        self.bonus_cache
            .get(self, build)
            .skill_bonus(self, skill_path)
    }

    /// True when the record path is one of the two mastery-bar records of
    /// the class with this id (`_classtree_*` or `_classtraining_*`).
    pub(crate) fn is_mastery_bar_path(path: &str, id: u8) -> bool {
        let rest = match path.strip_prefix("records/skills/playerclass") {
            Some(rest) => rest,
            None => return false,
        };
        let digits = &rest[..2];
        if digits.parse::<u8>() != Ok(id) {
            return false;
        }
        let rest = &rest[digits.len()..];
        rest.starts_with("/_classtree_class") || rest.starts_with("/_classtraining_")
    }

    /// Reference mastery walk kept for snapshot-parity tests; the hot path
    /// uses the per-class precomputed totals in
    /// [`crate::gearbonus::MasteryByClass`].
    #[cfg(test)]
    fn mastery_bonus(&self, bonuses: &[(String, u8)], skill_path: &str) -> u8 {
        let Some(&idx) = self.skill_index.get(skill_path) else {
            return 0;
        };
        let tree = &self.trees[idx / 10_000];
        bonuses
            .iter()
            .filter(|(path, _)| {
                Self::is_mastery_bar_path(path, tree.id) || path == &tree.mastery.path
            })
            .map(|(_, level)| *level)
            .fold(0u8, u8::saturating_add)
    }

    pub fn fold_skills(&self, base: &mut [f32], min_only: &mut [f32], build: &Build) -> u32 {
        let prepared = self.prepare_gear_bonuses(build);
        self.fold_skills_prepared(&prepared, base, min_only)
    }

    pub(crate) fn fold_skills_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &mut [f32],
        min_only: &mut [f32],
    ) -> u32 {
        self.fold_skills_scoped_prepared(prepared, base, min_only)
            .points_spent
    }

    /// Whether an allocated skill contributes to the full-health, no-procs
    /// character-sheet baseline.
    ///
    /// `Skill_PassiveOnLifeBuffSelf` records (notably Arcane Will and Blast
    /// Shield) describe a buff that is activated only after crossing a life
    /// threshold. Their allocated points still count, but neither the trigger
    /// record nor its linked buff is active while the character is at full
    /// health.
    pub fn is_permanent_sheet_skill(skill: &Skill) -> bool {
        skill.type_name == "Skill_Passive"
            || skill.type_name.starts_with("Skill_Buff")
            || skill.type_name.starts_with("Skill_Disguise")
            || skill.type_name.starts_with("Skill_OnHit")
    }

    /// The build's active exclusive skill (the exclusive with the most
    /// points; ties go to the first tree): only its stats are on, every
    /// other learned exclusive is toggled off. Shared by the sheet fold and
    /// the player-wide bonus scan so both see the same set of
    /// active records.
    pub fn active_exclusive_path(&self, build: &Build) -> Option<&'a str> {
        let mut active: Option<&str> = None;
        let mut best_pts = 0u8;
        for class in &build.classes {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            for skill in &tree.skills {
                if !skill.exclusive {
                    continue;
                }
                if let Some(&pts) = build.skills.points.get(&skill.path)
                    && pts > best_pts
                {
                    best_pts = pts;
                    active = Some(&skill.path);
                }
            }
        }
        active
    }

    /// The chance-gating decisions for one level-stat
    /// slice. Every `offensive{Type}Modifier` entry whose slice pairs a
    /// NON-ZERO `offensive{Type}ModifierChance` maps to its routing rule
    /// (the synthetic `__skillBonus{Type}` slots); the slice's chance
    /// entries themselves are listed for skipping. Per-level indexing and
    /// the len-1 clamp already happened upstream (`skill_at`), so value and
    /// chance coexist in this slice exactly when the level gates them.
    /// Empty when the data set has no chance fields or the slice pairs
    /// none — the common case, keeping every fold on its existing path.
    pub(crate) fn bonus_routing(&self, stats: &[SparseStat]) -> BonusRouting {
        let mut routing = BonusRouting::default();
        if self.refs.chance_routes.is_empty() {
            return routing;
        }
        for &(i, v) in stats {
            if let Some(route) = self.refs.chance_routes.get(&i) {
                // The gate only exists when the level's chance is non-zero;
                // the gate's magnitude is that chance value.
                routing.machinery.push(i);
                if v != 0.0 {
                    routing
                        .routed
                        .push((route.modifier, route.types.clone(), v));
                }
            }
        }
        routing
    }

    /// The Modifier stream from the PLAYER-WIDE sources: allocated
    /// devotion stars (Reckless Tempest tier2_13e is the data's only star
    /// instance), permanent sheet toggles/passives and their linked buff
    /// records (Stormcaller of the Heavens), and granted toggles/passives
    /// (Heart of the Winter King). Every damaging skill sees these — the
    /// engine's damage-modifier accumulator collects them per damage event.
    /// Proc-payload stars (`*_skill.dbr`) are excluded here: their payloads'
    /// own gated modifiers stage the payload hits through `proc_inputs`.
    /// Skill-chain-local sources (Savagery's transmuter) are scanned in
    /// [`Self::collect_skill_inputs`] per skill.
    ///
    /// Returns the expected-value stream used by every deterministic path.
    pub(crate) fn player_wide_skill_bonus(&self, build: &Build) -> StreamBonus {
        let prepared = self.prepare_gear_bonuses(build);
        self.player_wide_skill_bonus_prepared(&prepared)
    }

    pub(crate) fn player_wide_skill_bonus_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ) -> StreamBonus {
        let build = prepared.build();
        let mut out = StreamBonus::default();
        if self.refs.chance_routes.is_empty() {
            return out;
        }
        let scan = |slice: &[SparseStat], out: &mut StreamBonus| {
            let routing = self.bonus_routing(slice);
            if routing.is_empty() {
                return;
            }
            for &(i, v) in slice {
                if let Some(types) = routing.target(i) {
                    let w = routing.ev_factor(i);
                    for &t in types {
                        out.bonus[t as usize] += v * w;
                    }
                }
            }
        };
        // Devotion stars, both layout representations.
        let mut stars: Vec<&str> = build.devotions.stars.iter().map(String::as_str).collect();
        for c in &build.devotions.constellations {
            if let Some(ss) = self.constellations.get(c) {
                stars.extend(ss.iter().map(String::as_str));
            }
        }
        for star in &stars {
            if star.ends_with("_skill.dbr") {
                continue;
            }
            if let Some(stats) = self.star_stats.get(*star) {
                scan(stats, &mut out);
            }
        }
        // Direct gear, affixes, addons, relic completion bonuses, and active
        // set tiers contribute to every damaging skill through the same
        // player-wide pool. Their chance fields are excluded from the base
        // fold and added here at expected value.
        for slot in SLOTS {
            if let Some(path) = build.gear.items.get(slot)
                && let Some(item) = self
                    .items
                    .by_path
                    .get(path)
                    .and_then(|&id| self.items.items.get(id as usize))
            {
                scan(&item.stats, &mut out);
            }
            for map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    scan(&affix.stats, &mut out);
                }
            }
            if let Some(path) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(path)
            {
                scan(&affix.stats, &mut out);
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(addon) = self.find_augment(path)
            {
                scan(&addon.stats, &mut out);
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(addon) = self.find_component(path)
            {
                scan(&addon.stats, &mut out);
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self.items.relic_bonuses.iter().find(|b| b.path == path)
        {
            scan(&bonus.stats, &mut out);
        }
        for (set_path, count) in self.set_piece_counts(build) {
            if let Some(set) = self.sets.get(set_path)
                && let Some(stats) = set.stats.get((count as usize).saturating_sub(1))
            {
                scan(stats, &mut out);
            }
        }
        // Permanent sheet skills (toggles/passives) and their buff payloads.
        // The active-exclusive rule mirrors the sheet fold exactly: a
        // learned-but-inactive exclusive is toggled off, so none of its
        // stats (chance-gated modifiers included) are live.
        let active_exclusive = self.active_exclusive_path(build);
        for skill in self.trees.iter().flat_map(|t| &t.skills) {
            let Some(&pts) = build.skills.points.get(&skill.path) else {
                continue;
            };
            if pts == 0 || !Self::is_permanent_sheet_skill(skill) {
                continue;
            }
            if Self::is_timed_record(skill) {
                continue;
            }
            if skill.exclusive && active_exclusive != Some(skill.path.as_str()) {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            let stats = self.skill_at(skill, level);
            scan(stats, &mut out);
            for (field, target) in &skill.links {
                if field == "buffSkillName"
                    && let Some(buff) = self.find_skill(target)
                {
                    if Self::is_timed_record(buff) {
                        continue;
                    }
                    let buff_level = (level + prepared.skill_bonus(target)).min(buff.ultimate);
                    scan(self.skill_at(buff, buff_level), &mut out);
                }
            }
        }
        // Granted toggles/passives fold into the base like natives, so their
        // chance-gated modifiers join the stream the same way.
        for grant in self.resolved_grants(build) {
            if !grant.class.folds_into_base() {
                continue;
            }
            let Some(skill) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            let idx = (grant.level as usize)
                .saturating_sub(1)
                .min(skill.level_stats.len().saturating_sub(1));
            if let Some(stats) = skill.level_stats.get(idx) {
                scan(stats, &mut out);
            }
        }
        out
    }

    /// Skills therefore cannot leak attack/cast speed, OA, defenses, or other
    /// local fields into the idle character sheet.
    pub fn fold_skills_scoped(
        &self,
        base: &mut [f32],
        min_only: &mut [f32],
        build: &Build,
    ) -> SkillFold {
        let prepared = self.prepare_gear_bonuses(build);
        self.fold_skills_scoped_prepared(&prepared, base, min_only)
    }

    pub(crate) fn fold_skills_scoped_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &mut [f32],
        min_only: &mut [f32],
    ) -> SkillFold {
        let build = prepared.build();
        let mut combat = Vec::new();
        let mut spent = 0u32;
        // Exclusive skills are mutually exclusive in-game: only one may be
        // toggled on, so only its stats count (ties go to the first tree).
        let active_exclusive = self.active_exclusive_path(build);
        for (ci, class) in build.classes.iter().enumerate() {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            let m = build.mastery[ci];
            // Mastery arrays are CUMULATIVE per point: value = array[points-1]
            // (validated: every mastery number matched the user's sheet).
            if m > 0 {
                let idx = (m as usize)
                    .saturating_sub(1)
                    .min(tree.mastery.level_stats.len() - 1);
                for &(i, v) in &tree.mastery.level_stats[idx] {
                    base[i as usize] += v;
                }
                self.accumulate_min_only(min_only, &tree.mastery.level_stats[idx], None);
                if crate::build::dbg_enabled() {
                    let life: f32 = tree.mastery.level_stats[idx]
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    println!("DEBUG mastery {} pts {} life_delta {}", tree.name, m, life);
                }
                spent += m as u32;
            }
            for skill in &tree.skills {
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                spent += pts as u32;
                // A learned-but-inactive exclusive contributes nothing (its
                // buff is off while another exclusive is toggled).
                if skill.exclusive && active_exclusive != Some(skill.path.as_str()) {
                    continue;
                }
                // Gear +skill bonuses raise the effective level (the game
                // lets gear push a skill past its hard cap toward ultimate).
                let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
                let stats = self.skill_at(skill, level);
                let sheet_skill = Self::is_permanent_sheet_skill(skill);
                // A pressed timed self-buff is not
                // always-on. Its stats never join the raw base/sheet; the
                // uptime-weighted contribution is merged into the combat
                // base by `apply_timed_buff_fold` (`timed_buff_fold`
                // re-derives exactly this record). Points spent still count.
                if sheet_skill && Self::is_timed_record(skill) {
                    continue;
                }
                // Chance-gated modifier values of a permanent
                // Chance-gated values are collected separately from the
                // always-on character pool.
                // (`player_wide_skill_bonus`); they never fold into the
                // character pools.
                let routing = self.bonus_routing(stats);
                if crate::build::dbg_enabled() {
                    let life: f32 = stats
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    if life.abs() > 1.0 {
                        println!(
                            "DEBUG skill {} lvl {} life_delta {}",
                            skill.name, level, life
                        );
                    }
                }
                if crate::build::dbg_enabled() {
                    let mut line = format!(
                        "DEBUG skill {} lvl {} sheet {} type {} [",
                        skill.path, level, sheet_skill, skill.type_name
                    );
                    for (i, v) in stats {
                        let n = self.vocab.name(*i);
                        if n == "characterLifeRegen"
                            || n == "characterLifeRegenModifier"
                            || n == "characterDefensiveAbility"
                            || n == "characterOffensiveAbility"
                            || n == "characterAttackSpeedModifier"
                            || n == "characterSpellCastSpeedModifier"
                        {
                            line.push_str(&format!(" {}:{}", n, v));
                        }
                    }
                    println!("{line}]");
                }
                if crate::build::dbg_enabled() {
                    let mut line = format!(
                        "DEBUG skill {} lvl {} sheet {} [",
                        skill.path, level, sheet_skill
                    );
                    for (i, v) in stats {
                        let n = self.vocab.name(*i);
                        if n == "characterSpellCastSpeedModifier"
                            || n == "characterTotalSpeedModifier"
                            || n == "characterAttackSpeedModifier"
                        {
                            line.push_str(&format!(" {}:{}", n, v));
                        }
                    }
                    if !line.ends_with('[') {
                        println!("{line}]");
                    }
                }
                for &(i, v) in stats {
                    // Modifier-stream entries stay out of the
                    // character pools (the engine's char accumulator only
                    // carries always-on stats).
                    if !routing.is_empty() && routing.is_stream_entry(i) {
                        continue;
                    }
                    if crate::build::dbg_enabled()
                        && (i
                            == self
                                .vocab
                                .get("characterTotalSpeedModifier")
                                .unwrap_or(u16::MAX)
                            || i == self
                                .vocab
                                .get("characterRunSpeedModifier")
                                .unwrap_or(u16::MAX)
                            || i == self
                                .vocab
                                .get("characterAttackSpeedModifier")
                                .unwrap_or(u16::MAX)
                            || i == self
                                .vocab
                                .get("characterSpellCastSpeedModifier")
                                .unwrap_or(u16::MAX))
                    {
                        println!(
                            "DEBUG spd write {} {} += {} (base {})",
                            skill.path,
                            self.vocab.name(i),
                            v,
                            base[i as usize]
                        );
                    }
                    if crate::build::dbg_enabled() {
                        let n = self.vocab.name(i);
                        if n == "offensiveLightningModifier"
                            || n == "offensiveFireModifier"
                            || n == "offensiveDamageModifier"
                            || n == "offensiveDamageMultModifier"
                            || n == "offensiveTotalDamageModifier"
                        {
                            println!("DEBUG pct skill {} {} += {}", skill.path, n, v);
                        }
                    }
                    if !sheet_skill {
                        continue;
                    }
                    // A skill's base recharge and energy cost are properties
                    // of that skill, not character-sheet bonuses. Likewise,
                    // reductions on modifiers/transmuters are local to their
                    // skill chain. Only permanent passive/toggled effects may
                    // contribute the global reduction shown on the sheet.
                    if i == self.refs.cooldown
                        || i == self.refs.mana_cost
                        || i == self.refs.cooldown_reduction_modifier
                        || i == self.refs.mana_cost_reduction_modifier
                    {
                        continue;
                    }
                    base[i as usize] += v;
                }
                if sheet_skill {
                    self.accumulate_min_only(min_only, stats, None);
                }
                // Pet-spawn debuffs (e.g. Thermite Mines) affect an engaged
                // target, not the player's idle sheet. Keep them explicitly
                // combat-scoped so DPS can consume them without sheet leakage.
                if let Some(debuff) = &skill.pet_debuff
                    && !skill
                        .pet_spawn
                        .as_ref()
                        .is_some_and(|pet| pet.scales_with_player())
                    && let Some(level_stats) =
                        debuff.get((level as usize).saturating_sub(1).min(debuff.len() - 1))
                {
                    combat.extend_from_slice(level_stats);
                }
                if !sheet_skill {
                    continue;
                }
                for (field, target) in &skill.links {
                    if field == "buffSkillName"
                        && let Some(buff) = self.find_skill(target)
                    {
                        let buff_level = (level + prepared.skill_bonus(target)).min(buff.ultimate);
                        let bstats = self.skill_at(buff, buff_level);
                        // A linked timed buff record is
                        // uptime-weighted in the combat base, never folded
                        // always-on here (`timed_buff_fold` owns it).
                        if Self::is_timed_record(buff) {
                            continue;
                        }
                        let brouting = self.bonus_routing(bstats);
                        for &(i, v) in bstats {
                            // The buff's chance-gated modifier
                            // values stage through the bonus stream instead
                            // of the character pools.
                            if !brouting.is_empty() && brouting.is_stream_entry(i) {
                                continue;
                            }
                            if i == self.refs.cooldown
                                || i == self.refs.mana_cost
                                || i == self.refs.cooldown_reduction_modifier
                                || i == self.refs.mana_cost_reduction_modifier
                            {
                                continue;
                            }
                            base[i as usize] += v;
                        }
                        self.accumulate_min_only(min_only, bstats, None);
                    }
                }
                // Modifiers of a permanent sheet skill (e.g. Temper on Flame
                // Touched, Overload on IEE) contribute their character stats
                // (DA/OA/armor/...) to the sheet. Damage-% stays local to the
                // parent's hit and is excluded here to avoid double counting.
                for mod_path in &skill.modifiers {
                    if crate::build::dbg_enabled() {
                        println!("DEBUG modcheck {} has modifier {}", skill.path, mod_path);
                    }
                    let Some(mod_skill) = self.find_skill(mod_path) else {
                        continue;
                    };
                    let mod_points = build.skills.points.get(mod_path).copied().unwrap_or(0);
                    let mod_level =
                        (mod_points + prepared.skill_bonus(mod_path)).min(mod_skill.ultimate);
                    let mstats = self.skill_at(mod_skill, mod_level);
                    for &(i, v) in mstats {
                        let n = self.vocab.name(i);
                        if n.starts_with("character")
                            || n.starts_with("defensive")
                            || n == "offensiveCritDamageModifier"
                        {
                            if crate::build::dbg_enabled() {
                                println!("DEBUG mod {} {} += {}", mod_skill.path, n, v);
                            }
                            base[i as usize] += v;
                        }
                    }
                }
            }
        }
        SkillFold {
            points_spent: spent,
            combat_stats: combat,
        }
    }

    pub fn find_skill(&self, path: &str) -> Option<&'a Skill> {
        let key = *self.skill_index.get(path)?;
        Some(&self.trees[key / 10_000].skills[key % 10_000])
    }

    pub fn fold_devotions(&self, base: &mut [f32], min_only: &mut [f32], build: &Build) -> u32 {
        if !build.devotions.stars.is_empty() {
            for star in &build.devotions.stars {
                // Devotion UI records use an `_skill` suffix for the proc
                // payload attached to an allocated star. Those stats are
                // CONDITIONAL on the proc firing, so they never fold here
                // unconditionally. Modeled proc payloads enter the combat
                // base through `procstream::fold_proc_payloads`, weighted by
                // §8.1 uptime: `static_buff_fold` in static mode and ledger
                // uptimes in rotation mode. A fold here too counts them twice.
                // Unmodeled triggers (LowHealth/LowMana/OnEquip/Other) stay
                // excluded everywhere and surface their precise
                // reason on the report rows instead of silence. Verified:
                // no `_skill.dbr` star reachable through a constellation
                // lacks a parsed proc, so this skip never drops passive
                // stats.
                if star.ends_with("_skill.dbr") {
                    continue;
                }
                if let Some(stats) = self.star_stats.get(star) {
                    // A star's chance-gated modifier values (the
                    // Reckless Tempest idiom) act only through the skill-side
                    // character pools while bare sibling stars fold.
                    let routing = self.bonus_routing(stats);
                    if crate::build::dbg_enabled() {
                        let mut line = format!("DEBUG star {star} [");
                        for (i, v) in stats {
                            let n = self.vocab.name(*i);
                            if n == "characterLifeRegen"
                                || n == "characterLifeRegenModifier"
                                || n == "characterDefensiveAbility"
                                || n == "characterOffensiveAbility"
                                || n == "characterAttackSpeedModifier"
                                || n == "characterSpellCastSpeedModifier"
                                || n == "characterTotalSpeedModifier"
                                || n == "characterRunSpeedModifier"
                                || n == "offensiveLightningModifier"
                                || n == "offensiveFireModifier"
                                || n == "offensiveDamageModifier"
                                || n == "offensiveDamageMultModifier"
                                || n == "offensiveTotalDamageModifier"
                                || n == "offensiveColdModifier"
                                || n == "offensiveAetherModifier"
                                || n == "offensiveElementalModifier"
                            {
                                line.push_str(&format!(" {}:{}", n, v));
                            }
                        }
                        if !line.ends_with('[') {
                            println!("{line}]");
                        }
                    }
                    for &(i, v) in stats {
                        if !routing.is_empty() && routing.is_stream_entry(i) {
                            continue;
                        }
                        if crate::build::dbg_enabled()
                            && i == self.vocab.get("characterLifeRegen").unwrap_or(u16::MAX)
                        {
                            println!(
                                "DEBUG star regen write {} += {} (base was {})",
                                star, v, base[i as usize]
                            );
                        }
                        base[i as usize] += v;
                    }
                    self.accumulate_min_only(min_only, stats, None);
                }
            }
            // Every selected devotion star costs exactly one point. An
            // imported metadata count must not change the cost represented by
            // the exact star list.
            return build.devotions.stars.len() as u32;
        }

        let mut points = 0u32;
        for c in &build.devotions.constellations {
            // See the exact-star branch above: `_skill.dbr` payloads are
            // owned by the uptime-weighted fold, never
            // folded unconditionally here.
            let stars = self.constellations.get(c);
            let stars = match stars {
                Some(s) => s,
                None => continue,
            };
            points += stars.len() as u32;
            for star in stars {
                if star.ends_with("_skill.dbr") {
                    continue;
                }
                if let Some(stats) = self.star_stats.get(star) {
                    // See the exact-star branch above.
                    let routing = self.bonus_routing(stats);
                    if crate::build::dbg_enabled() {
                        let mut line = format!("DEBUG star {star} [");
                        for (i, v) in stats {
                            let n = self.vocab.name(*i);
                            if n == "characterLifeRegen"
                                || n == "characterLifeRegenModifier"
                                || n == "characterDefensiveAbility"
                                || n == "characterOffensiveAbility"
                                || n == "characterAttackSpeedModifier"
                                || n == "characterSpellCastSpeedModifier"
                                || n == "characterTotalSpeedModifier"
                                || n == "characterRunSpeedModifier"
                            {
                                line.push_str(&format!(" {}:{}", n, v));
                            }
                        }
                        if !line.ends_with('[') {
                            println!("{line}]");
                        }
                    }
                    for &(i, v) in stats {
                        // See the exact-star branch above —
                        // chance-gated modifier values stay out of the
                        // character pools.
                        if !routing.is_empty() && routing.is_stream_entry(i) {
                            continue;
                        }
                        if crate::build::dbg_enabled()
                            && i == self.vocab.get("characterLifeRegen").unwrap_or(u16::MAX)
                        {
                            println!(
                                "DEBUG star regen write {} += {} (base was {})",
                                star, v, base[i as usize]
                            );
                        }
                        if crate::build::dbg_enabled() && v.abs() > 0.0 {
                            let n = self.vocab.name(i);
                            if n == "offensiveLightningModifier"
                                || n == "offensiveFireModifier"
                                || n == "offensiveDamageModifier"
                                || n == "offensiveDamageMultModifier"
                                || n == "offensiveTotalDamageModifier"
                            {
                                println!("DEBUG pct star {} {} += {}", star, n, v);
                            }
                        }
                        base[i as usize] += v;
                    }
                    self.accumulate_min_only(min_only, stats, None);
                }
            }
        }
        points
    }

    pub fn fold_gear(&self, base: &mut [f32], min_only: &mut [f32], build: &Build) {
        let build_imported_rolls = (self.roll_mode == gd_model::rolls::RollMode::Imported
            && !build.rolls.is_empty())
        .then(|| gd_model::build_spec::imported_slot_rolls(self.items, self.vocab, build).ok())
        .flatten();
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            else {
                continue;
            };
            let merged = if let Some(maps) = build_imported_rolls.as_ref() {
                maps.get(slot)
            } else {
                (self.roll_mode == gd_model::rolls::RollMode::Imported)
                    .then(|| self.imported_slot_rolls.get(slot))
                    .flatten()
            };
            if let Some(map) = merged {
                // reconstructed values: fold the merged per-field
                // engine output once (base + prefix + suffix), then only
                // the fixed addons (augment/component) on top.
                let mut stats: Vec<SparseStat> = map.iter().map(|(&idx, &v)| (idx, v)).collect();
                stats.sort_unstable_by_key(|&(idx, _)| idx);
                self.fold_slot_stats(base, min_only, &stats, *slot, 0.0, Some(map));
            } else {
                self.fold_slot_stats(base, min_only, &item.stats, *slot, item.jitter, None);
                if crate::build::dbg_enabled() {
                    let life: f32 = item
                        .stats
                        .iter()
                        .filter(|(i, _)| self.vocab.name(*i) == "characterLife")
                        .map(|(_, v)| v)
                        .sum();
                    if life.abs() > 0.01 {
                        println!("DEBUG gear {} life_delta {}", item.path, life);
                    }
                }
                for affix_slot in [&build.gear.prefix, &build.gear.suffix] {
                    if let Some(apath) = affix_slot.get(slot)
                        && let Some(affix) = self.find_affix(apath)
                        // Only Common/Magical/Rare items roll affixes (a common
                        // base with affixes is the game's "magic" item); Epics
                        // and Legendaries are fixed and carry none.
                        && matches!(
                            item.classification,
                            gd_model::items::Classification::Common
                                | gd_model::items::Classification::Magical
                                | gd_model::items::Classification::Rare
                        )
                    {
                        // Affix stats roll: LootRandomizer records carry the
                        // `lootRandomizerJitter` percent that defines the
                        // tooltip roll range.
                        self.fold_slot_stats(
                            base,
                            min_only,
                            &affix.stats,
                            *slot,
                            affix.jitter,
                            None,
                        );
                    }
                }
            }
            if let Some(apath) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(apath)
            {
                // Imported roll maps contain only base + prefix + suffix.
                // Ascended is a fixed zero-jitter layer in both roll modes.
                self.fold_slot_stats(base, min_only, &affix.stats, *slot, 0.0, None);
            }
            if let Some(apath) = build.gear.augment.get(slot)
                && let Some(aug) = self.find_augment(apath)
            {
                self.fold_slot_stats(base, min_only, &aug.stats, *slot, 0.0, None);
            }
            if let Some(cpath) = build.gear.component.get(slot)
                && let Some(comp) = self.find_component(cpath)
            {
                self.fold_slot_stats(base, min_only, &comp.stats, *slot, 0.0, None);
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path)
        {
            self.fold_slot_stats(
                base,
                min_only,
                &bonus.stats,
                Slot::Relic,
                bonus.jitter,
                None,
            );
        }
        // Granted toggle/passive skills fold like the equivalent
        // native skills (a granted toggle is on when toggled, exactly like a
        // class-tree toggle). Set-tier grants fold in `fold_sets` (its own
        // slice of the same resolution).
        self.fold_granted_stats(base, min_only, build, false);
    }

    /// Fold the level stats of granted toggle/passive skills into the base,
    /// mirroring how the native equivalents fold in `fold_skills_scoped`.
    /// `from_sets` selects the set-tier grants (folded by `fold_sets`); the
    /// gear-source grants fold here. The split keeps the two fold sites
    /// additive exactly like their item/set stat sources.
    fn fold_granted_stats(
        &self,
        base: &mut [f32],
        min_only: &mut [f32],
        build: &Build,
        from_sets: bool,
    ) {
        for grant in self.resolved_grants(build) {
            if grant.from_set != from_sets || !grant.class.folds_into_base() {
                continue;
            }
            let Some(skill) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            let idx = (grant.level as usize)
                .saturating_sub(1)
                .min(skill.level_stats.len().saturating_sub(1));
            let stats = skill.level_stats.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            // A granted timed self-buff (Passive class,
            // no auto-controller) is not always-on; its stats join the
            // combat base through `apply_timed_buff_fold` instead
            // (`timed_buff_fold` re-derives exactly this grant).
            if Self::is_timed_record(skill) {
                continue;
            }
            // A granted toggle/passive's chance-gated modifier
            // values stage through the bonus stream (`player_wide_skill_bonus`
            // scans the same records), never into the character pools.
            let routing = self.bonus_routing(stats);
            for &(i, v) in stats {
                if !routing.is_empty() && routing.is_stream_entry(i) {
                    continue;
                }
                base[i as usize] += v;
            }
            self.accumulate_min_only(min_only, stats, None);
        }
    }

    /// Whether a skill record is a timed self-buff with an authored window.
    /// A zero-duration `Skill_BuffSelfDuration` record uses the always-on fold
    /// rather than a zero-uptime timed fold.
    pub fn is_timed_record(skill: &Skill) -> bool {
        gd_model::skills::is_timed_self_buff(&skill.type_name) && skill.duration_seconds > 0.0
    }

    /// Cheap pre-check: does the build carry any timed self-buff anywhere
    /// (allocated tree skill, linked buff record of one, or granted
    /// Passive-class skill)? Lets hot callers skip the fold entirely.
    pub fn has_timed_buffs(&self, build: &Build) -> bool {
        for class in &build.classes {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            for skill in &tree.skills {
                if build.skills.points.get(&skill.path).copied().unwrap_or(0) == 0 {
                    continue;
                }
                if Self::is_timed_record(skill) {
                    return true;
                }
                if Self::is_permanent_sheet_skill(skill)
                    && skill.links.iter().any(|(field, target)| {
                        field == "buffSkillName"
                            && self.find_skill(target).is_some_and(Self::is_timed_record)
                    })
                {
                    return true;
                }
            }
        }
        self.resolved_grants(build).iter().any(|grant| {
            matches!(grant.class, GrantClass::Passive)
                && self
                    .items
                    .grants
                    .skill(&grant.skill)
                    .is_some_and(Self::is_timed_record)
        })
    }

    /// Re-derive every timed self-buff fold of the build. The selection
    /// mirrors the skip rules in `fold_skills_scoped`
    /// (allocated sheet skills with the exclusivity and level resolution,
    /// plus their linked buff records) and `fold_granted_stats` (deduped
    /// Passive-class grants) exactly; the unit tests pin both sides of that
    /// mirror: the raw base carries none of these stats and this fold owns
    /// each exactly once.
    pub fn timed_buff_fold(&self, build: &Build) -> TimedBuffFold {
        let prepared = self.prepare_gear_bonuses(build);
        self.timed_buff_fold_prepared(&prepared)
    }

    pub(crate) fn timed_buff_fold_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ) -> TimedBuffFold {
        let build = prepared.build();
        let mut fold = TimedBuffFold::default();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        // Exclusive skills are mutually exclusive in-game: mirror the
        // active-exclusive choice of `fold_skills_scoped` (most points wins,
        // ties go to the first tree).
        let mut active_exclusive: Option<&str> = None;
        let mut best_exclusive_pts = 0u8;
        for class in &build.classes {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            for skill in &tree.skills {
                if !skill.exclusive {
                    continue;
                }
                if let Some(&pts) = build.skills.points.get(&skill.path)
                    && pts > best_exclusive_pts
                {
                    best_exclusive_pts = pts;
                    active_exclusive = Some(&skill.path);
                }
            }
        }
        for class in &build.classes {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            for skill in &tree.skills {
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 || !Self::is_permanent_sheet_skill(skill) {
                    continue;
                }
                if skill.exclusive && active_exclusive != Some(skill.path.as_str()) {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
                self.push_timed_record(&mut fold, &mut seen, skill, level, "tree skill", true);
                for (field, target) in &skill.links {
                    if field != "buffSkillName" {
                        continue;
                    }
                    let Some(buff) = self.find_skill(target) else {
                        continue;
                    };
                    let buff_level = (level + prepared.skill_bonus(target)).min(buff.ultimate);
                    self.push_timed_record(
                        &mut fold,
                        &mut seen,
                        buff,
                        buff_level,
                        "linked buff record",
                        true,
                    );
                }
            }
        }
        for grant in self.resolved_grants(build) {
            if !matches!(grant.class, GrantClass::Passive) {
                continue;
            }
            let Some(skill) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            self.push_timed_record(
                &mut fold,
                &mut seen,
                skill,
                grant.level.max(1),
                "item grant",
                false,
            );
        }
        fold
    }

    /// Add one timed record to the fold: level-resolved authored stats, its
    /// expected uptime, and the provenance row. `engine_filter` mirrors the
    /// corresponding fold site (native/linked records exclude the record's
    /// own cooldown/mana bookkeeping; granted stats fold raw).
    fn push_timed_record(
        &self,
        fold: &mut TimedBuffFold,
        seen: &mut std::collections::HashSet<String>,
        skill: &Skill,
        level: u8,
        source: &'static str,
        engine_filter: bool,
    ) {
        if !Self::is_timed_record(skill) || !seen.insert(skill.path.clone()) {
            return;
        }
        let idx = (level as usize)
            .saturating_sub(1)
            .min(skill.level_stats.len().saturating_sub(1));
        let Some(stats) = skill.level_stats.get(idx) else {
            return;
        };
        let routing = self.bonus_routing(stats);
        let normalized: Vec<SparseStat> = stats
            .iter()
            .filter_map(|&(i, v)| {
                if routing.target(i).is_some() {
                    Some((i, v * routing.ev_factor(i)))
                } else if routing.machinery.contains(&i) {
                    None
                } else {
                    Some((i, v))
                }
            })
            .collect();
        let uptime = gd_model::skills::timed_buff_uptime(skill);
        fold.rows.push(TimedBuffRow {
            stats: normalized
                .iter()
                .filter(|&&(i, _)| !engine_filter || !self.is_engine_local_field(i))
                .map(|&(i, v)| (self.vocab.name(i).to_string(), v * uptime))
                .collect(),
            skill: skill.path.clone(),
            name: skill.name.clone(),
            source,
            uptime,
            duration_seconds: skill.duration_seconds,
            interval_seconds: skill.cooldown_seconds + skill.cast_time_seconds,
        });
        fold.terms.push((normalized, uptime, engine_filter));
    }

    fn is_engine_local_field(&self, i: u16) -> bool {
        i == self.refs.cooldown
            || i == self.refs.mana_cost
            || i == self.refs.cooldown_reduction_modifier
            || i == self.refs.mana_cost_reduction_modifier
    }

    /// Merge the uptime-weighted contributions of a [`TimedBuffFold`] into a
    /// dense combat base / min-only pool. Callers run this on copies of the
    /// raw base when `has_stats` is true — the same pattern as
    /// `BuffFold::combat_vectors`.
    pub fn apply_timed_buff_fold(
        &self,
        fold: &TimedBuffFold,
        base: &mut [f32],
        min_only: &mut [f32],
    ) {
        for (stats, uptime, engine_filter) in &fold.terms {
            let scaled: Vec<SparseStat> = stats
                .iter()
                .filter(|&&(i, _)| !engine_filter || !self.is_engine_local_field(i))
                .map(|&(i, v)| (i, v * uptime))
                .collect();
            for &(i, v) in &scaled {
                base[i as usize] += v;
            }
            self.accumulate_min_only(min_only, &scaled, None);
        }
    }

    pub fn find_affix(&self, path: &str) -> Option<&Item> {
        if self.items.affix_by_path.is_empty() {
            // Synthetic/partial item databases (unit fixtures) bypass
            // `build_item_db` and carry no index: fall back to the scan.
            return self
                .items
                .prefixes
                .iter()
                .chain(self.items.suffixes.iter())
                .find(|a| a.path == path);
        }
        self.items
            .affix_by_path
            .get(path)
            .and_then(|&(pool, i)| match pool {
                0 => self.items.prefixes.get(i as usize),
                _ => self.items.suffixes.get(i as usize),
            })
    }

    pub fn find_augment(&self, path: &str) -> Option<&Item> {
        if self.items.augment_by_path.is_empty() {
            return self.items.augments.iter().find(|a| a.path == path);
        }
        self.items
            .augment_by_path
            .get(path)
            .and_then(|&i| self.items.augments.get(i as usize))
    }

    pub fn find_component(&self, path: &str) -> Option<&Item> {
        if self.items.component_by_path.is_empty() {
            return self.items.components.iter().find(|a| a.path == path);
        }
        self.items
            .component_by_path
            .get(path)
            .and_then(|&i| self.items.components.get(i as usize))
    }

    /// The item-granted skills of an equipped build: every
    /// `itemSkillName` grant of the base items, affixes, augments,
    /// components, the relic bonus, and the active set tiers, resolved to
    /// its effective level. Multiple grants of the same skill resolve to the
    /// highest level (the game shows one grant per skill).
    pub fn resolved_grants(&self, build: &Build) -> Vec<ResolvedGrant> {
        let mut out: Vec<ResolvedGrant> = Vec::new();
        let push = |out: &mut Vec<ResolvedGrant>,
                    grants: &[ItemGrant],
                    source: &str,
                    item_level: u8,
                    from_set: bool| {
            for grant in grants {
                let Some(skill) = self.items.grants.skill(&grant.skill) else {
                    continue;
                };
                // The grant level's cap: the ultimate when authored (tree
                // skills), else the skill's max level (item skills carry
                // `skillMaxLevel` and no `skillUltimateLevel`).
                let cap = skill.ultimate.max(skill.max_level).max(1);
                let level = grant.level.resolve(item_level).min(cap).max(1);
                let (trigger, chance) = grant
                    .auto_controller
                    .as_deref()
                    .and_then(|c| self.items.grants.controllers.get(c).copied())
                    .map(|(t, c)| (Some(t), c))
                    .unwrap_or((None, 0.0));
                let class = if grant.auto_controller.is_some() {
                    GrantClass::AutoProc
                } else {
                    procs::grant_class(skill)
                };
                out.push(ResolvedGrant {
                    skill: grant.skill.clone(),
                    level,
                    source: source.to_string(),
                    from_set,
                    class,
                    trigger,
                    chance,
                });
            }
        };
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            else {
                continue;
            };
            let item_level = item.level;
            push(
                &mut out,
                &item.granted_skills,
                &item.path,
                item_level,
                false,
            );
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(apath) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(apath)
                    && matches!(
                        item.classification,
                        gd_model::items::Classification::Common
                            | gd_model::items::Classification::Magical
                            | gd_model::items::Classification::Rare
                    )
                {
                    push(
                        &mut out,
                        &affix.granted_skills,
                        &affix.path,
                        item_level,
                        false,
                    );
                }
            }
            if let Some(apath) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(apath)
            {
                push(
                    &mut out,
                    &affix.granted_skills,
                    &affix.path,
                    item_level,
                    false,
                );
            }
            if let Some(apath) = build.gear.augment.get(slot)
                && let Some(aug) = self.find_augment(apath)
            {
                push(&mut out, &aug.granted_skills, &aug.path, item_level, false);
            }
            if let Some(cpath) = build.gear.component.get(slot)
                && let Some(comp) = self.find_component(cpath)
            {
                push(
                    &mut out,
                    &comp.granted_skills,
                    &comp.path,
                    item_level,
                    false,
                );
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path)
        {
            // The relic bonus's formula grants resolve against the relic's
            // level (the equip's item level, mirroring affix grants).
            let relic_level = build
                .gear
                .items
                .get(&Slot::Relic)
                .and_then(|p| self.items.by_path.get(p))
                .and_then(|&id| self.items.items.get(id as usize))
                .map(|item| item.level)
                .unwrap_or(0);
            push(
                &mut out,
                &bonus.granted_skills,
                &bonus.path,
                relic_level,
                false,
            );
        }
        for (set_path, count) in self.set_piece_counts(build) {
            let Some(set) = self.sets.get(set_path) else {
                continue;
            };
            let Some(grants) = set.granted_skills.get((count as usize).saturating_sub(1)) else {
                continue;
            };
            if grants.is_empty() {
                continue;
            }
            // Set grants use fixed levels in the installed data; a formula
            // grant would resolve against the set's highest-level member.
            let member_level = set
                .members
                .iter()
                .filter_map(|m| self.items.by_path.get(m))
                .filter_map(|&id| self.items.items.get(id as usize))
                .map(|item| item.level)
                .max()
                .unwrap_or(0);
            push(&mut out, grants, set_path, member_level, true);
        }
        out.sort_by(|a, b| b.level.cmp(&a.level).then_with(|| a.skill.cmp(&b.skill)));
        let mut dedup: Vec<ResolvedGrant> = Vec::with_capacity(out.len());
        for grant in out {
            if dedup.iter().any(|g| g.skill == grant.skill) {
                continue;
            }
            dedup.push(grant);
        }
        dedup
    }

    /// The `ProcSkill` of a resolved auto-cast grant: the shared
    /// proc representation the rotation binder consumes, built from the
    /// parsed granted skill at its effective level.
    pub fn grant_proc(&self, grant: &ResolvedGrant) -> Option<ProcSkill> {
        let skill = self.items.grants.skill(&grant.skill)?;
        let (trigger, chance) = (grant.trigger?, grant.chance);
        let level = grant.level;
        let stats_at = |s: &Skill| {
            s.level_stats
                .get(
                    (level as usize)
                        .saturating_sub(1)
                        .min(s.level_stats.len().saturating_sub(1)),
                )
                .cloned()
                .unwrap_or_default()
        };
        let at = |s: &Skill, idx: u16| -> f32 {
            if idx == u16::MAX {
                0.0
            } else {
                s.level_stats
                    .get(
                        (level as usize)
                            .saturating_sub(1)
                            .min(s.level_stats.len().saturating_sub(1)),
                    )
                    .map(|stats| {
                        // Fold from an explicit +0.0: `Iterator::sum` over an
                        // empty slice yields -0.0 on this toolchain.
                        stats
                            .iter()
                            .filter(|(i, _)| *i == idx)
                            .fold(0.0, |a, (_, v)| a + *v)
                    })
                    .unwrap_or(0.0)
            }
        };
        let damage_stats = stats_at(skill);
        let mut type_name = skill.type_name.clone();
        let mut duration = at(skill, self.refs.skill_active_duration);
        let mut icd = at(skill, self.refs.cooldown);
        let mut buff_stats = Vec::new();
        // `parse_skill` strips the `buffSkillName` link, so the payload
        // record resolves through the grant db's buff table.
        if let Some(buff) = self
            .items
            .grants
            .buff_paths
            .get(&grant.skill)
            .and_then(|p| self.items.grants.skill(p))
        {
            buff_stats = stats_at(buff);
            type_name = buff.type_name.clone();
            let bdur = at(buff, self.refs.skill_active_duration);
            if bdur > 0.0 {
                duration = bdur;
            }
            let bicd = at(buff, self.refs.cooldown);
            if bicd > 0.0 {
                icd = bicd;
            }
        }
        let has_damage = self
            .items
            .grants
            .damage_flags
            .get(&grant.skill)
            .copied()
            .unwrap_or_else(|| {
                type_name.starts_with("Skill_Attack") || type_name.starts_with("Skill_Targeted")
            });
        Some(ProcSkill {
            skill: grant.skill.clone(),
            trigger,
            chance,
            icd,
            duration,
            buff_stats,
            damage_stats,
            type_name,
            has_damage,
            level,
        })
    }

    /// The per-grant user report: record,
    /// mechanic, expected relevance, and the evaluated state — evaluated,
    /// approximate with the documented rate assumption, or unsupported
    /// with the precise reason. `outcomes` carries the trigger-stream
    /// scheduler's numbers for the auto-cast grants (empty when none were
    /// scheduled).
    pub fn grant_reports(
        &self,
        build: &Build,
        rotation: bool,
        outcomes: &crate::procstream::ProcStreamOutcomes,
    ) -> Vec<GrantReport> {
        let main_is_wps = build
            .main_skill
            .as_deref()
            .and_then(|p| self.find_action_skill(p))
            .map(|s| {
                s.type_name.starts_with("Skill_WeaponPool")
                    || s.type_name.starts_with("Skill_WPAttack")
            })
            .unwrap_or(false);
        self.resolved_grants(build)
            .into_iter()
            .map(|grant| {
                let skill = self.items.grants.skill(&grant.skill);
                let mechanic = match grant.class {
                    GrantClass::AutoProc => format!(
                        "auto-cast proc ({})",
                        grant
                            .trigger
                            .map(|t| t.label())
                            .unwrap_or("unparsed trigger")
                    ),
                    GrantClass::Wps => {
                        "weapon-pool attack (fires on default weapon attacks)".to_string()
                    }
                    GrantClass::Toggle => "toggled buff (reserves energy while on)".to_string(),
                    GrantClass::Pressable => "pressable active skill".to_string(),
                    GrantClass::LowHealthBuff => {
                        "low-health trigger buff (inactive at full health)".to_string()
                    }
                    GrantClass::Passive => "permanent passive/buff".to_string(),
                    GrantClass::Other => gd_model::procs::family_label(
                        skill.map(|s| s.type_name.as_str()).unwrap_or(""),
                    )
                    .to_string(),
                };
                let relevance = skill
                    .map(|s| gd_model::procs::grant_relevance(s, grant.level, self.vocab))
                    .unwrap_or_else(|| "unknown".to_string());
                // A granted duration buff (`Skill_BuffSelfDuration`) is
                // native-equivalent twice: evaluated through the
                // uptime-weighted fold (never folded as always-on) AND
                // rotation-scheduled like the native castables list (the
                // native filter carries the same special case).
                let duration_buff = skill
                    .map(|s| s.type_name == "Skill_BuffSelfDuration")
                    .unwrap_or(false);
                let mechanic = if duration_buff {
                    "duration buff (folded at expected uptime \
                     min(1, duration/(cooldown+cast)); rotation-scheduled)"
                        .to_string()
                } else {
                    mechanic
                };
                let reason = match grant.class {
                    GrantClass::AutoProc => {
                        // The trigger-stream scheduler decides: a modeled
                        // stream reports its DPS (with the rate assumption
                        // when one drives the number), everything else its
                        // precise gap.
                        let trigger = grant.trigger.unwrap_or(ProcTrigger::Other);
                        let grant_has_damage = self
                            .items
                            .grants
                            .damage_flags
                            .get(&grant.skill)
                            .copied()
                            .unwrap_or(false);
                        match outcomes.dps.get(&grant.skill).copied() {
                            Some(dps) => {
                                let status = match outcomes.approximations.get(&grant.skill) {
                                    Some(note) => {
                                        gd_model::procs::GrantStatus::Approximate(note.clone())
                                    }
                                    None => gd_model::procs::GrantStatus::Evaluated,
                                };
                                return GrantReport {
                                    record: grant.skill.clone(),
                                    source: grant.source.clone(),
                                    level: grant.level,
                                    mechanic,
                                    relevance,
                                    status,
                                    proc_dps: (dps > 0.0 && grant_has_damage).then_some(dps as f32),
                                };
                            }
                            None => {
                                let reason = if !rotation && trigger == ProcTrigger::OnCastBuff {
                                    "on-buff-cast trigger: static evaluation schedules \
                                     no buff casts; rotation mode binds the buff-cast \
                                     stream"
                                        .to_string()
                                } else {
                                    trigger
                                        .unsupported_reason()
                                        .map(str::to_string)
                                        .unwrap_or_else(|| {
                                            format!(
                                                "{} trigger: no scheduled stream",
                                                grant
                                                    .trigger
                                                    .map(|t| t.label())
                                                    .unwrap_or("unparsed")
                                            )
                                        })
                                };
                                gd_model::procs::GrantStatus::Unsupported(reason)
                            }
                        }
                    }
                    GrantClass::Wps => {
                        // A weapon-pool main already evaluates the whole pool
                        // (grants included) inside the attack-mix path.
                        if main_is_wps {
                            return GrantReport {
                                record: grant.skill.clone(),
                                source: grant.source.clone(),
                                level: grant.level,
                                mechanic,
                                relevance,
                                status: gd_model::procs::GrantStatus::Evaluated,
                                proc_dps: None,
                            };
                        }
                        let reason = match &outcomes.filler {
                            // The filler stream rolls the
                            // weapon-pool chances on every idle-window swing;
                            // grants in the mix report their share next to the
                            // cadence assumption that produced it.
                            Some(filler) => match filler.dps_by_grant.get(&grant.skill) {
                                Some(dps) => {
                                    let (status, proc_dps) =
                                        if filler.attacks_per_sec == 0.0 && *dps == 0.0 {
                                            (gd_model::procs::GrantStatus::Evaluated, Some(0.0))
                                        } else if filler.attacks_per_sec > 0.0 {
                                            (
                                                gd_model::procs::GrantStatus::Approximate(format!(
                                                    "cadence assumption: {:.3} default attacks/s \
                                                     across the simulated idle windows; each swing \
                                                     rolls the weapon-pool chances ({})",
                                                    filler.attacks_per_sec, filler.assumption
                                                )),
                                                (*dps > 0.0).then_some(*dps as f32),
                                            )
                                        } else {
                                            (
                                                gd_model::procs::GrantStatus::Unsupported(
                                                    "filler outcome has damage without a valid \
                                                     executed attack rate"
                                                        .to_string(),
                                                ),
                                                None,
                                            )
                                        };
                                    return GrantReport {
                                        record: grant.skill.clone(),
                                        source: grant.source.clone(),
                                        level: grant.level,
                                        mechanic,
                                        relevance,
                                        status,
                                        proc_dps,
                                    };
                                }
                                None => Self::wps_unsupported_reason(rotation, true),
                            },
                            None => Self::wps_unsupported_reason(rotation, false),
                        };
                        gd_model::procs::GrantStatus::Unsupported(reason)
                    }
                    GrantClass::Toggle | GrantClass::Passive | GrantClass::Pressable => {
                        gd_model::procs::GrantStatus::Evaluated
                    }
                    GrantClass::LowHealthBuff => gd_model::procs::GrantStatus::Evaluated,
                    GrantClass::Other => gd_model::procs::GrantStatus::Unsupported(
                        "no native-equivalent class; stats not folded".to_string(),
                    ),
                };
                // The duration-buff schedule parity has no unsupported state:
                // the fold already counts the buff always-on and the rotation
                // schedules it like the native castables list.
                let status = if duration_buff {
                    gd_model::procs::GrantStatus::Evaluated
                } else {
                    reason
                };
                GrantReport {
                    record: grant.skill.clone(),
                    source: grant.source.clone(),
                    level: grant.level,
                    mechanic,
                    relevance,
                    status,
                    proc_dps: None,
                }
            })
            .collect()
    }

    /// Granted pressables and toggles under the deprecated `--actives`
    /// semantics (the game puts them on the button bar exactly like native
    /// actives).
    pub fn grant_active_count(&self, build: &Build) -> u16 {
        self.grant_button_metrics(build).legacy_active_count
    }

    /// The button-burden block of the build's granted pressables and toggles:
    /// item-granted actives are buttons in-game, so they enter the
    /// same metrics as native actives. Granted duration buffs
    /// (`Skill_BuffSelfDuration`) count like the native castables list counts
    /// them (a Rotation-class button).
    pub fn grant_button_metrics(&self, build: &Build) -> gd_model::skills::ButtonMetrics {
        let skills: Vec<&Skill> = self
            .resolved_grants(build)
            .iter()
            .filter(|g| {
                matches!(g.class, GrantClass::Pressable | GrantClass::Toggle)
                    || self
                        .items
                        .grants
                        .skill(&g.skill)
                        .is_some_and(|s| s.type_name == "Skill_BuffSelfDuration")
            })
            .filter_map(|g| self.items.grants.skill(&g.skill))
            .collect();
        gd_model::skills::count_button_metrics_for(&skills, None)
    }

    /// Item skill modifiers equipped anywhere in the build whose target is
    /// part of the selected main skill's scope. This includes base gear,
    /// affixes, components, augments, and the selected relic completion bonus.
    fn equipped_skill_modifiers<'b>(
        &'b self,
        build: &Build,
        in_scope: &[&str],
    ) -> Vec<&'b ItemSkillModifier> {
        let mut out = Vec::new();
        let mut collect = |item: &'b Item| {
            out.extend(
                item.skill_modifiers
                    .iter()
                    .filter(|modifier| in_scope.contains(&modifier.modified_skill.as_str())),
            );
        };
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                collect(item);
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    collect(affix);
                }
            }
            if let Some(path) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(path)
            {
                collect(affix);
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(augment) = self.find_augment(path)
            {
                collect(augment);
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(component) = self.find_component(path)
            {
                collect(component);
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path)
        {
            collect(bonus);
        }
        for (set_path, count) in self.set_piece_counts(build) {
            let Some(set) = self.sets.get(set_path) else {
                continue;
            };
            let tier = (count as usize).saturating_sub(1);
            if let Some(modifiers) = set.skill_modifiers.get(tier) {
                out.extend(
                    modifiers
                        .iter()
                        .filter(|modifier| in_scope.contains(&modifier.modified_skill.as_str())),
                );
            }
        }
        out
    }

    /// Equipped piece count per set record path. A piece is matched to a set
    /// via the set's member list (an item belongs to a set iff its record path
    /// appears in that set's `members`), so sets are counted exactly once each.
    /// Set piece counts in deterministic slot order. The Vec replaces a
    /// per-call SipHash map on the fold hot path; keys borrow from
    /// `self.item_sets`.
    pub(crate) fn set_piece_counts(&self, build: &Build) -> Vec<(&str, u32)> {
        let mut counts: Vec<(&str, u32)> = Vec::new();
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(sets) = self.item_sets.get(path) {
                for sp in sets {
                    if let Some(entry) = counts.iter_mut().find(|(k, _)| *k == sp.as_str()) {
                        entry.1 += 1;
                    } else {
                        counts.push((sp.as_str(), 1));
                    }
                }
            }
        }
        counts
    }

    /// Fold each equipped set's per-piece-count bonus into `base`, exactly
    /// once per set (not per piece). `stats[i]` is the bonus at `i + 1` pieces.
    pub fn fold_sets(&self, base: &mut [f32], min_only: &mut [f32], build: &Build) {
        for (set_path, count) in self.set_piece_counts(build) {
            let Some(rec) = self.sets.get(set_path) else {
                continue;
            };
            if let Some(stats) = rec.stats.get((count as usize).saturating_sub(1)) {
                let routing = self.bonus_routing(stats);
                for &(i, v) in stats {
                    if routing.is_stream_entry(i) {
                        continue;
                    }
                    base[i as usize] += v;
                }
                let filtered: Vec<SparseStat> = stats
                    .iter()
                    .copied()
                    .filter(|&(i, _)| !routing.is_stream_entry(i))
                    .collect();
                self.accumulate_min_only(min_only, &filtered, None);
                if crate::build::dbg_enabled() {
                    let mut line = format!("DEBUG set {set_path} count {count} [");
                    for (i, v) in stats {
                        let n = self.vocab.name(*i);
                        if n == "characterLifeRegen"
                            || n == "characterLifeRegenModifier"
                            || n == "characterDefensiveAbility"
                            || n == "characterOffensiveAbility"
                            || n == "characterAttackSpeedModifier"
                            || n == "characterSpellCastSpeedModifier"
                        {
                            line.push_str(&format!(" {}:{}", n, v));
                        }
                    }
                    if !line.ends_with('[') {
                        println!("{line}]");
                    }
                }
            }
        }
        // Set-tier granted toggle/passive skills fold with their set bonus
        // (the gear-source grants fold inside `fold_gear`).
        self.fold_granted_stats(base, min_only, build, true);
    }

    /// Evaluate the build: sheet + main-skill DPS (sheet-grade).
    /// Evaluate from a pre-folded dense base (no folding) — used by the
    /// beam search for per-candidate scoring.
    pub fn score(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        enemy_resist: &[f32; N_TYPES],
        combat_stats: &[SparseStat],
    ) -> BuildResult {
        self.score_prepared(build, base, min_only, enemy_resist, combat_stats)
    }

    pub(crate) fn score_prepared(
        &self,
        build: &Build,
        base: &[f32],
        min_only: &[f32],

        enemy_resist: &[f32; N_TYPES],
        combat_stats: &[SparseStat],
    ) -> BuildResult {
        self.score_target_prepared(
            build,
            base,
            min_only,
            &TargetProfile::from_resists(enemy_resist),
            combat_stats,
        )
    }

    /// Score against an explicit target profile (resists + DA + armor).
    ///
    /// The fast beam-search path feeds a pre-folded `base` (which does not
    /// include set bonuses), so it also excludes set conversions here to keep
    /// the two consistent.
    ///
    /// Results are served from the score cache when the identical
    /// (build, target, base, combat) combination was scored before; the
    /// stored base is compared exactly before a hit is served.
    pub fn score_target(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        target: &TargetProfile,
        combat_stats: &[SparseStat],
    ) -> BuildResult {
        self.score_target_prepared(build, base, min_only, target, combat_stats)
    }

    pub(crate) fn score_target_prepared(
        &self,
        build: &Build,
        base: &[f32],
        min_only: &[f32],

        target: &TargetProfile,
        combat_stats: &[SparseStat],
    ) -> BuildResult {
        self.cache.record_fast_evaluator_request();
        if !self.cache.is_enabled() {
            let prepared = self.prepare_gear_bonuses(build);
            // The disabled-cache arm pays one signature walk for the plan
            // key only when the credit is on.
            let plan_hash = self.proc_credit_plan_hash(build);
            let mut scratch = Vec::new();
            return self.score_target_inner_prepared(
                &prepared,
                base,
                min_only,
                target,
                combat_stats,
                false,
                &mut scratch,
                plan_hash,
            );
        }
        let (sig, build_hash) = self.build_sig_and_hash(build);
        let identity = self.eval_identity();
        let roll = self.roll_cache_key(build, &identity);
        let key = crate::cache::ScoreKey {
            build: build_hash,
            combat: crate::hashes::hash_sparse(1, combat_stats),
            target: crate::hashes::hash_target(target),
            flag: false,
            proc_credit: self.cache.proc_credit_enabled(),
            roll,
            semantics: identity.semantics_key(),
        };
        // Lazy: the snapshot is resolved only inside the miss closure, so a
        // cache hit pays no prepare.
        let results = self
            .cache
            .score_get_or(&key, &identity, base, &sig, combat_stats, || {
                let prepared = self.prepare_gear_bonuses(build);
                let mut scratch = Vec::new();
                Arc::new(vec![self.score_target_inner_prepared(
                    &prepared,
                    base,
                    min_only,
                    target,
                    combat_stats,
                    false,
                    &mut scratch,
                    build_hash,
                )])
            });
        results[0].clone()
    }

    /// Fast score for a base that already has exact set stat tiers folded.
    /// Unlike [`score_target`](Self::score_target), this also applies the
    /// equipped set's current conversion tier. Results are served from the
    /// score cache exactly like [`score_target`](Self::score_target).
    pub fn score_target_with_sets(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        target: &TargetProfile,
        combat_stats: &[SparseStat],
        skill_scratch: &mut Vec<f32>,
    ) -> BuildResult {
        self.score_target_with_sets_prepared(
            build,
            base,
            min_only,
            target,
            combat_stats,
            skill_scratch,
        )
    }

    pub(crate) fn score_target_with_sets_prepared(
        &self,
        build: &Build,
        base: &[f32],
        min_only: &[f32],

        target: &TargetProfile,
        combat_stats: &[SparseStat],
        skill_scratch: &mut Vec<f32>,
    ) -> BuildResult {
        self.cache.record_fast_evaluator_request();
        if !self.cache.is_enabled() {
            let prepared = self.prepare_gear_bonuses(build);
            let plan_hash = self.proc_credit_plan_hash(build);
            return self.score_target_inner_prepared(
                &prepared,
                base,
                min_only,
                target,
                combat_stats,
                true,
                skill_scratch,
                plan_hash,
            );
        }
        let (sig, build_hash) = self.build_sig_and_hash(build);
        let identity = self.eval_identity();
        let roll = self.roll_cache_key(build, &identity);
        let key = crate::cache::ScoreKey {
            build: build_hash,
            combat: crate::hashes::hash_sparse(1, combat_stats),
            target: crate::hashes::hash_target(target),
            flag: true,
            proc_credit: self.cache.proc_credit_enabled(),
            roll,
            semantics: identity.semantics_key(),
        };
        // Lazy: the snapshot is resolved only inside the miss closure, so a
        // cache hit pays no prepare.
        let results = self
            .cache
            .score_get_or(&key, &identity, base, &sig, combat_stats, || {
                let prepared = self.prepare_gear_bonuses(build);
                Arc::new(vec![self.score_target_inner_prepared(
                    &prepared,
                    base,
                    min_only,
                    target,
                    combat_stats,
                    true,
                    skill_scratch,
                    build_hash,
                )])
            });
        results[0].clone()
    }

    /// Fast multi-target score: a pre-folded base with exact set stat tiers
    /// folded, one result per target. All targets share the single scratch
    /// buffer (each call rebuilds its overlay). Used by the gear beam when an
    /// ensemble objective is configured. Results are served from the
    /// score cache exactly like [`score_target`](Self::score_target).
    pub fn score_targets_with_sets(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        targets: &[TargetProfile],
        combat_stats: &[SparseStat],
        skill_scratch: &mut Vec<f32>,
    ) -> Vec<BuildResult> {
        self.score_targets_with_sets_prepared(
            build,
            base,
            min_only,
            targets,
            combat_stats,
            skill_scratch,
        )
    }

    pub(crate) fn score_targets_with_sets_prepared(
        &self,
        build: &Build,
        base: &[f32],
        min_only: &[f32],

        targets: &[TargetProfile],
        combat_stats: &[SparseStat],
        skill_scratch: &mut Vec<f32>,
    ) -> Vec<BuildResult> {
        self.cache.record_fast_evaluator_request();
        if targets.is_empty() {
            return Vec::new();
        }
        if !self.cache.is_enabled() {
            let prepared = self.prepare_gear_bonuses(build);
            let plan_hash = self.proc_credit_plan_hash(build);
            return targets
                .iter()
                .map(|t| {
                    self.score_target_inner_prepared(
                        &prepared,
                        base,
                        min_only,
                        t,
                        combat_stats,
                        true,
                        skill_scratch,
                        plan_hash,
                    )
                })
                .collect();
        }
        let (sig, build_hash) = self.build_sig_and_hash(build);
        let identity = self.eval_identity();
        let roll = self.roll_cache_key(build, &identity);
        let key = crate::cache::ScoreKey {
            build: build_hash,
            combat: crate::hashes::hash_sparse(1, combat_stats),
            target: crate::hashes::hash_targets(targets),
            flag: true,
            proc_credit: self.cache.proc_credit_enabled(),
            roll,
            semantics: identity.semantics_key(),
        };
        // Lazy: the snapshot is resolved only inside the miss closure, so a
        // cache hit pays no prepare.
        let results = self
            .cache
            .score_get_or(&key, &identity, base, &sig, combat_stats, || {
                let prepared = self.prepare_gear_bonuses(build);
                Arc::new(
                    targets
                        .iter()
                        .map(|t| {
                            self.score_target_inner_prepared(
                                &prepared,
                                base,
                                min_only,
                                t,
                                combat_stats,
                                true,
                                skill_scratch,
                                build_hash,
                            )
                        })
                        .collect(),
                )
            });
        (*results).clone()
    }

    /// The score-path proc credit memo key: the canonical whole-build hash
    /// when the credit is enabled (the wrappers usually computed it already
    /// and pass it straight through), zero otherwise. The disabled-cache
    /// arms use this so a disabled cache never pays the signature walk
    /// for a disabled credit.
    fn proc_credit_plan_hash(&self, build: &Build) -> u64 {
        if self.cache.proc_credit_enabled() {
            self.build_hash(build)
        } else {
            0
        }
    }

    /// Apply the equipped-weapon ratio to the displayed attack-speed percent.
    /// Called after the DPS pipeline so the rate/APS math keeps the unarmed
    /// (factor-free) value.
    pub fn apply_attack_speed_display(&self, sheet: &mut Sheet, build: &Build) {
        let weapon = |slot: Slot| {
            build
                .gear
                .items
                .get(&slot)
                .and_then(|p| self.items.by_path.get(p))
                .and_then(|&id| self.items.items.get(id as usize))
                .filter(|i| i.attack_speed_tag.is_some())
                .map(|i| damage::WeaponSpeedInput {
                    ranged: i.type_name.to_ascii_lowercase().contains("ranged"),
                    base_speed_offset: i.base_attack_speed,
                })
        };
        let factor =
            damage::displayed_attack_speed_factor(weapon(Slot::MainHand), weapon(Slot::OffHand));
        if (factor - 1.0).abs() > 1e-4 {
            sheet.attack_speed_pct = (sheet.attack_speed_pct * factor)
                .round()
                .min(sheet.attack_speed_cap_pct);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn score_target_inner_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],

        target: &TargetProfile,
        combat_stats: &[SparseStat],
        include_set_conversions: bool,
        skill_scratch: &mut Vec<f32>,
        plan_hash: u64,
    ) -> BuildResult {
        let build = prepared.build();
        let _score_timing = self
            .cache
            .timing_guard(crate::cache::TimingPhase::FastScore);
        // The DPS pipeline consumes the unarmed (factor-free) attack-speed
        // percent; the weapon ratio only shapes the displayed value, so it is
        // applied after the pipeline runs.
        let sheet = charsheet::compute_sheet_refs(base, &self.sheet_refs);
        // The raw base carries no timed self-buff stats
        // (the fold skips them), so every combat term here evaluates on a
        // copy weighted at the expected uptime. The display sheet, the
        // resist constraints, and the toggle reservation stay on the raw
        // base — unbuffed display, conservative constraints. Provenance rows
        // stay empty on this hot path (the same convention as `proc_buffs`).
        let timed_combat_owned: Option<(Vec<f32>, Vec<f32>)> = if self.has_timed_buffs(build) {
            let fold = self.timed_buff_fold_prepared(prepared);
            fold.has_stats().then(|| {
                let (mut b, mut m) = (base.to_vec(), min_only.to_vec());
                self.apply_timed_buff_fold(&fold, &mut b, &mut m);
                (b, m)
            })
        } else {
            None
        };
        let (eval_base, eval_min_only): (&[f32], &[f32]) = match &timed_combat_owned {
            Some((b, m)) => (b.as_slice(), m.as_slice()),
            None => (base, min_only),
        };
        let mut dps = 0.0;
        let sheet_dps = 0.0;
        let mut rate = None;
        let mut dmg_breakdown = [0.0; N_TYPES];
        let mut dot_breakdown = [0.0; N_TYPES];
        let mut dot_dps = 0.0;
        let mut per_hit = [0.0; N_TYPES];
        let mut ticks_per_sec = 0.0;
        let mut rata_damage = 0.0;
        let mut energy_cost_per_sec = 0.0;
        let mut energy_cost_per_use = 0.0;
        let mut main_skill_cooldown = 0.0;
        let charges = 0.0;
        let sheet_per_hit = 0.0;
        let mut reset_chance = 0.0;
        let mut cast_time = 0.0;
        let mut reset_chain_casts = 0.0;
        let mut main_skill_clear = ClearScore::default();
        let mut leech = LeechReport::default();
        let mut main_button: Option<(&Skill, f32)> = None;
        if let Some(skill_path) = build.main_skill.as_deref().or_else(|| {
            build
                .skills
                .points
                .iter()
                .max_by_key(|(_, v)| *v)
                .map(|(k, _)| k.as_str())
        }) && let Some(skill) = self.find_action_skill(skill_path)
        {
            let context = DpsContext {
                target,
                include_set_bonuses: include_set_conversions,
            };
            let result = self.main_skill_dps_inner_prepared(
                prepared,
                eval_base,
                eval_min_only,
                &sheet,
                skill,
                combat_stats,
                context,
                skill_scratch,
            );
            dps = result.dps;
            rate = Some(result.rate);
            dmg_breakdown = result.dmg_breakdown;
            dot_breakdown = result.dot_breakdown;
            dot_dps = result.dot_dps;
            per_hit = result.per_hit;
            ticks_per_sec = result.ticks_per_sec;
            rata_damage = result.rata_damage;
            energy_cost_per_sec = result.energy_cost_per_sec;
            energy_cost_per_use = result.energy_cost_per_use;
            main_skill_cooldown = result.cooldown;
            reset_chance = result.reset_chance;
            cast_time = result.cast_time;
            reset_chain_casts = result.reset_chain_casts;
            main_skill_clear = result.clear;
            leech = result.leech;
            main_button = Some((skill, result.rate));
        }
        let resists_ok = charsheet::CONSTRAINT_RESISTS
            .iter()
            .all(|&t| sheet.resists[t as usize] >= 80.0);
        let pets = if self.has_allocated_pets(build) {
            let rr = self.compute_rr_prepared(prepared, eval_base, target.freeze_eligible);
            self.pet_dps_inner_prepared(
                prepared,
                target,
                &rr,
                None,
                eval_base,
                include_set_conversions,
            )
        } else {
            Vec::new()
        };
        for pet in &pets {
            leech.add_exclusion(
                &pet.path,
                LeechDamageKind::Pet,
                pet.dps,
                "pet damage heals the pet, not the player",
            );
        }

        // Closed-form trigger-stream proc credit for the SEARCH score
        // path. The fold path (`evaluate_targets_fold`) stays the exact
        // final/front number; this approximate credit lets discovery
        // rankings see proc-heavy engines (devotion stars, auto-cast item
        // grants) that the per-candidate pipeline cannot afford to schedule.
        // λ source mirrors `static_term`; the cached plan keeps the
        // per-eval cost a key compare plus arithmetic. `--no-proc-credit`
        // (or `set_proc_credit_enabled(false)`) restores pre-change scores
        // bit-for-bit. Reported APPROXIMATE by construction; no report rows,
        // no leech terms, and payload windows stay fold-path-only.
        if self.cache.proc_credit_enabled() && plan_hash != 0 {
            let plan = crate::proccredit::cached_plan_prepared(prepared, plan_hash);
            dps += crate::proccredit::proc_credit_dps(
                self,
                &plan,
                target,
                base,
                &sheet,
                rate.unwrap_or(0.0),
                &dmg_breakdown,
            ) as f32;
        }
        let mut sheet = sheet;
        self.apply_attack_speed_display(&mut sheet, build);
        let metrics = gd_model::skills::count_button_metrics(build, self.trees, main_button)
            .merged_with(&self.grant_button_metrics(build));
        BuildResult {
            sheet,
            dps,
            sheet_dps,
            rate: rate.unwrap_or(1.5),
            sheet_rate: rate.unwrap_or(1.5),
            charges,
            sheet_per_hit,
            dmg_breakdown,
            dot_breakdown,
            dot_dps,
            per_hit,
            ticks_per_sec,
            rata_damage,
            pets,
            skill_points: 0,
            devotion_points: 0,
            energy_cost_per_sec,
            energy_cost_per_use,
            energy_reserved: self.toggle_reserved_prepared(prepared, base),
            proc_buffs: Vec::new(),
            timed_buffs: Vec::new(),
            main_skill_cooldown,
            reset_chance,
            cast_time,
            reset_chain_casts,
            active_skills: metrics.legacy_active_count,
            metrics,
            resists_ok,
            clear: main_skill_clear,
            rotation: None,
            leech,
            grants: Vec::new(),
        }
    }

    pub fn evaluate(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        enemy_resist: &[f32; N_TYPES],
        cfg: &CharConfig,
    ) -> BuildResult {
        self.evaluate_prepared(build, main_skill, enemy_resist, cfg)
    }

    pub(crate) fn evaluate_prepared(
        &self,
        build: &Build,

        main_skill: Option<&str>,
        enemy_resist: &[f32; N_TYPES],
        cfg: &CharConfig,
    ) -> BuildResult {
        self.evaluate_target_prepared(
            build,
            main_skill,
            &TargetProfile::from_resists(enemy_resist),
            cfg,
        )
    }

    /// Full evaluation against an explicit target profile (resists + DA +
    /// armor). Folds equipment set bonuses exactly once per equipped set
    /// according to the piece count, including set conversions.
    pub fn evaluate_target(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        target: &TargetProfile,
        cfg: &CharConfig,
    ) -> BuildResult {
        self.evaluate_target_prepared(build, main_skill, target, cfg)
    }

    pub(crate) fn evaluate_target_prepared(
        &self,
        build: &Build,

        main_skill: Option<&str>,
        target: &TargetProfile,
        cfg: &CharConfig,
    ) -> BuildResult {
        let mut results = self.evaluate_targets_prepared(build, main_skill, &[*target], cfg);
        results.pop().unwrap()
    }

    /// Full evaluation against a list of target profiles with a single stat
    /// fold: the character/gear/set/skill/devotion folds run once and the
    /// per-target DPS pipeline runs once per profile. The ensemble objective
    /// uses this so an 8-profile evaluation costs one fold plus eight
    /// DPS passes, not eight full folds. Results are in `targets` order; the
    /// sheet/energy fields are target-independent and identical in every
    /// result.
    ///
    /// Results are served from the fold cache when the identical
    /// (build, main skill, target list, character config, evaluation
    /// identity) was evaluated before; the canonical build signature and
    /// the evaluation identity are compared exactly before a hit is served.
    pub fn evaluate_targets(
        &self,
        build: &Build,
        main_skill: Option<&str>,
        targets: &[TargetProfile],
        cfg: &CharConfig,
    ) -> Vec<BuildResult> {
        self.evaluate_targets_prepared(build, main_skill, targets, cfg)
    }

    pub(crate) fn evaluate_targets_prepared(
        &self,
        build: &Build,

        main_skill: Option<&str>,
        targets: &[TargetProfile],
        cfg: &CharConfig,
    ) -> Vec<BuildResult> {
        self.cache.record_full_evaluator_request();
        if targets.is_empty() {
            return Vec::new();
        }
        if !self.cache.is_enabled() {
            let prepared = self.prepare_gear_bonuses(build);
            return self.evaluate_targets_fold_prepared(&prepared, main_skill, targets, cfg);
        }
        let (sig, build_hash) = self.build_sig_and_hash(build);
        let identity = self.eval_identity();
        let roll = self.roll_cache_key(build, &identity);
        let key = crate::cache::FoldKey {
            build: build_hash,
            main_skill: self.main_skill_hash(main_skill),
            target: crate::hashes::hash_targets(targets),
            cfg: self.cfg_hash(cfg),
            roll,
            semantics: identity.semantics_key(),
        };
        // Lazy: the snapshot is resolved only inside the miss closure, so a
        // cache hit pays no prepare.
        let results = self.cache.fold_get_or(&key, &identity, &sig, || {
            let prepared = self.prepare_gear_bonuses(build);
            Arc::new(self.evaluate_targets_fold_prepared(&prepared, main_skill, targets, cfg))
        });
        (*results).clone()
    }

    /// Imported candidate rows carry their seeds on the Build sidecar. Fold
    /// and score cache keys must include those resolved rolls even when the
    /// long-lived evaluator identity still represents the session baseline.
    fn roll_cache_key(&self, build: &Build, identity: &crate::cache::EvalIdentity) -> u64 {
        if self.roll_mode == gd_model::rolls::RollMode::Imported && !build.rolls.is_empty() {
            if let Ok(rolls) =
                gd_model::build_spec::imported_slot_rolls(self.items, self.vocab, build)
            {
                return crate::hashes::roll_identity_hash(self.roll_mode, &rolls);
            }
        }
        identity.roll_key()
    }

    /// The uncached body of [`evaluate_targets`](Self::evaluate_targets):
    /// the single stat fold plus one DPS pass per target profile.

    fn evaluate_targets_fold_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,

        main_skill: Option<&str>,
        targets: &[TargetProfile],
        cfg: &CharConfig,
    ) -> Vec<BuildResult> {
        let build = prepared.build();
        let _fold_timing = self
            .cache
            .timing_guard(crate::cache::TimingPhase::StaticFold);
        let mut base = vec![0.0; self.vocab.len()];
        let mut min_only = vec![0.0; self.vocab.len()];
        charsheet::fold_character(&mut base, self.vocab, cfg);
        // Gear first so its +skill bonuses apply when folding the skills.
        self.fold_gear(&mut base, &mut min_only, build);
        // Set bonuses (by equipped piece count) fold once per set; their
        // conversions are applied in the DPS pipeline below.
        self.fold_sets(&mut base, &mut min_only, build);
        let skill_fold = self.fold_skills_scoped_prepared(prepared, &mut base, &mut min_only);
        let skill_points = skill_fold.points_spent;
        let devotion_points = self.fold_devotions(&mut base, &mut min_only, build);
        if crate::build::dbg_enabled() {
            for name in [
                "characterLifeRegen",
                "characterLifeRegenModifier",
                "characterDefensiveAbility",
                "characterOffensiveAbility",
                "characterAttackSpeedModifier",
                "characterSpellCastSpeedModifier",
                "characterTotalSpeedModifier",
            ] {
                if let Some(i) = self.vocab.get(name) {
                    println!("DEBUG afterdev {name} = {}", base[i as usize]);
                }
            }
        }
        let sheet = charsheet::compute_sheet_refs(&base, &self.sheet_refs);

        if crate::build::dbg_enabled() {
            let mut life_stats: Vec<(&str, f32)> = base
                .iter()
                .enumerate()
                .filter(|(_, v)| v.abs() > 0.01)
                .map(|(i, v)| (self.vocab.name(i as u16), *v))
                .filter(|(n, _)| n.contains("Life") || n.contains("ife"))
                .collect();
            life_stats.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap());
            for (n, v) in life_stats.iter().take(15) {
                println!("DEBUG {n} = {v}");
            }
        }

        let resists_ok = charsheet::CONSTRAINT_RESISTS
            .iter()
            .all(|&t| sheet.resists[t as usize] >= 80.0);
        let energy_reserved = self.toggle_reserved_prepared(prepared, &base);
        let active_skills = gd_model::skills::count_active_skills(build, self.trees)
            + self.grant_active_count(build);
        let mut sheet = sheet;
        self.apply_attack_speed_display(&mut sheet, build);

        let skill = main_skill.and_then(|p| self.find_action_skill(p));
        drop(_fold_timing);
        let _score_timing = self
            .cache
            .timing_guard(crate::cache::TimingPhase::StaticScore);
        targets
            .iter()
            .map(|target| {
                let mut dps = 0.0;
                let mut sheet_dps = 0.0;
                let mut rate = None;
                let mut dmg_breakdown = [0.0; N_TYPES];
                let mut dot_breakdown = [0.0; N_TYPES];
                let mut dot_dps = 0.0;
                let mut per_hit = [0.0; N_TYPES];
                let mut ticks_per_sec = 0.0;
                let mut rata_damage = 0.0;
                let mut energy_cost_per_sec = 0.0;
                let mut energy_cost_per_use = 0.0;
                let mut main_skill_cooldown = 0.0;
                let mut charges = 0.0;
                let mut sheet_per_hit = 0.0;
                let mut reset_chance = 0.0;
                let mut cast_time = 0.0;
                let mut reset_chain_casts = 0.0;
                let mut main_skill_clear = ClearScore::default();
                let mut leech = LeechReport::default();
                // The first pass runs on the raw
                // base so the fold's uptimes ride on the achieved isolated
                // rate; when any
                // modeled proc carries a stat window, every DPS term below
                // recomputes on the uptime-weighted combat base.
                // The raw base is genuinely
                // unbuffed — timed self-buffs never fold into it. Their
                // expected-uptime contribution merges first, then the proc
                // payload fold stacks on top of it.
                let mut result = if let Some(skill) = skill {
                    Some(self.main_skill_dps_prepared(
                        prepared,
                        &base,
                        &min_only,
                        &sheet,
                        skill,
                        &skill_fold.combat_stats,
                        DpsContext {
                            target,
                            include_set_bonuses: true,
                        },
                    ))
                } else {
                    None
                };
                let raw_rate = result.as_ref().map(|r| r.rate).unwrap_or(0.0);
                let buff_fold = self.static_buff_fold(build, target, &sheet, raw_rate as f64);
                let timed_buffs_owned = if self.has_timed_buffs(build) {
                    let fold = self.timed_buff_fold_prepared(prepared);
                    fold.has_stats().then_some(fold)
                } else {
                    None
                };
                let mut combat_owned: Option<(Vec<f32>, Vec<f32>)> = None;
                if let Some(timed) = &timed_buffs_owned {
                    let mut b = base.clone();
                    let mut m = min_only.clone();
                    self.apply_timed_buff_fold(timed, &mut b, &mut m);
                    combat_owned = Some((b, m));
                }
                if buff_fold.has_stats() {
                    let (b, m) = match &combat_owned {
                        Some((b, m)) => buff_fold.combat_vectors(b, m),
                        None => buff_fold.combat_vectors(&base, &min_only),
                    };
                    combat_owned = Some((b, m));
                }
                if combat_owned.is_some()
                    && let (Some(skill), Some((cb, cm))) = (skill, combat_owned.as_ref())
                {
                    result = Some(self.main_skill_dps_prepared(
                        prepared,
                        cb,
                        cm,
                        &sheet,
                        skill,
                        &skill_fold.combat_stats,
                        DpsContext {
                            target,
                            include_set_bonuses: true,
                        },
                    ));
                }
                let (combat_base_ref, combat_min_ref): (&[f32], &[f32]) = match &combat_owned {
                    Some((b, m)) => (b.as_slice(), m.as_slice()),
                    None => (&base, &min_only),
                };
                // The stream scheduler's crit/rate rolls read the same
                // combat-consistent sheet the weighted pipeline sees.
                let combat_sheet_owned;
                let combat_sheet: &gd_model::charsheet::Sheet = if combat_owned.is_some() {
                    combat_sheet_owned =
                        charsheet::compute_sheet_refs(combat_base_ref, &self.sheet_refs);
                    &combat_sheet_owned
                } else {
                    &sheet
                };
                let proc_buffs = self.buff_fold_report(
                    &buff_fold,
                    false,
                    "static mode: uptime from the documented default rates \
                     (main skill's isolated rate / default encounter)",
                );
                if let Some(r) = &result {
                    dps = r.dps;
                    sheet_dps = r.sheet_dps;
                    rate = Some(r.rate);
                    dmg_breakdown = r.dmg_breakdown;
                    dot_breakdown = r.dot_breakdown;
                    dot_dps = r.dot_dps;
                    per_hit = r.per_hit;
                    ticks_per_sec = r.ticks_per_sec;
                    rata_damage = r.rata_damage;
                    energy_cost_per_sec = r.energy_cost_per_sec;
                    energy_cost_per_use = r.energy_cost_per_use;
                    main_skill_cooldown = r.cooldown;
                    charges = r.charges;
                    sheet_per_hit = r.sheet_per_hit;
                    reset_chance = r.reset_chance;
                    cast_time = r.cast_time;
                    reset_chain_casts = r.reset_chain_casts;
                    main_skill_clear = r.clear;
                    leech = r.leech.clone();
                }

                let pets = if self.has_allocated_pets(build) {
                    let rr =
                        self.compute_rr_prepared(prepared, combat_base_ref, target.freeze_eligible);
                    self.pet_dps_inner_prepared(prepared, target, &rr, None, combat_base_ref, true)
                } else {
                    Vec::new()
                };
                for pet in &pets {
                    leech.add_exclusion(
                        &pet.path,
                        LeechDamageKind::Pet,
                        pet.dps,
                        "pet damage heals the pet, not the player",
                    );
                }
                // Static evaluation schedules the
                // modeled auto-cast trigger streams (attack triggers on the
                // main skill's isolated rate; defensive triggers on the
                // documented encounter assumptions). Every assumption-driven
                // term is reported APPROXIMATE through the grant reports.
                // The streams evaluate on the buff-weighted combat
                // base so proc hits see the same conditional stats the main
                // pipeline does.
                let proc_summary = self.static_trigger_stream(
                    build,
                    target,
                    combat_base_ref,
                    combat_min_ref,
                    combat_sheet,
                    rate.unwrap_or(0.0),
                    &mut leech,
                );
                let dps = dps + proc_summary.total_dps as f32;
                self.add_unmodeled_item_skill_leech_exclusions(
                    build,
                    &mut leech,
                    false,
                    &proc_summary.grants,
                );
                let grant_reports = self.grant_reports(build, false, &proc_summary.grants);
                BuildResult {
                    sheet: sheet.clone(),
                    dps,
                    sheet_dps,
                    rate: rate.unwrap_or(1.5),
                    sheet_rate: rate.unwrap_or(1.5),
                    charges,
                    sheet_per_hit,
                    dmg_breakdown,
                    dot_breakdown,
                    dot_dps,
                    per_hit,
                    ticks_per_sec,
                    rata_damage,
                    pets,
                    skill_points,
                    devotion_points,
                    energy_cost_per_sec,
                    energy_cost_per_use,
                    energy_reserved,
                    main_skill_cooldown,
                    reset_chance,
                    cast_time,
                    reset_chain_casts,
                    active_skills,
                    metrics: gd_model::skills::count_button_metrics(
                        build,
                        self.trees,
                        skill.map(|s| (s, rate.unwrap_or(0.0))),
                    )
                    .merged_with(&self.grant_button_metrics(build)),
                    resists_ok,
                    clear: main_skill_clear,
                    rotation: None,
                    leech,
                    grants: grant_reports.clone(),
                    proc_buffs,
                    timed_buffs: timed_buffs_owned.map(|f| f.rows).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Sheet-grade DPS of the given skill with the current build.
    ///
    /// Outgoing hits use the character's OA against the target's DA for the
    /// crit roll, and the target's armor/absorption (never the player's sheet
    /// armor) for physical mitigation.
    #[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
    pub fn main_skill_dps(
        &self,
        base: &[f32],
        min_only: &[f32],
        _sheet: &Sheet,
        build: &Build,
        skill: &Skill,
        combat_stats: &[SparseStat],
        context: DpsContext<'_>,
    ) -> MainSkillDps {
        let prepared = self.prepare_gear_bonuses(build);
        self.main_skill_dps_prepared(
            &prepared,
            base,
            min_only,
            _sheet,
            skill,
            combat_stats,
            context,
        )
    }

    pub(crate) fn main_skill_dps_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],
        _sheet: &Sheet,

        skill: &Skill,
        combat_stats: &[SparseStat],
        context: DpsContext<'_>,
    ) -> MainSkillDps {
        let mut scratch = Vec::new();
        self.main_skill_dps_inner_prepared(
            prepared,
            base,
            min_only,
            _sheet,
            skill,
            combat_stats,
            context,
            &mut scratch,
        )
    }

    /// The hot-path core of [`main_skill_dps`]: the skill-side base overlay
    /// (`base` plus the evaluation-local stat deltas) is built into a
    /// caller-owned scratch buffer so the gear beam avoids a large allocation
    /// on every evaluation.
    #[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
    pub fn main_skill_dps_inner(
        &self,
        base: &[f32],
        min_only: &[f32],
        _sheet: &Sheet,
        build: &Build,
        skill: &Skill,
        combat_stats: &[SparseStat],
        context: DpsContext<'_>,
        skill_scratch: &mut Vec<f32>,
    ) -> MainSkillDps {
        let prepared = self.prepare_gear_bonuses(build);
        self.main_skill_dps_inner_prepared(
            &prepared,
            base,
            min_only,
            _sheet,
            skill,
            combat_stats,
            context,
            skill_scratch,
        )
    }

    pub(crate) fn main_skill_dps_inner_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],
        _sheet: &Sheet,

        skill: &Skill,
        combat_stats: &[SparseStat],
        context: DpsContext<'_>,
        skill_scratch: &mut Vec<f32>,
    ) -> MainSkillDps {
        let build = prepared.build();
        let folded_base = base;
        let inputs =
            self.collect_skill_inputs_prepared(prepared, base, skill, combat_stats, skill_scratch);
        let level = inputs.level;
        let main_skill_stats = inputs.main_skill_stats;
        // The base skill's own mana cost (modifier costs are separate
        // tooltip rows and, for charge skills, are not part of the per-use
        // cost — see the energy block below).
        let base_skill_cost = main_skill_stats
            .iter()
            .filter(|(i, _)| *i == self.refs.mana_cost)
            .map(|(_, v)| *v)
            .sum::<f32>()
            .max(0.0);
        let global_cooldown_reduction = if self.refs.cooldown_reduction == u16::MAX {
            0.0
        } else {
            base[self.refs.cooldown_reduction as usize]
        };
        let global_mana_cost_reduction = if self.refs.mana_cost_reduction == u16::MAX {
            0.0
        } else {
            base[self.refs.mana_cost_reduction as usize]
        };
        let base = skill_scratch.as_slice();
        let gear_convs = self.gear_conversions(build, context.include_set_bonuses);
        let sheet = charsheet::compute_sheet_refs(base, &self.sheet_refs);
        let r = &self.refs;

        let hit_result =
            self.compute_hit(base, min_only, &inputs, &gear_convs, build, level, skill);
        let stats = &inputs.stats;
        let hit = hit_result.hit;
        let rr = self.compute_rr_prepared(prepared, base, context.target.freeze_eligible);

        // The attack mix of a weapon-pool main skill: every allocated WPS at
        // its renormalized chance, the basic attack filling the remainder,
        // and the charged-finale hit every (chargeLevel + 1) attacks.
        let is_weapon_pool_main = matches!(
            skill.type_name.as_str(),
            "Skill_WeaponPool_BasicAttack"
                | "Skill_WeaponPool_ChargedFinale"
                | "Skill_WeaponPool_Default"
        ) || skill.type_name.starts_with("Skill_WPAttack");
        let attack_mix = if is_weapon_pool_main {
            self.compute_attack_mix_prepared(
                prepared,
                if skill.charged_finale_weight().is_some() {
                    folded_base
                } else {
                    base
                },
                min_only,
                skill,
                combat_stats,
                &gear_convs,
                level,
            )
        } else {
            Vec::new()
        };

        let mut final_per_type = [0.0; N_TYPES];
        let mut per_hit = [0.0; N_TYPES];
        let mut attack_mix_direct = Vec::with_capacity(attack_mix.len());
        let rata_pct = if skill.is_player_scaled_placement() {
            0.0
        } else {
            self.rata_pct(stats)
        };
        let mut rata_shares = [0.0; N_TYPES];
        if attack_mix.is_empty() {
            // The ordinary single-skill path: the main skill's hit is every
            // hit. RATA is real combat damage and stays in the product; the
            // sheet-mode per-hit below excludes it (the game's tooltip/DPS
            // line carries no retaliation term).
            let mut pre = hit;
            let mut rata_share = [0.0; N_TYPES];
            if rata_pct > 0.0 {
                let retal = self.compute_retaliation_prepared(prepared, base);
                for t in 0..N_TYPES {
                    rata_share[t] = retal[t] * rata_pct / 100.0;
                    pre[t] += rata_share[t];
                }
            }
            for t in 0..N_TYPES {
                let resist = damage::effective_resist(
                    context.target.resists[t],
                    rr.stack[t],
                    rr.reduced[t],
                    rr.flat[t],
                );
                let post_resist = pre[t] * (1.0 - resist);
                let mut d = post_resist;
                if t as u8 == damage::PHYS {
                    d *= damage::armor_factor_post_resist(
                        context.target.armor,
                        context.target.absorption / 100.0,
                        post_resist,
                    );
                }
                final_per_type[t] = d;
                per_hit[t] = pre[t];
                rata_share[t] *= hit_result.tooltip_mult[t] / hit_result.combat_mult[t];
            }
            rata_shares = rata_share;
        } else {
            for row in &attack_mix {
                let mut pre = row.hit;
                if row.rata_pct > 0.0 {
                    let retal = self.compute_retaliation_prepared(prepared, base);
                    for t in 0..N_TYPES {
                        pre[t] += retal[t] * row.rata_pct / 100.0;
                    }
                }
                let mut row_direct = 0.0f32;
                for t in 0..N_TYPES {
                    let resist = damage::effective_resist(
                        context.target.resists[t],
                        rr.stack[t],
                        rr.reduced[t],
                        rr.flat[t],
                    );
                    let post_resist = pre[t] * (1.0 - resist);
                    let mut d = post_resist * row.weight;
                    if t as u8 == damage::PHYS {
                        d *= damage::armor_factor_post_resist(
                            context.target.armor,
                            context.target.absorption / 100.0,
                            post_resist,
                        );
                    }
                    final_per_type[t] += d;
                    per_hit[t] += pre[t] * row.weight;
                    row_direct += d;
                }
                attack_mix_direct.push(row_direct);
            }
        }
        let rate_terms = self.compute_rate_prepared(
            prepared,
            &sheet,
            stats,
            skill,
            hit_result.is_weapon_skill,
            hit_result.base_aps,
            global_cooldown_reduction,
        );
        let cooldown = rate_terms.cooldown;
        let rate = rate_terms.rate;
        let reset_chance = rate_terms.reset_chance;
        let cast_time = rate_terms.cast_time;
        let reset_chain_casts = rate_terms.reset_chain_casts;

        let dot_rate = rate * skill.charged_finale_weight().unwrap_or(1.0);
        let mut dot_per_type = self.compute_dot(base, &inputs, dot_rate, context.target, &rr);
        if let Some((_, trauma)) = self.deadly_momentum_trauma(
            prepared,
            skill,
            base,
            rate,
            &attack_mix,
            context.target,
            &rr,
        ) {
            dot_per_type[damage::PHYS as usize] += trauma;
        }
        let mut total = 0.0;
        let mut dot_total = 0.0;
        for t in 0..N_TYPES {
            total += final_per_type[t];
            dot_total += dot_per_type[t];
        }

        // Outgoing crit roll: character OA against the target's DA, never the
        // character's own DA.
        let crit_mult = damage::crit_mult(sheet.oa, context.target.da, sheet.crit_damage_pct);
        let direct_dps = total * crit_mult * rate;
        let mut leech = if attack_mix.is_empty() {
            self.leech_report_for_direct_prepared(
                prepared,
                folded_base,
                &skill.path,
                LeechDamageKind::Skill,
                direct_dps,
                hit_result.weapon_effect_scale,
                &inputs.leech_sources,
            )
        } else {
            let mut report = LeechReport::default();
            for (row, post_target) in attack_mix.iter().zip(&attack_mix_direct) {
                let row_dps = post_target * crit_mult * rate;
                let row_report = self.leech_report_for_direct_prepared(
                    prepared,
                    folded_base,
                    &row.path,
                    LeechDamageKind::WeaponPoolSkill,
                    row_dps,
                    row.weapon_effect_scale,
                    &row.leech_sources,
                );
                report.merge(row_report);
            }
            report
        };
        if dot_total > 0.0 {
            leech.add_exclusion(
                &skill.path,
                LeechDamageKind::DamageOverTime,
                dot_total * crit_mult,
                "damage over time cannot trigger ADCTH",
            );
        }
        let raw_energy_cost = stats
            .iter()
            .filter(|(i, _)| *i == r.mana_cost)
            .map(|(_, v)| *v)
            .sum::<f32>()
            .max(0.0);
        let local_mana_cost_reduction: f32 = stats
            .iter()
            .filter(|(i, _)| *i == r.mana_cost_reduction || *i == r.mana_cost_reduction_modifier)
            .map(|(_, v)| *v)
            .sum();
        let channeled = Self::is_channeled_skill(skill);
        let reduced_cost = |cost: f32| {
            cost * (1.0 - local_mana_cost_reduction.clamp(0.0, 100.0) / 100.0)
                * (1.0 - global_mana_cost_reduction.clamp(0.0, 100.0) / 100.0)
        };
        let (energy_per_use, energy_per_sec) = if channeled {
            // Channeled skills drain per second: the skill's mana cost is the
            // per-second cost, and one tick consumes cost x tick interval.
            let tick = self.channel_tick(main_skill_stats).max(0.25);
            let per_sec = reduced_cost(raw_energy_cost);
            (per_sec * tick, per_sec)
        } else if skill.is_charge_skill {
            // Engine normalization at profile load (decompiled): charge
            // skills show per-use cost = base skill cost / base skill
            // cooldown, unreduced (their tooltip skips % reductions via the
            // skill flags; modifier costs are separate tooltip rows). The
            // fixture's Grenado tooltip (100 / 2.5 = 40) is the ground truth.
            let base_cooldown = if self.refs.cooldown == u16::MAX {
                1.0
            } else {
                main_skill_stats
                    .iter()
                    .filter(|(i, _)| *i == self.refs.cooldown)
                    .map(|(_, v)| *v)
                    .sum::<f32>()
                    .max(0.001)
            };
            (
                charge_skill_cost(base_skill_cost, base_cooldown),
                charge_skill_cost(base_skill_cost, base_cooldown) * rate,
            )
        } else {
            let cost = reduced_cost(raw_energy_cost);
            (cost, cost * rate)
        };
        let tick = if channeled {
            self.channel_tick(main_skill_stats)
        } else {
            0.0
        };
        let ticks_per_sec = if channeled && tick > 0.0 {
            1.0 / tick
        } else {
            0.0
        };
        // The clear score of the evaluated target's pack (0 on
        // single-target profiles and for non-multi-target skills).
        let clear = clear_model::clear_score(
            &self.combined_clear_meta(skill),
            &clear_model::Pack::from_target(context.target),
        );
        let mut sheet_total = 0.0;
        for t in 0..N_TYPES {
            sheet_total += hit_result.tooltip_hit[t] - rata_shares[t];
        }
        MainSkillDps {
            dps: direct_dps + dot_total * crit_mult,
            sheet_dps: sheet_total * rate,
            dmg_breakdown: final_per_type,
            dot_breakdown: dot_per_type,
            dot_dps: dot_total,
            per_hit,
            attack_mix,
            ticks_per_sec,
            rata_damage: if rata_pct > 0.0 {
                self.compute_retaliation_prepared(prepared, base)
                    .iter()
                    .map(|v| v * rata_pct / 100.0)
                    .sum()
            } else {
                0.0
            },
            energy_cost_per_sec: energy_per_sec,
            rate,
            cooldown,
            charges: rate_terms.charges,
            sheet_per_hit: sheet_total,
            energy_cost_per_use: energy_per_use,
            reset_chance,
            cast_time,
            reset_chain_casts,
            clear,
            leech,
        }
    }

    /// The clear metadata of the main skill plus its tree modifiers
    /// (element-wise max: a modifier can add radius, projectiles, or chain).
    pub fn combined_clear_meta(&self, skill: &Skill) -> ClearMeta {
        let mut meta = skill.clear_meta;
        for path in &skill.modifiers {
            if let Some(mod_skill) = self.find_skill(path) {
                meta = meta.merge(mod_skill.clear_meta);
            }
        }
        meta
    }

    /// The sheet-grade hit pipeline shared by the DPS hot path and the
    /// damage ledger: flat pools (skill-side, global, weapon),
    /// conversions, and the post-conversion percentage bonuses. `terms`
    /// are the skill-side per-type % terms (skill + tree modifiers only;
    /// item-modifier % stats sit in the character pool and are excluded).
    #[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
    pub fn compute_hit(
        &self,
        base: &[f32],
        min_only: &[f32],
        inputs: &SkillInputs<'_>,
        gear_convs: &[(u8, u8, f32)],
        build: &Build,
        level: u8,
        skill: &Skill,
    ) -> HitResult {
        self.compute_hit_inner(
            base, min_only, inputs, gear_convs, build, level, skill, false,
        )
    }

    #[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
    fn compute_hit_inner(
        &self,
        base: &[f32],
        min_only: &[f32],
        inputs: &SkillInputs<'_>,
        gear_convs: &[(u8, u8, f32)],
        build: &Build,
        level: u8,
        skill: &Skill,
        player_scaled_actor: bool,
    ) -> HitResult {
        let player_scaled_spawn = skill.is_player_scaled_placement();
        let r = &self.refs;
        let stats = &inputs.stats;
        let terms = inputs.terms;
        // Chance-gated modifiers are already expected-value weighted during
        // collection. They join the ordinary typed percent pool below.
        let bonus = inputs.bonus;
        // Skill-side flat pools (pooled per source in `collect_skill_inputs`,
        // where a Min-only fixed-damage source counts in both the min and the
        // max side). Single-value flat is added outright.
        let mut flat = inputs.flat_single;
        for t in 0..N_TYPES {
            flat[t] += (inputs.flat_min[t] + inputs.flat_max[t]) * 0.5;
        }
        // Min/max sides of the same pool: single-value flat fills both sides
        // and Min-only sources already filled both sides in the collector.
        let mut flat_min_eff = inputs.flat_single;
        let mut flat_max_eff = inputs.flat_single;
        for t in 0..N_TYPES {
            flat_min_eff[t] += inputs.flat_min[t];
            flat_max_eff[t] += inputs.flat_max[t];
        }
        // The tooltip-side exclusion: tree-modifier flat in types no
        // conversion covers never reaches the hit's DISPLAYED line (the
        // game's transmuted tooltip is a single converted line — Skyfire
        // Grenado drops High Impact's fire). The combat hit keeps the flat
        // (the GI overlay shows real fire per hit); only the tooltip hit
        // drops it. The excluded portion runs through the same conversion
        // chain as the kept flat (the reference gear converts fire, so the
        // dropped mod fire splits like the rest).
        let (excluded_flat, _, _) = excluded_tree_mod_flat(inputs);
        let mut excluded_d = excluded_flat;

        // % damage bonuses (main skill + modifiers + passives + gear +
        // devotions), by type and global. Damage-% folded from OTHER skills'
        // modifiers is skill-specific in-game and is excluded.
        let mut pct = [0.0; N_TYPES];
        let mut global_pct = 0.0;
        for t in 0..N_TYPES {
            pct[t] = if r.pct[t] == u16::MAX {
                0.0
            } else {
                base[r.pct[t] as usize].max(0.0)
            };
        }
        if r.dmg_mult != u16::MAX {
            global_pct += base[r.dmg_mult as usize];
        }
        if r.total_dmg != u16::MAX {
            global_pct += base[r.total_dmg as usize];
        }
        // "% Elemental Damage" folds into fire/cold/lightning on the sheet and
        // in the damage pipeline (VALIDATED: game sheet shows +2,607% lightning
        // vs the model's per-type sum; the 170% elemental pool was missing).
        if let Some(ele) = self.vocab.get("offensiveElementalModifier") {
            let v = base[ele as usize];
            for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
                pct[t as usize] += v;
            }
        }

        // Weapon damage (avg of Min/Max) per type, if the skill uses weapons.
        let mut weapon = [0.0; N_TYPES];
        let mut weapon_min = [0.0; N_TYPES];
        let mut weapon_max = [0.0; N_TYPES];
        let mut weapon_single = [0.0; N_TYPES];
        // The weapon's fixed/min-only flat (a Min entry with no Max in the
        // record): the fold's side channel counts it in the global pool, so
        // the weapon subtraction must remove it from there too.
        let mut weapon_minonly = [0.0; N_TYPES];
        let mut weapon_ele_minonly = 0.0;
        // Min/max sides of the weapon pool (with the single-value flat
        // filled in and the item's own conversions applied), consumed by the
        // hit loop below.
        let mut weapon_min_s = weapon_min;
        let mut weapon_max_s = weapon_max;
        let mut weapon_ele_min = 0.0;
        let mut weapon_ele_max = 0.0;
        let mut weapon_ele_single = 0.0;
        let mut offhand_ele_min = 0.0;
        let mut offhand_ele_max = 0.0;
        let mut offhand_ele_single = 0.0;
        let mut wpct = 0.0;
        // Unarmed attack speed (VALIDATED: sheet shows 1.5 APS with no weapon);
        // replaced by the weapon's base APS (baseline 1.5 * tag factor) plus
        // its per-record offset when one is equipped.
        let mut base_aps = 1.5_f32;
        let mut is_weapon_skill = skill.type_name.starts_with("Skill_WeaponPool")
            || skill.type_name.starts_with("Skill_AttackWeapon")
            || skill.type_name.starts_with("Skill_AttackWave")
            || skill.type_name.starts_with("Skill_MeleeAttack")
            || skill.type_name.starts_with("Skill_Targeted");
        for &(i, v) in stats {
            if i == r.weapon_damage_pct || i == r.weapon_damage_mult {
                wpct = v;
                is_weapon_skill = true;
            }
        }
        if player_scaled_actor || player_scaled_spawn {
            wpct = 0.0;
            is_weapon_skill = false;
        }
        wpct *= self.max_charge_scale(skill, level).unwrap_or(1.0);
        let mut wd_factor = 1.0f32;
        for &(i, v) in stats {
            if i == r.two_h_factor {
                wd_factor = v;
            }
        }
        if let Some(mh) = build.gear.items.get(&Slot::MainHand)
            && let Some(item) = self
                .items
                .by_path
                .get(mh)
                .and_then(|&id| self.items.items.get(id as usize))
        {
            if let Some(tag) = &item.attack_speed_tag {
                // The record's characterBaseAttackSpeed offset is a fractional
                // factor applied to the 1.5 baseline (VALIDATED: Fast -0.04 ->
                // 1.5 * 0.96 = 1.44 sheet APS), not a raw APS addition.
                base_aps = damage::weapon_aps(Some(tag), item.base_attack_speed);
            }
            let stats = self.slot_flat_stats_for_build(Slot::MainHand, item, build);
            for &(i, v) in stats.iter() {
                for t in 0..N_TYPES {
                    if i == r.flat_min[t] {
                        weapon_min[t] += v;
                    } else if i == r.flat_max[t] {
                        weapon_max[t] += v;
                    } else if i == r.flat[t] {
                        weapon_single[t] += v;
                    }
                }
                if r.ele_flat_min != u16::MAX && i == r.ele_flat_min {
                    weapon_ele_min += v;
                } else if r.ele_flat_max != u16::MAX && i == r.ele_flat_max {
                    weapon_ele_max += v;
                } else if r.ele_flat != u16::MAX && i == r.ele_flat {
                    weapon_ele_single += v;
                }
            }
            for t in 0..N_TYPES {
                if weapon_max[t] <= 0.0 && weapon_min[t] != 0.0 {
                    weapon_minonly[t] = weapon_min[t];
                }
                let mx = if weapon_max[t] > 0.0 {
                    weapon_max[t]
                } else {
                    weapon_min[t]
                };
                weapon[t] = (weapon_min[t] + weapon_single[t] + mx + weapon_single[t]) * 0.5;
            }
            if weapon_ele_max <= 0.0 && weapon_ele_min != 0.0 {
                weapon_ele_minonly = weapon_ele_min;
            }
            // Min/max sides of the weapon pool (single-value flat fills both
            // sides); the item's own conversions apply to the sides exactly
            // like they do to the average.
            for t in 0..N_TYPES {
                weapon_min_s[t] += weapon_single[t];
                weapon_max_s[t] += weapon_single[t];
            }
            for &(src, dst, pct) in &item.conversions {
                let amount = weapon[src as usize] * pct / 100.0;
                weapon[src as usize] -= amount;
                weapon[dst as usize] += amount;
                let a_min = weapon_min_s[src as usize] * pct / 100.0;
                weapon_min_s[src as usize] -= a_min;
                weapon_min_s[dst as usize] += a_min;
                let a_max = weapon_max_s[src as usize] * pct / 100.0;
                weapon_max_s[src as usize] -= a_max;
                weapon_max_s[dst as usize] += a_max;
            }
        }
        // A weapon in the off hand contributes its flat damage only through
        // weapon-damage-percent (a 0%-WD skill must not inherit it as global
        // flat). Non-weapon off-hands (shields/focuses) keep global stats.
        let mut offhand_min = [0.0; N_TYPES];
        let mut offhand_max = [0.0; N_TYPES];
        let mut offhand_single = [0.0; N_TYPES];
        let mut offhand_minonly = [0.0; N_TYPES];
        let mut offhand_ele_minonly = 0.0;
        if let Some(oh) = build.gear.items.get(&Slot::OffHand)
            && let Some(item) = self
                .items
                .by_path
                .get(oh)
                .and_then(|&id| self.items.items.get(id as usize))
            && item.attack_speed_tag.is_some()
        {
            let stats = self.slot_flat_stats_for_build(Slot::OffHand, item, build);
            for &(i, v) in stats.iter() {
                for t in 0..N_TYPES {
                    if i == r.flat_min[t] {
                        offhand_min[t] += v;
                    } else if i == r.flat_max[t] {
                        offhand_max[t] += v;
                    } else if i == r.flat[t] {
                        offhand_single[t] += v;
                    }
                }
                if r.ele_flat_min != u16::MAX && i == r.ele_flat_min {
                    offhand_ele_min += v;
                } else if r.ele_flat_max != u16::MAX && i == r.ele_flat_max {
                    offhand_ele_max += v;
                } else if r.ele_flat != u16::MAX && i == r.ele_flat {
                    offhand_ele_single += v;
                }
            }
            for t in 0..N_TYPES {
                if offhand_max[t] <= 0.0 && offhand_min[t] != 0.0 {
                    offhand_minonly[t] = offhand_min[t];
                }
            }
            if offhand_ele_max <= 0.0 && offhand_ele_min != 0.0 {
                offhand_ele_minonly = offhand_ele_min;
            }
        }

        // Global flat damage per type from gear + devotions/mastery/passives:
        // everything folded into base minus the weapon's own damage (which
        // enters through the weapon pool) and the item-modifier flat (already
        // in the skill-side pool). The skill's own flat never sits in base, so
        // subtracting it here would erase real global flat via the clamp —
        // the double-subtraction bug this replaces.
        let mut global_flat = [0.0; N_TYPES];
        // Min/max sides of the global flat pool. The pipeline clamps the
        // pooled AVERAGE (`(gmin + mx).max(0.0)`); the sides carry the raw
        // side values so the capture tooling can compare tooltip ranges. In
        // the unclamped case (every real build) the sides average exactly to
        // `global_flat`.
        let mut global_flat_min = [0.0; N_TYPES];
        let mut global_flat_max = [0.0; N_TYPES];
        for t in 0..N_TYPES {
            let mut gmin = 0.0;
            let mut gmax = 0.0;
            if r.flat_min[t] != u16::MAX {
                gmin = base[r.flat_min[t] as usize]
                    - weapon_min[t]
                    - offhand_min[t]
                    - inputs.itemmod_flat_min[t];
            }
            if r.flat_max[t] != u16::MAX {
                gmax = base[r.flat_max[t] as usize]
                    - weapon_max[t]
                    - offhand_max[t]
                    - inputs.itemmod_flat_max[t];
            }
            let mut single = 0.0;
            if r.flat[t] != u16::MAX {
                single = base[r.flat[t] as usize]
                    - inputs.itemmod_flat_single[t]
                    - weapon_single[t]
                    - offhand_single[t];
            }
            // Fixed/min-only sources (a Min entry with no Max in its source)
            // are FIXED values (min = max): the fold's side channel tracked
            // them, and this side adds them back into the pooled max side
            // (minus the weapon/offhand/item-modifier portions, which are
            // pooled skill-side or weapon-side exactly). The result equals
            // the source-aware ledger reference. A max side that stays
            // absent or non-positive falls back to the min side (the engine
            // min = max convention).
            let m_pool = if min_only.is_empty() || r.flat_min[t] == u16::MAX {
                0.0
            } else {
                min_only[r.flat_min[t] as usize]
            };
            // The item-modifier portion is subtracted from the min side
            // above and pooled skill-side with the per-source min-fill;
            // the fold pool never included it, so nothing is subtracted
            // here.
            let gmax_eff = gmax + m_pool - weapon_minonly[t] - offhand_minonly[t];
            let mx = if gmax_eff > 0.0 { gmax_eff } else { gmin };
            global_flat[t] = single + (gmin + mx).max(0.0) * 0.5;
            global_flat_min[t] = single + gmin;
            global_flat_max[t] = single + mx;
        }
        // Global flat elemental damage: the folded base's elemental flat
        // (gear/devotions/mastery) minus the skill-side (item-modifier)
        // elemental already pooled, split 1/3 into fire/cold/lightning.
        if r.ele_flat != u16::MAX || r.ele_flat_min != u16::MAX || r.ele_flat_max != u16::MAX {
            let at = |idx: u16| {
                if idx == u16::MAX {
                    0.0
                } else {
                    base[idx as usize]
                }
            };
            let emn = at(r.ele_flat_min)
                - weapon_ele_min
                - offhand_ele_min
                - inputs.itemmod_flat_min[damage::FIRE as usize] * 3.0;
            let emx = at(r.ele_flat_max)
                - weapon_ele_max
                - offhand_ele_max
                - inputs.itemmod_flat_max[damage::FIRE as usize] * 3.0;
            let esg = at(r.ele_flat)
                - weapon_ele_single
                - offhand_ele_single
                - inputs.itemmod_flat_single[damage::FIRE as usize] * 3.0;
            let em_pool = if min_only.is_empty() || r.ele_flat_min == u16::MAX {
                0.0
            } else {
                min_only[r.ele_flat_min as usize]
            };
            let emx_eff = emx + em_pool - weapon_ele_minonly - offhand_ele_minonly;
            let mx = if emx_eff > 0.0 { emx_eff } else { emn };
            let elem = esg + (emn + mx).max(0.0) * 0.5;
            let elem_min_side = esg + emn;
            let elem_max_side = esg + mx;
            for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
                global_flat[t as usize] += elem / 3.0;
                global_flat_min[t as usize] += elem_min_side / 3.0;
                global_flat_max[t as usize] += elem_max_side / 3.0;
            }
        }

        if player_scaled_actor || player_scaled_spawn {
            global_flat.fill(0.0);
            global_flat_min.fill(0.0);
            global_flat_max.fill(0.0);
            if player_scaled_spawn {
                flat.fill(0.0);
                flat_min_eff.fill(0.0);
                flat_max_eff.fill(0.0);
                excluded_d.fill(0.0);
            }
        }

        let is_two_hand = build
            .gear
            .items
            .get(&Slot::MainHand)
            .and_then(|p| self.items.by_path.get(p))
            .map(|&id| self.items.items[id as usize].two_hand)
            .unwrap_or(false);
        let wpct_factor = wpct / 100.0 * if is_two_hand { wd_factor } else { 1.0 };
        let weapon_effect_scale = (wpct / 100.0).clamp(0.0, 1.0);

        // Armor piercing: converts that share of the weapon-damage pool's
        // physical damage to pierce (weapon damage at weaponDamagePct% plus
        // global flat phys from gear/buffs; NOT skill flat phys).
        let mut ap_pct = 0.0f32;
        if let Some(mh) = build.gear.items.get(&Slot::MainHand)
            && let Some(item) = self
                .items
                .by_path
                .get(mh)
                .and_then(|&id| self.items.items.get(id as usize))
        {
            ap_pct = item.pierce_ratio;
        }

        let mut hit = [0.0; N_TYPES];
        let mut hit_min = [0.0; N_TYPES];
        let mut hit_max = [0.0; N_TYPES];
        let mut pre_pct = [0.0; N_TYPES];
        for t in 0..N_TYPES {
            let mut d = flat[t] + global_flat[t] + weapon[t] * wpct_factor;
            // Min/max sides of the same pool, mirroring the average exactly
            // (conversions apply the same percentages, weapon-damage scales
            // both sides by wpct_factor).
            let mut d_min = flat_min_eff[t] + global_flat_min[t] + weapon_min_s[t] * wpct_factor;
            let mut d_max = flat_max_eff[t] + global_flat_max[t] + weapon_max_s[t] * wpct_factor;
            // Skill conversions first (transmuters), then gear conversions,
            // then armor piercing (lowest priority, per the forums).
            for &(src, dst, pct) in &inputs.skill_conversions {
                if src == t as u8 {
                    let amount = d * pct / 100.0;
                    d -= amount;
                    hit[dst as usize] += amount;
                    let e_amount = excluded_d[t] * pct / 100.0;
                    excluded_d[t] -= e_amount;
                    excluded_d[dst as usize] += e_amount;
                    let a_min = d_min * pct / 100.0;
                    d_min -= a_min;
                    hit_min[dst as usize] += a_min;
                    let a_max = d_max * pct / 100.0;
                    d_max -= a_max;
                    hit_max[dst as usize] += a_max;
                }
            }
            for &(src, dst, pct) in gear_convs {
                if src == t as u8 {
                    let amount = d * pct / 100.0;
                    d -= amount;
                    hit[dst as usize] += amount;
                    let e_amount = excluded_d[t] * pct / 100.0;
                    excluded_d[t] -= e_amount;
                    excluded_d[dst as usize] += e_amount;
                    let a_min = d_min * pct / 100.0;
                    d_min -= a_min;
                    hit_min[dst as usize] += a_min;
                    let a_max = d_max * pct / 100.0;
                    d_max -= a_max;
                    hit_max[dst as usize] += a_max;
                }
            }
            if t as u8 == damage::PHYS && ap_pct > 0.0 {
                // AP converts only the weapon-damage pool (weapon + global
                // flat phys from gear/buffs), not the skill's own flat phys.
                let pool = global_flat[t] + weapon[t] * wpct_factor;
                let amount = pool * ap_pct / 100.0;
                d -= amount;
                hit[damage::PIERCE as usize] += amount;
                let pool_min = global_flat_min[t] + weapon_min_s[t] * wpct_factor;
                let a_min = pool_min * ap_pct / 100.0;
                d_min -= a_min;
                hit_min[damage::PIERCE as usize] += a_min;
                let pool_max = global_flat_max[t] + weapon_max_s[t] * wpct_factor;
                let a_max = pool_max * ap_pct / 100.0;
                d_max -= a_max;
                hit_max[damage::PIERCE as usize] += a_max;
            }
            pre_pct[t] = d;
            hit[t] += d;
            hit_min[t] += d_min;
            hit_max[t] += d_max;
        }
        // Percentage bonuses apply AFTER conversion, and only to the damage
        // type they name: a +% physical bonus does NOT follow the damage
        // into its converted type (official order: base skill -> modifiers ->
        // conversions -> percentage bonuses; converted damage keeps only the
        // new type's bonuses). Fixture-verified: 100 phys, 100% phys->fire,
        // +100% phys, +300% fire => 400 fire.
        //
        // All offensive percent modifiers use one additive accumulator per
        // damage type. Chance-gated values in `bonus` are expected values;
        // no Bernoulli roll is modeled on this deterministic path.
        let mut combat_mult = [1.0f32; N_TYPES];
        for t in 0..N_TYPES {
            let mult = 1.0 + (pct[t] + global_pct + terms[t].abs() + bonus[t]) / 100.0;
            combat_mult[t] = mult;
            hit[t] *= mult;
            hit_min[t] *= mult;
            hit_max[t] *= mult;
        }
        if crate::build::dbg_enabled() {
            let elemental = self
                .vocab
                .get("offensiveElementalModifier")
                .map(|i| base[i as usize])
                .unwrap_or(0.0);
            let flat_ele = self
                .vocab
                .get("offensiveElemental")
                .map(|i| base[i as usize])
                .unwrap_or(0.0);
            print!("DEBUG dps elemental {elemental:.1} flat {flat_ele:.1} ");
            print!("DEBUG dps pools [");
            for t in 0..N_TYPES {
                print!(
                    "{} pct {:.0} flat {:.0}",
                    damage::type_name(t as u8),
                    pct[t],
                    flat[t] + global_flat[t] + weapon[t] * wpct_factor
                );
                if t + 1 < N_TYPES {
                    print!(", ");
                }
            }
            print!("] skill_terms [");
            for t in 0..N_TYPES {
                print!("{}:{:.1}", damage::type_name(t as u8), terms[t]);
                if t + 1 < N_TYPES {
                    print!(", ");
                }
            }
            println!(
                "] global_pct {global_pct:.2}  bonus [{b:?}]  terms_total {terms_total:.1}  pre-pct hit [{hit0}]",
                b = bonus,
                terms_total = terms.iter().map(|v| v.abs()).sum::<f32>(),
                hit0 = {
                    let mut s = String::new();
                    for t in 0..N_TYPES {
                        let d = flat[t] + global_flat[t] + weapon[t] * wpct_factor;
                        if d != 0.0 {
                            s.push_str(&format!("{:.0}:{d:.0} ", damage::type_name(t as u8)));
                        }
                    }
                    s
                }
            );
            println!(
                "DEBUG dps level {level} skill {0} stats {1} flat skill [{flat2}]",
                skill.path,
                stats.len(),
                flat2 = {
                    let mut s = String::new();
                    for t in 0..N_TYPES {
                        if flat[t] != 0.0 {
                            s.push_str(&format!(
                                "{:.0}:{:.0} ",
                                damage::type_name(t as u8),
                                flat[t]
                            ));
                        }
                    }
                    s
                }
            );
            let mut s = String::new();
            for t in 0..N_TYPES {
                if hit[t] != 0.0 {
                    s.push_str(&format!("{:.0}:{:.0} ", damage::type_name(t as u8), hit[t]));
                }
            }
            println!("DEBUG dps hit post-pct [{s}]");
        }
        let terms_total: f32 = terms.iter().map(|v| v.abs()).sum::<f32>();
        let mut tooltip_mult = [1.0f32; N_TYPES];
        let mut tooltip_hit = [0.0f32; N_TYPES];
        for t in 0..N_TYPES {
            tooltip_mult[t] = combat_mult[t];
            // The tooltip line: the cross-type multiplier on the hit without
            // the uncovered tree-modifier flat (after its conversions).
            tooltip_hit[t] = (hit[t] / combat_mult[t] - excluded_d[t]) * tooltip_mult[t];
        }
        HitResult {
            flat,
            global_flat,
            weapon,
            wpct_factor,
            weapon_effect_scale,
            pct,
            global_pct,
            terms,
            bonus,
            terms_total,
            pre_pct,
            hit,
            combat_mult,
            tooltip_mult,
            tooltip_hit,
            hit_min,
            hit_max,
            is_weapon_skill,
            base_aps,
            ap_pct,
        }
    }

    /// Resistance-reduction terms per type, in Grim Dawn's three
    /// families (stacking '-X% Resistance', strongest '% Reduced', strongest
    /// absolute 'X Reduced'), plus the debuff pass over allocated non-sheet
    /// skills. Shared by the DPS hot path and the damage ledger.
    pub fn compute_rr(&self, base: &[f32], build: &Build, freeze_eligible: bool) -> RrTerms {
        let prepared = self.prepare_gear_bonuses(build);
        self.compute_rr_prepared(&prepared, base, freeze_eligible)
    }

    pub(crate) fn compute_rr_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        freeze_eligible: bool,
    ) -> RrTerms {
        let build = prepared.build();
        let r = &self.refs;
        // Enemy resists with RR from the build, in Grim Dawn's three
        // reduction families:
        // 1. "-X% Resistance" (stack): stacks additively.
        // 2. "% Reduced Target's Resistance" (reduced): strongest only.
        // 3. "X Reduced Target's Resistance" (flat): strongest only.
        let mut stack = [0.0f32; N_TYPES];
        let mut reduced = [0.0f32; N_TYPES];
        let mut flat = [0.0f32; N_TYPES];
        for (i, v) in base.iter().enumerate() {
            let t = r.rr_pct[i];
            if t != 255 {
                stack[t as usize] += v;
            }
            let t = r.rr_reduced[i];
            if t != 255 {
                reduced[t as usize] = reduced[t as usize].max(*v);
            }
            let t = r.rr_flat[i];
            if t != 255 {
                flat[t as usize] = flat[t as usize].max(*v);
            }
            // Debuff fields: negative values are "-X% Resistance" on the
            // enemy, and stack like category 1.
            if *v < 0.0 {
                for &t in r.rr_debuff[i] {
                    stack[t as usize] += -v;
                }
            }
        }
        // Allocated non-sheet skills (actives and procs) carry enemy debuffs
        // as NEGATIVE defensive{Type} values on their level stats — e.g.
        // Olexra's Flash Freeze's buff record debuffs -10%..-125% fire
        // resist. These never reach the sheet (the skills are not folded),
        // so consume them here as "-X% Resistance" (category 1). The RR only
        // applies while the debuff's condition holds: Flash Freeze's debuff
        // requires the target to be actually frozen.
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = self.find_skill(path) else {
                continue;
            };
            if Self::is_permanent_sheet_skill(skill) {
                continue;
            }
            if skill.rr_freezebound && !freeze_eligible {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            if skill
                .pet_spawn
                .as_ref()
                .is_some_and(|pet| pet.scales_with_player())
                && let Some(stats) = skill.pet_debuff_at(level)
            {
                for &(idx, value) in stats {
                    for &t in r.rr_debuff[idx as usize] {
                        stack[t as usize] -= value.min(0.0);
                    }
                }
            }

            for &(i, v) in self.skill_at(skill, level) {
                if v < 0.0
                    && let Some(t) = self.refs.resists.iter().position(|idx| *idx == i)
                {
                    stack[t] += -v;
                }
            }
        }
        if crate::build::dbg_enabled() {
            let line: Vec<String> = (0..N_TYPES)
                .filter(|&t| stack[t] != 0.0 || reduced[t] != 0.0 || flat[t] != 0.0)
                .map(|t| {
                    format!(
                        "{} stack {:.0}% reduced {:.0}% flat {:.0}",
                        damage::type_name(t as u8),
                        stack[t],
                        reduced[t],
                        flat[t]
                    )
                })
                .collect();
            println!("DEBUG rr: {}", line.join(", "));
        }
        RrTerms {
            stack,
            reduced,
            flat,
        }
    }

    /// The cooldown-charge contribution of every skill that declares
    /// `skill` in its `skillDependancy` links (Ulzuin's Chosen declares
    /// Grenado/Canister Bomb/Stun Jacks), allocated or gear-granted. Each
    /// contributor is read at its effective level (hard points + gear skill
    /// bonus, clamped to the ultimate cap) through the generic per-level
    /// selection (`skill_at`), so authored breakpoints (Ulzuin's Chosen
    /// `cooldownCharges` [1 x14, 2 x6] flips at rank 15) emerge from the
    /// data. A contributor with effective level 0 (no points, no gear)
    /// contributes nothing. Shared by the static rate path and the rotation
    /// scheduler.
    pub fn dependency_charge_bonus(&self, build: &Build, skill: &Skill) -> f32 {
        // Lazy: the missing-field exit needs no snapshot.
        if self.refs.cooldown_charges == u16::MAX {
            return 0.0;
        }
        let prepared = self.prepare_gear_bonuses(build);
        self.dependency_charge_bonus_prepared(&prepared, skill)
    }

    pub(crate) fn dependency_charge_bonus_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        skill: &Skill,
    ) -> f32 {
        let build = prepared.build();
        let r = &self.refs;
        if r.cooldown_charges == u16::MAX {
            return 0.0;
        }
        let mut bonus = 0.0;
        for tree in self.trees {
            for contributor in &tree.skills {
                if contributor.exclusive {
                    continue;
                }
                let declares = contributor
                    .links
                    .iter()
                    .any(|(field, target)| field == "skillDependancy" && target == &skill.path);
                if !declares {
                    continue;
                }
                let level = (build
                    .skills
                    .points
                    .get(&contributor.path)
                    .copied()
                    .unwrap_or(0)
                    + prepared.skill_bonus(&contributor.path))
                .min(contributor.ultimate);
                if level == 0 {
                    continue;
                }
                bonus += self
                    .skill_at(contributor, level)
                    .iter()
                    .filter(|(i, _)| *i == r.cooldown_charges)
                    .map(|(_, v)| *v)
                    .sum::<f32>();
            }
        }
        bonus
    }

    /// Cooldown, sustained rate, and cooldown-reset terms of the main
    /// skill, shared by the DPS hot path and the damage ledger.
    #[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
    pub fn compute_rate(
        &self,
        sheet: &Sheet,
        stats: &[SparseStat],
        build: &Build,
        skill: &Skill,
        is_weapon_skill: bool,
        base_aps: f32,
        global_cooldown_reduction: f32,
    ) -> RateTerms {
        let prepared = self.prepare_gear_bonuses(build);
        self.compute_rate_prepared(
            &prepared,
            sheet,
            stats,
            skill,
            is_weapon_skill,
            base_aps,
            global_cooldown_reduction,
        )
    }

    pub(crate) fn compute_rate_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        sheet: &Sheet,
        stats: &[SparseStat],

        skill: &Skill,
        is_weapon_skill: bool,
        base_aps: f32,
        global_cooldown_reduction: f32,
    ) -> RateTerms {
        let build = prepared.build();
        let r = &self.refs;
        let raw_cooldown: f32 = stats
            .iter()
            .filter(|(i, _)| *i == r.cooldown)
            .map(|(_, v)| *v)
            .sum::<f32>()
            .max(0.0);
        let local_cooldown_reduction: f32 = stats
            .iter()
            .filter(|(i, _)| *i == r.cooldown_reduction || *i == r.cooldown_reduction_modifier)
            .map(|(_, v)| *v)
            .sum();
        // Targeted recharge modifiers and global cooldown reduction are
        // separate multiplicative stages. Chance-based resets and charge
        // mechanics are intentionally outside this deterministic baseline.
        let cooldown = raw_cooldown
            * (1.0 - local_cooldown_reduction.clamp(0.0, 100.0) / 100.0)
            * (1.0 - global_cooldown_reduction.clamp(0.0, 100.0) / 100.0);
        // Cooldown-charge pool: every skill has 1 charge by default (pinned:
        // Grenado without Ulzuin's Chosen = 1). Authored `cooldownCharges`
        // values ADD to that base: the skill's own level stats (incl. its
        // tree modifiers and equipped item skill modifiers, all already in
        // `stats`) plus every allocated non-exclusive skill that declares
        // the main skill in its `skillDependancy` links at its own level
        // value. The engine rule (Crate forum, FoA: "Charges are additional
        // uses of the ability. By default, every skill has 1 charge...");
        // Ulzuin's Chosen carries [1..1 x14, 2..2 x6] (rank 15 -> 2):
        // Grenado = 1 + 2 = 3 charges at Ulzuin rank 15, matching the game
        // tooltip. The per-level selection is `skill_at` (rank -> array
        // index rank-1), the same generic machinery every stat uses.
        let own_pool: f32 = if r.cooldown_charges != u16::MAX {
            stats
                .iter()
                .filter(|(i, _)| *i == r.cooldown_charges)
                .map(|(_, v)| *v)
                .sum::<f32>()
        } else {
            0.0
        };
        let charges =
            (1.0 + own_pool + self.dependency_charge_bonus_prepared(prepared, skill)).max(1.0);
        // The charge-cycle cast gate `a`: the engine's default-cast-animation
        // timing scaled by cast speed (decompiled: GetSpellCastSpeed x
        // anim_fps/anim_frames on the DEFAULT cast animation), not the
        // special-animation duration.
        let charge_a = if charges > 1.0 {
            let anim = if skill.cast_time_default > 0.0 {
                skill.cast_time_default
            } else {
                skill.cast_time_seconds
            };
            anim * 100.0 / sheet.cast_speed_pct.max(1.0)
        } else {
            0.0
        };
        // Cooldown takes precedence over weaponDamagePct: skills such as
        // Grenado contain a weapon-damage component but remain recharge
        // skills, so attack speed must not determine their use rate.
        let rate = if charges > 1.0 && cooldown > 0.0 {
            // Charge-cycle sustained rate: a full charge pool drains over
            // `charges` casts, each gated by the cast animation (`a`), and
            // then the cooldown recharges the pool. The game's sheet
            // identity is rate = charges / (charges·a + C) with the
            // DISPLAYED recharge (1.2 = round(1.152)) — verified: the
            // effective 1.152 s fails the 160,642 identity.
            charge_cycle_rate(charges, charge_a, cooldown)
        } else if cooldown > 0.0 {
            1.0 / cooldown
        } else if Self::is_channeled_skill(skill) {
            // Channeled skills deal their hit once per tick while the skill
            // is held.
            let tick = self.channel_tick(stats);
            if tick > 0.0 { 1.0 / tick } else { 4.0 }
        } else if is_weapon_skill {
            base_aps * sheet.attack_speed_pct / 100.0
        } else if skill.cast_time_seconds > 0.0 {
            // Cast-time-limited spam: the animation gates consecutive casts,
            // scaled by cast speed (the same data-driven animation the reset
            // model uses for `a`).
            sheet.cast_speed_pct.max(1.0) / (100.0 * skill.cast_time_seconds)
        } else {
            sheet.cast_speed_pct / 100.0
        };
        // "Chance for 100% cooldown reduction" passives (Ulzuin's Chosen)
        // reset the skill on cast, producing chains of consecutive casts.
        // The sustained rate uses the documented isolated model:
        //   a = minimum time between consecutive casts (cast/animation time,
        //       scaled by cast speed)
        //   C = post-CDR cooldown measured from cast initiation
        //   q = reset probability (per cast, capped as before at 0.95)
        //   expected interval = q·a + (1-q)·max(C, a); rate = 1/interval.
        // The expected reset-chain length 1/(1-q) is kept as a separate term:
        // it is the number of extra casts per cooldown cycle and feeds the
        // energy ledger together with the sustained rate.
        let mut reset_chance = 0.0;
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = self.find_skill(path) else {
                continue;
            };
            if skill.exclusive {
                continue;
            }
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            let mut chance = 0.0;
            let mut reduction = 0.0;
            for &(i, v) in self.skill_at(skill, level) {
                if i == r.cooldown_reduction {
                    reduction = v;
                } else if self.vocab.name(i) == "skillCooldownReductionChance" {
                    chance = v;
                }
            }
            if chance > 0.0 && reduction >= 100.0 {
                if crate::build::dbg_enabled() {
                    println!(
                        "DEBUG reset {} lvl {level} chance {chance} reduction {reduction}",
                        skill.path
                    );
                }
                reset_chance += chance;
            }
        }
        let mut reset_chain_casts = 0.0;
        let mut cast_time = 0.0;
        let mut reset_rate = None;
        let mut reset_q = 0.0;
        if reset_chance > 0.0 {
            let q = reset_chance.min(95.0) / 100.0;
            reset_q = q;
            // The animation gates consecutive casts; cast speed shortens it.
            // A charge pool's gate is the charge-cycle `a`; otherwise the
            // skill's own animation.
            cast_time = if charges > 1.0 {
                charge_a
            } else {
                skill.cast_time_seconds * 100.0 / sheet.cast_speed_pct.max(1.0)
            };
            let (sustained, chain_casts) = reset_rate_terms(q, cooldown, cast_time);
            reset_chain_casts = chain_casts;
            reset_rate = Some(sustained);
            if crate::build::dbg_enabled() {
                println!(
                    "DEBUG reset rate {rate} -> sustained {sustained} (q {q} cast_time {cast_time} interval {}) reset-chain casts/cycle {chain_casts}",
                    1.0 / sustained
                );
            }
        }
        let rate = if charges > 1.0 {
            // A charge pool replaces the reset-chain approximation: the
            // charge cycle already models the sustained rate; the reset
            // terms are still computed for the energy ledger.
            rate
        } else {
            reset_rate.unwrap_or(rate)
        };
        RateTerms {
            raw_cooldown,
            local_cooldown_reduction,
            cooldown,
            rate,
            charges,
            reset_chance_sum: reset_chance,
            reset_chance: reset_q,
            cast_time,
            reset_chain_casts,
        }
    }

    /// Whether a skill is a channeled skill: its damage is dealt per tick
    /// while channeling and its energy cost is per second.
    pub fn is_channeled_skill(skill: &Skill) -> bool {
        matches!(
            skill.type_name.as_str(),
            "Skill_AttackSpellBeam"
                | "Skill_AttackSpellDrain"
                | "SkillChanneled"
                | "Skill_Channeler"
        )
    }

    /// The channeled skill's per-tick interval: `duration` when present,
    /// else `timeBetweenAttacks` (milliseconds) as a fallback.
    pub fn channel_tick(&self, stats: &[SparseStat]) -> f32 {
        let r = &self.refs;
        let at = |idx: u16| {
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
        let duration = at(r.tick_duration);
        if duration > 0.0 {
            duration
        } else {
            at(r.time_between_attacks) / 1000.0
        }
    }

    /// Per-source DoT model — the one shared engine behind the static
    /// path, the sheet ledger, the rotation scheduler, and the devotion
    /// proc stars. `offensiveSlow{Type}Min/Max` is damage per second,
    /// `offensiveSlow{Type}DurationMin` (scaled by the global
    /// `DurationModifier` percent) the duration of one application.
    ///
    /// # The formula (expected value, never a simulation)
    ///
    /// For every source `s` and damage type `t`:
    ///
    /// ```text
    /// per_second(s,t) = (min_s + max(max_s, min_s)) / 2
    ///                   * (1 + (global_pct(t) + source_pct(s,t)) / 100)
    /// window(s,t)     = duration_s(t) * (1 + clamp(global_dur_mod, -100) / 100)
    /// sustained(t)   += per_second(s,t) * min(1, rate * window(s,t)) * (1 - resist_t)
    /// ```
    ///
    /// # Stacking / refresh semantics (mirrored from the rotation ledger)
    ///
    /// - Different sources stack independently and always deal full
    ///   damage: `sustained` sums over `dot_sources`, each source capped
    ///   only by its own saturation factor.
    /// - Repeated applications from one source REFRESH instead of stack:
    ///   an application resets that source's window to its full duration.
    ///   Applications arrive every `1/rate` seconds, so the window is
    ///   active for `min(window, 1/rate)` of each period and the source's
    ///   steady-state mean is exactly `per_second * min(1, rate*window)`.
    ///   The saturation factor IS the closed form of the refresh process:
    ///   at `rate*window >= 1` the window never expires (full per-second
    ///   damage), below 1 it scales linearly by the active fraction.
    /// - Concurrency: the refresh rule caps each source at ONE active
    ///   window; that is the only instance cap anywhere in the game rules
    ///   this repo models — neither the data nor the ledger expresses any
    ///   other concurrent-instance cap, so none is applied here.
    ///
    /// The `rate` provenance differs by caller and is the ONLY degree of
    /// freedom: static mode passes the isolated main-skill rate, the
    /// sheet ledger the same computed rate, the rotation scheduler each
    /// skill's achieved stream application rate, proc stars their
    /// achieved trigger rate. Because every path funnels through this
    /// function, static mode is exact against the ledger by construction
    /// (`gd-rotation`'s single-skill DoT equality gate pins it).
    ///
    /// Returns the per-type sustained DoT damage per second AFTER target
    /// resists (DoT is not mitigated by armor).
    #[allow(clippy::needless_range_loop)]
    pub fn compute_dot(
        &self,
        base: &[f32],
        inputs: &SkillInputs<'_>,
        rate: f32,
        target: &TargetProfile,
        rr: &RrTerms,
    ) -> [f32; N_TYPES] {
        self.compute_dot_inner(base, inputs, rate, target, rr, None)
    }

    fn compute_dot_inner(
        &self,
        base: &[f32],
        inputs: &SkillInputs<'_>,
        rate: f32,
        target: &TargetProfile,
        rr: &RrTerms,
        summon_gear_conversions: Option<&[(u8, u8, f32)]>,
    ) -> [f32; N_TYPES] {
        let r = &self.refs;
        let mut dot_per_type = [0.0f32; N_TYPES];
        if r.dot_min.iter().all(|&i| i == u16::MAX) && r.dot_max.iter().all(|&i| i == u16::MAX) {
            return dot_per_type;
        }
        let global_dot_pct = |t: usize| {
            if r.dot_pct[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_pct[t] as usize]
            }
        };
        let global_dur_mod = |t: usize| {
            if r.dot_duration_mod[t] == u16::MAX {
                0.0
            } else {
                base[r.dot_duration_mod[t] as usize]
            }
        };
        let summon_local_pct: [f32; N_TYPES] = std::array::from_fn(|t| {
            summon_gear_conversions.map_or(0.0, |_| {
                inputs
                    .dot_sources
                    .iter()
                    .flat_map(|(_, stats)| stats)
                    .filter(|(i, _)| *i == r.dot_pct[t])
                    .map(|(_, v)| *v)
                    .sum()
            })
        });
        for (_, stats) in &inputs.dot_sources {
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
                let per_second = (mn + if mx > 0.0 { mx } else { mn }) * 0.5;
                let mut apply = |kind: usize, amount: f32, local_pct: f32| {
                    let duration = duration * (1.0 + global_dur_mod(kind).max(-100.0) / 100.0);
                    let sat = (rate * duration).min(1.0);
                    let resist = damage::effective_resist(
                        target.resists[kind],
                        rr.stack[kind],
                        rr.reduced[kind],
                        rr.flat[kind],
                    );
                    let pct = global_dot_pct(kind) + local_pct;
                    dot_per_type[kind] += amount * (1.0 + pct / 100.0) * sat * (1.0 - resist);
                };
                if let Some(gear_conversions) = summon_gear_conversions {
                    let mut remaining = per_second;
                    for &(from, to, pct) in inputs.skill_conversions.iter().chain(gear_conversions)
                    {
                        let to = to as usize;
                        // Conversion requires an authored DoT counterpart.
                        if from as usize == t && dot_conversion_type(to) {
                            let converted = remaining * pct / 100.0;
                            remaining -= converted;
                            apply(to, converted, summon_local_pct[to]);
                        }
                    }
                    apply(t, remaining, summon_local_pct[t]);
                } else {
                    apply(t, per_second, source_pct);
                }
            }
        }
        dot_per_type
    }

    /// Retaliation pools: flat retaliation damage per type from the folded
    /// base (gear) plus allocated skills' own retaliation stats (e.g.
    /// Counterstrike's `retaliationPhysicalMin`), scaled by the retaliation
    /// % bonuses (`retaliation{Type}Modifier` + `retaliationTotalDamage-
    /// Modifier` + `retaliationDamageMultModifier`). Official rule: RATA
    /// damage scales with % retaliation bonuses only, never with regular %
    /// damage bonuses.
    pub fn compute_retaliation(&self, base: &[f32], build: &Build) -> [f32; N_TYPES] {
        let prepared = self.prepare_gear_bonuses(build);
        self.compute_retaliation_prepared(&prepared, base)
    }

    pub(crate) fn compute_retaliation_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
    ) -> [f32; N_TYPES] {
        let build = prepared.build();
        let r = &self.refs;
        let mut flat = [0.0f32; N_TYPES];
        let mut pct = [0.0f32; N_TYPES];
        let at = |idx: u16| {
            if idx == u16::MAX {
                0.0
            } else {
                base[idx as usize]
            }
        };
        for t in 0..N_TYPES {
            let mn = at(r.retal_min[t]);
            let mx = at(r.retal_max[t]);
            let mx = if mx > 0.0 { mx } else { mn };
            flat[t] = (mn + mx) * 0.5;
            if r.retal_pct[t] != u16::MAX {
                pct[t] += at(r.retal_pct[t]);
            }
        }
        let global = at(r.retal_total_mod) + at(r.retal_mult);
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = self.find_skill(path) else {
                continue;
            };
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            for &(i, v) in self.skill_at(skill, level) {
                for t in 0..N_TYPES {
                    if r.retal_min[t] != u16::MAX && i == r.retal_min[t] {
                        flat[t] += v * 0.5;
                    }
                    if r.retal_max[t] != u16::MAX && i == r.retal_max[t] {
                        flat[t] += v * 0.5;
                    }
                    if r.retal_pct[t] != u16::MAX && i == r.retal_pct[t] {
                        pct[t] += v;
                    }
                }
            }
        }
        let mut hit = [0.0f32; N_TYPES];
        for t in 0..N_TYPES {
            hit[t] = flat[t] * (1.0 + (pct[t] + global).max(0.0) / 100.0);
        }
        hit
    }

    /// RATA percent of a skill's own stats (`retaliationDamagePct`).
    pub fn rata_pct(&self, stats: &[SparseStat]) -> f32 {
        let idx = self.refs.retal_damage_pct;
        if idx == u16::MAX {
            0.0
        } else {
            stats
                .iter()
                .filter(|(i, _)| *i == idx)
                .map(|(_, v)| *v)
                .sum()
        }
    }

    /// Renormalize weapon-pool skill chances per the official combat-guide
    /// rule: when the total chance of all passively-activated weapon skills
    /// exceeds 100%, every basic attack is replaced by a weapon skill and the
    /// chances determine their relative frequency (each chance scaled by
    /// 100/total). Below 100% the chances are unchanged and the basic attack
    /// fills the remainder.
    pub fn wps_renormalize(chances: &[f32]) -> Vec<f32> {
        let total: f32 = chances.iter().sum();
        if total <= 100.0 {
            chances.to_vec()
        } else {
            chances.iter().map(|c| c * 100.0 / total).collect()
        }
    }

    /// The default basic attack (mirrors `records/skills/default/
    /// defaultwpbasicattack.dbr`: 100% weapon damage, no flat): the weapon
    /// pool entry every WPS and default-attack replacer replace.
    fn default_attack_skill(&self) -> Skill {
        let mut stats = Vec::new();
        if let Some(idx) = self.vocab.get("weaponDamagePct") {
            stats.push((idx, 100.0));
        }
        Skill {
            path: "records/skills/default/defaultwpbasicattack.dbr".to_string(),
            type_name: "Skill_WPAttack_BasicAttack".to_string(),
            name: "Default Attack".to_string(),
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

    fn deadly_momentum<'b>(
        &'b self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        skill: &Skill,
    ) -> Option<(&'b Skill, &'b [SparseStat])> {
        if skill.path != "records/skills/playerclass01/cadence1.dbr" {
            return None;
        }
        let buff = self.find_skill("records/skills/playerclass01/cadence3.dbr")?;
        if prepared
            .build()
            .skills
            .points
            .get(&buff.path)
            .copied()
            .unwrap_or(0)
            == 0
        {
            return None;
        }
        let rank = self.effective_skill_level_prepared(prepared, buff);
        Some((buff, self.skill_at(buff, rank)))
    }

    pub(crate) fn deadly_momentum_trauma<'b>(
        &'b self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        skill: &Skill,
        base: &[f32],
        rate: f32,
        rows: &[AttackMixRow],
        target: &TargetProfile,
        rr: &RrTerms,
    ) -> Option<(&'b str, f32)> {
        let finale = skill.charged_finale_weight()?;
        let (buff, stats) = self.deadly_momentum(prepared, skill)?;
        let phys = damage::PHYS as usize;
        let stat = |idx| {
            stats
                .iter()
                .filter(|&&(i, _)| i == idx)
                .map(|&(_, v)| v)
                .sum::<f32>()
        };
        let global = |idx| base.get(usize::from(idx)).copied().unwrap_or(0.0);
        let duration = stat(self.refs.dot_duration[phys])
            * (1.0 + global(self.refs.dot_duration_mod[phys]).max(-100.0) / 100.0);
        let uptime = (rate * finale * buff.duration_seconds).clamp(0.0, 1.0);
        let weapon_share: f32 = rows
            .iter()
            .map(|row| row.weight * row.weapon_damage_scale)
            .sum();
        let min = stat(self.refs.dot_min[phys]);
        let max = stat(self.refs.dot_max[phys]);
        let per_second = (min + if max > 0.0 { max } else { min }) * 0.5;
        let bonus = 1.0 + global(self.refs.dot_pct[phys]) / 100.0;
        let resist = damage::effective_resist(
            target.resists[phys],
            rr.stack[phys],
            rr.reduced[phys],
            rr.flat[phys],
        );
        let trauma = per_second
            * bonus
            * (rate * duration).min(1.0)
            * weapon_share
            * uptime
            * (1.0 - resist);
        (trauma > 0.0).then_some((buff.path.as_str(), trauma))
    }

    /// The attack mix of a weapon-pool (default-attack-driven) main skill:
    /// every allocated WPS at its renormalized chance, the basic attack
    /// (the default attack, or the allocated default-attack replacer)
    /// filling the remainder, and — for charged-finale mains (Cadence) —
    /// the finale hit every `chargeLevel + 1` attacks.
    ///
    /// Rows sum to weight 1.0; each row carries its pre-resist hit.
    #[allow(clippy::needless_range_loop)]

    pub(crate) fn compute_attack_mix_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],

        skill: &Skill,
        combat_stats: &[SparseStat],
        gear_convs: &[(u8, u8, f32)],
        level: u8,
    ) -> Vec<AttackMixRow> {
        let build = prepared.build();
        let finale = skill.charged_finale_weight();
        let momentum_pools = finale.and_then(|weight| {
            let (buff, stats) = self.deadly_momentum(prepared, skill)?;
            let sheet = charsheet::compute_sheet_refs(base, &self.sheet_refs);
            let rate = self.main_hand_base_aps(build) * sheet.attack_speed_pct / 100.0;
            let uptime = (rate * weight * buff.duration_seconds).clamp(0.0, 1.0);
            let scaled: Vec<_> = stats.iter().map(|&(i, v)| (i, v * uptime)).collect();
            let mut active = base.to_vec();
            let mut active_min = min_only.to_vec();
            for &(i, v) in &scaled {
                active[i as usize] += v;
            }
            self.accumulate_min_only(&mut active_min, &scaled, None);
            Some((active, active_min))
        });
        let (base, min_only) = momentum_pools
            .as_ref()
            .map_or((base, min_only), |(b, m)| (b.as_slice(), m.as_slice()));
        let mut rows: Vec<AttackMixRow> = Vec::new();
        let mut scratch = Vec::new();
        let mut wps: Vec<(&Skill, u8, f32)> = Vec::new();
        for tree in self.trees {
            for w in &tree.skills {
                if !w.type_name.starts_with("Skill_WPAttack") {
                    continue;
                }
                let Some(&pts) = build.skills.points.get(&w.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&w.path)).min(w.ultimate);
                let stats = self.skill_at(w, level);
                let chance: f32 = stats
                    .iter()
                    .filter(|(i, _)| self.refs.wps_chance != u16::MAX && *i == self.refs.wps_chance)
                    .map(|(_, v)| *v)
                    .sum();
                if chance > 0.0 {
                    wps.push((w, level, chance));
                }
            }
        }
        // Item-granted weapon-pool attacks (e.g. Barrelsmith's
        // Crossfire/Salvo/Duelist) join the pool exactly like allocated
        // class-tree WPS; their level is the grant's resolved level.
        for grant in self.resolved_grants(build) {
            if !matches!(grant.class, GrantClass::Wps) {
                continue;
            }
            let Some(w) = self.items.grants.skill(&grant.skill) else {
                continue;
            };
            let stats = w
                .level_stats
                .get(
                    (grant.level as usize)
                        .saturating_sub(1)
                        .min(w.level_stats.len().saturating_sub(1)),
                )
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let chance: f32 = stats
                .iter()
                .filter(|(i, _)| self.refs.wps_chance != u16::MAX && *i == self.refs.wps_chance)
                .map(|(_, v)| *v)
                .sum();
            if chance > 0.0 {
                wps.push((w, grant.level, chance));
            }
        }
        let chances: Vec<f32> = wps.iter().map(|(_, _, c)| *c).collect();
        let effective = Self::wps_renormalize(&chances);
        for ((w, wlevel, _), chance) in wps.iter().zip(effective.iter()) {
            let inputs =
                self.collect_skill_inputs_prepared(prepared, base, w, combat_stats, &mut scratch);
            let row_base = if finale.is_some() { &scratch } else { base };
            let hr = self.compute_hit(row_base, min_only, &inputs, gear_convs, build, *wlevel, w);
            rows.push(AttackMixRow {
                path: w.path.clone(),
                weight: *chance / 100.0,
                hit: hr.hit,
                rata_pct: self.rata_pct(&inputs.stats),
                weapon_damage_scale: hr.wpct_factor,
                weapon_effect_scale: hr.weapon_effect_scale,
                leech_sources: inputs.leech_sources,
            });
        }
        let wps_total: f32 = effective.iter().sum();
        let basic_chance = (100.0 - wps_total).max(0.0) / 100.0;
        // The basic attack of the pool: the main skill's own hit when it IS
        // the default-attack replacer or the default attack itself, else the
        // plain default attack (100% weapon damage).
        let basic_skill = if skill.type_name == "Skill_WeaponPool_BasicAttack"
            || skill.type_name == "Skill_WeaponPool_Default"
        {
            skill.clone()
        } else {
            self.default_attack_skill()
        };
        let basic_level = if basic_skill.path == "records/skills/default/defaultwpbasicattack.dbr" {
            1
        } else {
            level
        };
        let basic_inputs = self.collect_skill_inputs_prepared(
            prepared,
            base,
            &basic_skill,
            combat_stats,
            &mut scratch,
        );
        let basic_hit = self.compute_hit(
            if finale.is_some() { &scratch } else { base },
            min_only,
            &basic_inputs,
            gear_convs,
            build,
            basic_level,
            &basic_skill,
        );
        if basic_chance > 0.0 {
            rows.push(AttackMixRow {
                path: basic_skill.path.clone(),
                weight: basic_chance,
                hit: basic_hit.hit,
                rata_pct: self.rata_pct(&basic_inputs.stats),
                weapon_damage_scale: basic_hit.wpct_factor,
                weapon_effect_scale: basic_hit.weapon_effect_scale,
                leech_sources: basic_inputs.leech_sources,
            });
        }
        // Charged-finale mains: the finale hits every chargeLevel + 1
        // attacks; the non-finale hits are the pool above.
        if let Some(weight) = finale {
            for row in rows.iter_mut() {
                row.weight *= 1.0 - weight;
            }
            let inputs = self.collect_skill_inputs_prepared(
                prepared,
                base,
                skill,
                combat_stats,
                &mut scratch,
            );
            let hr = self.compute_hit(&scratch, min_only, &inputs, gear_convs, build, level, skill);
            rows.push(AttackMixRow {
                path: skill.path.clone(),
                weight,
                hit: hr.hit,
                rata_pct: self.rata_pct(&inputs.stats),
                weapon_damage_scale: hr.wpct_factor,
                weapon_effect_scale: hr.weapon_effect_scale,
                leech_sources: inputs.leech_sources,
            });
        }
        rows
    }

    /// The default-attack filler mix: the weapon-pool
    /// rows that a non-weapon-pool main's idle-window attacks roll through —
    /// every allocated class-tree WPS at its renormalized chance, every
    /// granted WPS, and the plain default attack filling the remainder.
    /// Identical machinery to a weapon-pool main's attack mix, evaluated
    /// against the synthetic basic attack.
    pub fn default_attack_mix(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        combat_stats: &[SparseStat],
        gear_convs: &[(u8, u8, f32)],
    ) -> Vec<AttackMixRow> {
        let prepared = self.prepare_gear_bonuses(build);
        self.default_attack_mix_prepared(&prepared, base, min_only, combat_stats, gear_convs)
    }

    pub(crate) fn default_attack_mix_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],

        combat_stats: &[SparseStat],
        gear_convs: &[(u8, u8, f32)],
    ) -> Vec<AttackMixRow> {
        let basic = self.default_attack_skill();
        self.compute_attack_mix_prepared(
            prepared,
            base,
            min_only,
            &basic,
            combat_stats,
            gear_convs,
            1,
        )
    }

    /// The equipped main hand's base attacks-per-second from its speed tag
    /// (1.5 when no tagged main hand is equipped).
    pub fn main_hand_base_aps(&self, build: &Build) -> f32 {
        if let Some(mh) = build.gear.items.get(&Slot::MainHand)
            && let Some(item) = self
                .items
                .by_path
                .get(mh)
                .and_then(|&id| self.items.items.get(id as usize))
            && let Some(tag) = &item.attack_speed_tag
        {
            damage::weapon_aps(Some(tag), item.base_attack_speed)
        } else {
            1.5
        }
    }

    /// The default-attack cadence: one attack every
    /// `1 / (main-hand APS x sheet % attack speed)` seconds — the same
    /// weapon-rate model the scheduler applies to weapon-pool skills.
    pub fn default_attack_interval(&self, build: &Build, sheet: &Sheet) -> f64 {
        let aps = self.main_hand_base_aps(build) * sheet.attack_speed_pct / 100.0;
        1.0 / aps.max(0.001) as f64
    }

    /// Allocated on-hit retaliation attacks (e.g. Counterstrike): skills
    /// with `onHitActivationChance` whose retaliation attack fires back when
    /// the character is hit. The returned hits include their RATA share; the
    /// DPS is `chance x hit` summed over incoming attacks (scenario input).
    pub fn retaliation_attacks(
        &self,
        base: &[f32],
        min_only: &[f32],
        build: &Build,
        combat_stats: &[SparseStat],
        context: &DpsContext<'_>,
        skill_scratch: &mut Vec<f32>,
    ) -> Vec<RetaliationAttack> {
        let prepared = self.prepare_gear_bonuses(build);
        self.retaliation_attacks_prepared(
            &prepared,
            base,
            min_only,
            combat_stats,
            context,
            skill_scratch,
        )
    }

    pub(crate) fn retaliation_attacks_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &[f32],
        min_only: &[f32],

        combat_stats: &[SparseStat],
        context: &DpsContext<'_>,
        skill_scratch: &mut Vec<f32>,
    ) -> Vec<RetaliationAttack> {
        let build = prepared.build();
        let mut out = Vec::new();
        let gear_convs = self.gear_conversions(build, context.include_set_bonuses);
        for (path, &pts) in &build.skills.points {
            if pts == 0 {
                continue;
            }
            let Some(skill) = self.find_skill(path) else {
                continue;
            };
            let level = (pts + prepared.skill_bonus(&skill.path)).min(skill.ultimate);
            let stats = self.skill_at(skill, level);
            let chance: f32 = stats
                .iter()
                .filter(|(i, _)| {
                    self.refs.on_hit_chance != u16::MAX && *i == self.refs.on_hit_chance
                })
                .map(|(_, v)| *v)
                .sum();
            if chance <= 0.0 {
                continue;
            }
            let inputs = self.collect_skill_inputs_prepared(
                prepared,
                base,
                skill,
                combat_stats,
                skill_scratch,
            );
            let hr = self.compute_hit(base, min_only, &inputs, &gear_convs, build, level, skill);
            let rata = self.rata_pct(&inputs.stats);
            let mut hit = hr.hit;
            if rata > 0.0 {
                let retal = self.compute_retaliation_prepared(prepared, base);
                for t in 0..N_TYPES {
                    hit[t] += retal[t] * rata / 100.0;
                }
            }
            out.push(RetaliationAttack {
                path: skill.path.clone(),
                chance: chance.clamp(0.0, 100.0) / 100.0,
                hit,
            });
        }
        out
    }

    /// Whether the build allocates any pet-scaling spawn skill.
    pub fn has_allocated_pets(&self, build: &Build) -> bool {
        self.trees.iter().flat_map(|t| &t.skills).any(|s| {
            s.pet_spawn.is_some() && build.skills.points.get(&s.path).copied().unwrap_or(0) > 0
        })
    }

    /// Pet-scaling pets (summoned `Pet` spawns) evaluated in isolation: the
    /// pet's attack and innate stats at the summon level plus the
    /// `petBonusName` stats of every equipped piece. Player stats never
    /// enter the pet base and pet-bonus stats never enter the player base.
    ///
    /// Summon uptime uses the documented static default cadence; the
    /// rotation path passes its ledger cadence through
    /// [`Evaluator::pet_dps_with_cadence`] instead.
    pub fn pet_dps(&self, build: &Build, target: &TargetProfile, rr: &RrTerms) -> Vec<PetDps> {
        let prepared = self.prepare_gear_bonuses(build);
        self.pet_dps_prepared(&prepared, target, rr)
    }

    pub(crate) fn pet_dps_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        target: &TargetProfile,
        rr: &RrTerms,
    ) -> Vec<PetDps> {
        self.pet_dps_with_optional_cadence(prepared, target, rr, None)
    }

    /// [`Evaluator::pet_dps`] with the rotation ledger's resummon cadence:
    /// `cadence[path]` is the summon skill's achieved casts-per-second in
    /// the simulated window. A temporary pet's uptime then derives from the
    /// actual resummon cadence instead of the static default assumption.
    pub fn pet_dps_with_cadence(
        &self,
        build: &Build,
        target: &TargetProfile,
        rr: &RrTerms,
        cadence: &HashMap<String, f64>,
    ) -> Vec<PetDps> {
        let prepared = self.prepare_gear_bonuses(build);
        self.pet_dps_with_cadence_prepared(&prepared, target, rr, cadence)
    }

    pub(crate) fn pet_dps_with_cadence_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,

        target: &TargetProfile,
        rr: &RrTerms,
        cadence: &HashMap<String, f64>,
    ) -> Vec<PetDps> {
        self.pet_dps_with_optional_cadence(prepared, target, rr, Some(cadence))
    }

    #[allow(clippy::too_many_arguments)]
    fn player_scaled_summon_dps(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        summon: &Skill,
        pet: &gd_model::skills::PetSpawn,
        level: u8,
        base: &[f32],
        target: &TargetProfile,
        rr: &RrTerms,
        cadence: Option<&HashMap<String, f64>>,
        include_set_conversions: bool,
    ) -> PetDps {
        let build = prepared.build();
        // Keep the summon path for its effective rank and equipped modifier
        // scope. Its actor's attack supplies the actual damage tables.
        let mut attack = (*pet.attack).clone();
        attack.path.clone_from(&summon.path);
        attack.ultimate = summon.ultimate;
        attack.modifiers.clone_from(&summon.modifiers);
        for node in &pet.modifier_nodes {
            if !attack.modifiers.contains(node) {
                attack.modifiers.push(node.clone());
            }
        }
        let mut scratch = Vec::new();
        let inputs = self.collect_skill_inputs_prepared(prepared, base, &attack, &[], &mut scratch);
        let gear_conversions = self.gear_conversions(build, include_set_conversions);
        let hit_result = self.compute_hit_inner(
            &scratch,
            &[],
            &inputs,
            &gear_conversions,
            build,
            level,
            &attack,
            true,
        );
        let sheet = charsheet::compute_sheet_refs(&scratch, &self.sheet_refs);
        let crit = damage::crit_mult(sheet.oa, target.da, sheet.crit_damage_pct);
        let aura = attack.type_name.starts_with("Skill_Buff");
        // Aura pulse period is engine-default on records such as Thermite
        // Mine. Use one pulse/second when the records supply no interval.
        let base_interval = if aura {
            1.0
        } else if attack.cast_time_seconds > 0.0 {
            attack.cast_time_seconds
        } else {
            1.0 / damage::base_aps(
                pet.attack_speed_tag
                    .as_deref()
                    .unwrap_or("CharacterAttackSpeedAverage"),
            )
        };
        let sum_stat = |stats: &[SparseStat], name: &str| {
            self.vocab.get(name).map_or(0.0, |idx| {
                stats
                    .iter()
                    .filter(|(i, _)| *i == idx)
                    .map(|(_, v)| *v)
                    .sum()
            })
        };
        let authored_interval = sum_stat(inputs.main_skill_stats, "duration");
        let interval = if aura && authored_interval > 0.0 {
            authored_interval
        } else {
            base_interval
        };
        let rate = 1.0 / interval.max(attack.cooldown_seconds);
        let mut hit = hit_result.hit;
        for (t, value) in hit.iter_mut().enumerate() {
            let resist =
                damage::effective_resist(target.resists[t], rr.stack[t], rr.reduced[t], rr.flat[t]);
            *value *= 1.0 - resist;
            if t == damage::PHYS as usize {
                *value *= damage::armor_factor_post_resist(
                    target.armor,
                    target.absorption / 100.0,
                    *value,
                );
            }
            *value *= crit;
        }
        let mut dot =
            self.compute_dot_inner(&scratch, &inputs, rate, target, rr, Some(&gear_conversions));
        for value in &mut dot {
            *value *= crit;
        }

        let summon_stats = self.skill_at(summon, level);
        let modifier_stat = |name| {
            inputs
                .item_modifiers
                .iter()
                .map(|m| sum_stat(&m.stats, name))
                .sum::<f32>()
        };
        let limit = (sum_stat(summon_stats, "petLimit") + modifier_stat("petLimit")).max(1.0);
        let burst =
            (sum_stat(summon_stats, "petBurstSpawn") + modifier_stat("petBurstSpawn")).max(1.0);
        let ttl = pet.ttl_seconds.unwrap_or(0.0) + modifier_stat("spawnObjectsTimeToLive");
        let ledger_rate = cadence.and_then(|rates| rates.get(&summon.path)).copied();
        let (active_count, uptime_source) = if ttl > 0.0 {
            let cooldown = (sum_stat(summon_stats, "skillCooldownTime")
                + modifier_stat("skillCooldownTime"))
                * (1.0 - sheet.cooldown_reduction_pct / 100.0).max(0.0);
            let cast = summon.cast_time_seconds * 100.0 / sheet.cast_speed_pct.max(1.0);
            let (casts_per_sec, source) = match ledger_rate {
                Some(rate) => (rate as f32, gd_model::skills::UptimeSource::RotationLedger),
                None => (
                    1.0 / cooldown.max(cast).max(0.001),
                    gd_model::skills::UptimeSource::StaticCadence,
                ),
            };
            ((ttl * casts_per_sec * burst).clamp(0.0, limit), source)
        } else {
            (limit, gd_model::skills::UptimeSource::Permanent)
        };
        let dps = (hit.iter().sum::<f32>() * rate + dot.iter().sum::<f32>()) * active_count;
        PetDps {
            name: summon.name.clone(),
            path: summon.path.clone(),
            level,
            rate,
            attack_speed_pct: 100.0,
            oa: sheet.oa,
            crit,
            hit,
            dot,
            dps,
            uptime: active_count / limit,
            uptime_source,
            pet_bonus_sources: 0,
            class_bonus_applications: Vec::new(),
        }
    }

    fn pet_dps_with_optional_cadence(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        target: &TargetProfile,
        rr: &RrTerms,
        cadence: Option<&HashMap<String, f64>>,
    ) -> Vec<PetDps> {
        let build = prepared.build();
        let base = if self
            .trees
            .iter()
            .flat_map(|tree| &tree.skills)
            .any(|skill| {
                skill
                    .pet_spawn
                    .as_ref()
                    .is_some_and(|pet| pet.scales_with_player())
                    && build
                        .skills
                        .points
                        .get(&skill.path)
                        .is_some_and(|&rank| rank > 0)
            }) {
            let cfg = CharConfig::from_allocations(build.level, build.attributes, build.mastery);
            let (mut base, mut min_only, _) = fold_build_base_prepared(prepared, &cfg);
            if self.has_timed_buffs(build) {
                let fold = self.timed_buff_fold_prepared(prepared);
                self.apply_timed_buff_fold(&fold, &mut base, &mut min_only);
            }
            base
        } else {
            Vec::new()
        };
        self.pet_dps_inner_prepared(prepared, target, rr, cadence, &base, true)
    }

    fn pet_dps_inner_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,

        target: &TargetProfile,
        rr: &RrTerms,
        cadence: Option<&HashMap<String, f64>>,
        player_base: &[f32],
        include_set_conversions: bool,
    ) -> Vec<PetDps> {
        let build = prepared.build();
        let class_pet_bonus_applications: Vec<PetBonusApplication> = self
            .active_pet_bonus_sources(prepared)
            .into_iter()
            .filter_map(|source| {
                source.stats.map(|stats| PetBonusApplication {
                    skill_path: source.skill_path,
                    bonus_path: source.bonus_path,
                    rank: source.rank,
                    stats,
                })
            })
            .collect();
        let mut out = Vec::new();
        for tree in self.trees {
            for summon in &tree.skills {
                let Some(pet) = &summon.pet_spawn else {
                    continue;
                };
                let Some(&pts) = build.skills.points.get(&summon.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&summon.path))
                    .min(summon.ultimate)
                    .max(1);
                if pet.scales_with_player() {
                    out.push(self.player_scaled_summon_dps(
                        prepared,
                        summon,
                        pet,
                        level,
                        player_base,
                        target,
                        rr,
                        cadence,
                        include_set_conversions,
                    ));
                    continue;
                }
                let pet_level = (level as usize).saturating_sub(1);
                let attack_stats =
                    &pet.attack.level_stats[pet_level.min(pet.attack.level_stats.len() - 1)];
                // Pet-side % bonuses: the innate growth passive at the pet
                // level plus every equipped pet-bonus record.
                let mut pet_base = vec![0.0; self.vocab.len()];
                let mut bonus_sources = 0usize;
                if let Some(innate) = &pet.innate {
                    let idx = pet_level.min(innate.level_stats.len() - 1);
                    for &(i, v) in &innate.level_stats[idx] {
                        pet_base[i as usize] += v;
                    }
                }
                // Tree-allocated pet-modifier nodes: their arrays resolve
                // through petSkillName to
                // the pet's own skill, so an allocated node scales the pet
                // exactly like the innate pool. A node whose target IS the
                // modeled attack/innate record is skipped (those pools are
                // already consumed above). The authored weaponDamagePct on
                // claw-style upgrades has no modeled analog for pets (no
                // weapon pool) and stays out of the fold.
                for node_path in &pet.modifier_nodes {
                    let Some(&pts) = build.skills.points.get(node_path) else {
                        continue;
                    };
                    if pts == 0 {
                        continue;
                    }
                    let Some(node) = self.find_skill(node_path) else {
                        continue;
                    };
                    let target = node
                        .links
                        .iter()
                        .find(|(f, _)| f == "petSkillName")
                        .map(|(_, t)| t.as_str());
                    let is_attack = target == Some(pet.attack.path.as_str());
                    let is_innate = pet
                        .innate
                        .as_deref()
                        .is_some_and(|inn| target == Some(inn.path.as_str()));
                    if is_attack || is_innate {
                        continue;
                    }
                    bonus_sources += 1;
                    let lvl = (pts + prepared.skill_bonus(node_path))
                        .min(node.ultimate)
                        .max(1) as usize;
                    let idx = (lvl.saturating_sub(1)).min(node.level_stats.len() - 1);
                    for &(i, v) in &node.level_stats[idx] {
                        pet_base[i as usize] += v;
                    }
                }
                let class_bonus_applications = class_pet_bonus_applications.clone();
                for application in &class_bonus_applications {
                    for &(i, value) in &application.stats {
                        pet_base[i as usize] += value;
                    }
                }
                for slot in gd_model::items::SLOTS {
                    let Some(path) = build.gear.items.get(slot) else {
                        continue;
                    };
                    let item = self
                        .items
                        .by_path
                        .get(path)
                        .and_then(|&id| self.items.items.get(id as usize));
                    let mut fold = |stats: &[SparseStat]| {
                        if stats.is_empty() {
                            return;
                        }
                        bonus_sources += 1;
                        for &(i, v) in stats {
                            pet_base[i as usize] += v;
                        }
                    };
                    if let Some(item) = item {
                        fold(&item.pet_bonus);
                    }
                    for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                        if let Some(apath) = affix_map.get(slot)
                            && let Some(affix) = self.find_affix(apath)
                        {
                            fold(&affix.pet_bonus);
                        }
                    }
                    if let Some(apath) = build.gear.ascended.get(slot)
                        && let Some(affix) = self.find_affix(apath)
                    {
                        fold(&affix.pet_bonus);
                    }
                    if let Some(apath) = build.gear.augment.get(slot)
                        && let Some(aug) = self.find_augment(apath)
                    {
                        fold(&aug.pet_bonus);
                    }
                    if let Some(cpath) = build.gear.component.get(slot)
                        && let Some(comp) = self.find_component(cpath)
                    {
                        fold(&comp.pet_bonus);
                    }
                }
                if let Some(path) = build.gear.relic_bonus.as_deref()
                    && let Some(bonus) = self
                        .items
                        .relic_bonuses
                        .iter()
                        .find(|candidate| candidate.path == path)
                    && !bonus.pet_bonus.is_empty()
                {
                    bonus_sources += 1;
                    for &(i, v) in &bonus.pet_bonus {
                        pet_base[i as usize] += v;
                    }
                }
                let r = &self.refs;
                // `% Offensive Ability` granted to the pet (pet pool).
                let oa_mod = self
                    .vocab
                    .get("characterOffensiveAbilityModifier")
                    .unwrap_or(u16::MAX);
                let at = |idx: u16| {
                    if idx == u16::MAX {
                        0.0
                    } else {
                        pet_base[idx as usize]
                    }
                };
                // Pet attack speed: the same
                // stat fields the player sheet uses, read out of the pet's
                // own pool (innate growth + equipped pet-bonus records; 83
                // of 903 pet-bonus records carry
                // `characterAttackSpeedModifier`). The percentage rule and
                // the cap constant are the capture-validated player ones;
                // pets share the engine's speed pipeline. Assumption: the
                // 200% cap applies to pets too (no contradicting data).
                let speed_cap = gd_model::charsheet::ATTACK_SPEED_CAP_PERCENT
                    + at(self.sheet_refs.atk_speed_max_mod);
                let attack_speed_pct = (100.0 + at(r.atk_speed) + at(r.total_speed)).min(speed_cap);
                let base_rate = damage::base_aps(
                    pet.attack_speed_tag
                        .as_deref()
                        .unwrap_or("CharacterAttackSpeedAverage"),
                );
                let rate = base_rate * attack_speed_pct / 100.0;
                // Pet OA percentage modifiers add as percentage points,
                // then scale the bio-derived base once, matching the player
                // sheet lane; they are not flat OA.
                // Pet crit: pet monster records carry `criticalHitSound` and
                // 83 pet-bonus records carry `offensiveCritDamageModifier`,
                // so pets roll the engine's shared OA-vs-DA crit table.
                // Base OA comes from the bio equation `(charLevel*A)+B`
                // (fail-closed to 0 when the shape differs); % OA and % crit
                // damage come from the pet pool. The crit multiplier uses
                // the player-validated tiers; not capture-validated on a
                // pet, so this term is Modeled confidence.
                // Assumption: DoTs crit like direct hits here, mirroring the
                // player DPS pipeline's convention.
                let oa_base = pet.base_oa.map_or(0.0, |(a, b)| a * level as f32 + b);
                let oa = oa_base * (1.0 + at(oa_mod) / 100.0);
                // No derivable OA at all -> no crit roll either: fail closed
                // to a neutral multiplier instead of inventing the low-PTH
                // reduced-damage band for an unknown value.
                let crit = if oa > 0.0 {
                    damage::crit_mult(oa, target.da, at(r.crit_dmg))
                } else {
                    1.0
                };
                let mut pct = [0.0f32; N_TYPES];
                for (t, slot) in pct.iter_mut().enumerate() {
                    *slot = at(r.pct[t]).max(0.0);
                }
                let global = at(r.dmg_mult) + at(r.total_dmg);
                let mut flat = [0.0f32; N_TYPES];
                for (t, slot) in flat.iter_mut().enumerate() {
                    let mut mn = 0.0f32;
                    let mut mx = 0.0f32;
                    for &(i, v) in attack_stats {
                        if r.flat_min[t] != u16::MAX && i == r.flat_min[t] {
                            mn += v;
                        } else if r.flat_max[t] != u16::MAX && i == r.flat_max[t] {
                            mx += v;
                        }
                    }
                    *slot = (mn + if mx > 0.0 { mx } else { mn }) * 0.5;
                }
                let mut hit = [0.0f32; N_TYPES];
                let mut dot = [0.0f32; N_TYPES];
                for t in 0..N_TYPES {
                    let resist = damage::effective_resist(
                        target.resists[t],
                        rr.stack[t],
                        rr.reduced[t],
                        rr.flat[t],
                    );
                    let direct = flat[t] * (1.0 + (pct[t] + global).max(0.0) / 100.0);
                    let post_resist = direct * (1.0 - resist);
                    let mut d = post_resist;
                    if t as u8 == damage::PHYS {
                        d *= damage::armor_factor_post_resist(
                            target.armor,
                            target.absorption / 100.0,
                            post_resist,
                        );
                    }
                    hit[t] = d * crit;
                    if r.dot_min[t] != u16::MAX || r.dot_max[t] != u16::MAX {
                        let mut mn = 0.0f32;
                        let mut mx = 0.0f32;
                        let mut duration = 0.0f32;
                        for &(i, v) in attack_stats {
                            if r.dot_min[t] != u16::MAX && i == r.dot_min[t] {
                                mn += v;
                            } else if r.dot_max[t] != u16::MAX && i == r.dot_max[t] {
                                mx += v;
                            } else if r.dot_duration[t] != u16::MAX && i == r.dot_duration[t] {
                                duration = v;
                            }
                        }
                        if (mn + mx) > 0.0 && duration > 0.0 {
                            let per_second = (mn + if mx > 0.0 { mx } else { mn })
                                * 0.5
                                * (1.0 + (pct[t] + global).max(0.0) / 100.0);
                            dot[t] =
                                per_second * (1.0 - resist) * (rate * duration).min(1.0) * crit;
                        }
                    }
                }
                // Summon uptime. Permanent pets
                // (no authored `spawnObjectsTimeToLive`) are always up —
                // data-backed, not an approximation. A temporary pet is up
                // `min(1, lifespan / recast interval)` of the time: the
                // rotation ledger's achieved cast rate when one ran, else
                // the static default cadence `max(cooldown, cast time)` (the
                // fastest sustainable resummon; raw cooldown without CDR is
                // the conservative direction, and recast energy cost is
                // ignored).
                let (uptime, uptime_source) = match pet.ttl_seconds {
                    None => (1.0, gd_model::skills::UptimeSource::Permanent),
                    Some(ttl) => {
                        let ledger_rate = cadence
                            .and_then(|c| c.get(&summon.path))
                            .copied()
                            .filter(|&rate| rate > 0.0);
                        match ledger_rate {
                            Some(casts_per_sec) => (
                                (ttl / (casts_per_sec as f32).recip()).min(1.0),
                                gd_model::skills::UptimeSource::RotationLedger,
                            ),
                            None => {
                                let stats = self.skill_at(summon, level);
                                let cooldown = stats
                                    .iter()
                                    .filter(|(i, _)| *i == r.cooldown)
                                    .map(|(_, v)| *v)
                                    .sum::<f32>();
                                let cast = if summon.cast_time_default > 0.0 {
                                    summon.cast_time_default
                                } else {
                                    summon.cast_time_seconds
                                };
                                let interval = cooldown.max(cast).max(0.001);
                                (
                                    (ttl / interval).min(1.0),
                                    gd_model::skills::UptimeSource::StaticCadence,
                                )
                            }
                        }
                    }
                };
                let dps: f32 = (hit.iter().sum::<f32>() * rate + dot.iter().sum::<f32>()) * uptime;
                out.push(PetDps {
                    name: summon.name.clone(),
                    path: summon.path.clone(),
                    level,
                    rate,
                    attack_speed_pct,
                    oa,
                    crit,
                    hit,
                    dot,
                    dps,
                    uptime,
                    uptime_source,
                    pet_bonus_sources: bonus_sources,
                    class_bonus_applications,
                });
            }
        }
        out
    }

    /// Resolve the currently active class pet-bonus links once for both the
    /// evaluator fold and confidence reporting. `None` stats means the source
    /// path is retained but its target or template is unsupported/unresolved;
    /// `Some(empty)` is a successfully resolved zero payload.
    pub(crate) fn active_pet_bonus_sources(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ) -> Vec<ActivePetBonusSource> {
        let build = prepared.build();
        let active_exclusive = self.active_exclusive_path(build);
        let mut seen_sources = std::collections::HashSet::new();
        let mut out = Vec::new();
        for class in &build.classes {
            let Some(tree) = self.try_tree(*class) else {
                continue;
            };
            for source in &tree.skills {
                let Some(&points) = build.skills.points.get(&source.path) else {
                    continue;
                };
                if points == 0
                    || !seen_sources.insert(source.path.as_str())
                    || !Self::is_permanent_sheet_skill(source)
                    || Self::is_timed_record(source)
                    || (source.exclusive && active_exclusive != Some(source.path.as_str()))
                {
                    continue;
                }
                let rank = (points + prepared.skill_bonus(&source.path)).min(source.ultimate);
                if rank == 0 {
                    continue;
                }
                for (_, bonus_path) in source
                    .links
                    .iter()
                    .filter(|(field, _)| field == "petBonusName")
                {
                    let stats = source
                        .pet_bonuses
                        .iter()
                        .find(|bonus| bonus.path == *bonus_path)
                        .map(|bonus| {
                            let index = usize::from(rank.saturating_sub(1))
                                .min(bonus.level_stats.len().saturating_sub(1));
                            bonus.level_stats.get(index).cloned().unwrap_or_default()
                        });
                    out.push(ActivePetBonusSource {
                        skill_path: source.path.clone(),
                        bonus_path: bonus_path.clone(),
                        rank,
                        stats,
                    });
                }
            }
        }
        out
    }

    /// Fold an allocated shapeshift's form stats into `base` (the
    /// form-active sheet). The form's own per-level stats apply exactly while
    /// the form is toggled; activation mechanics (cooldown, mana cost) are
    /// excluded like the sheet fold does.
    pub fn fold_form_stats(&self, base: &mut [f32], build: &Build) -> Option<u8> {
        let prepared = self.prepare_gear_bonuses(build);
        self.fold_form_stats_prepared(&prepared, base)
    }

    pub(crate) fn fold_form_stats_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
        base: &mut [f32],
    ) -> Option<u8> {
        let build = prepared.build();
        for tree in self.trees {
            for skill in &tree.skills {
                if skill.type_name != "Skill_Shapeshift" {
                    continue;
                }
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&skill.path))
                    .min(skill.ultimate)
                    .max(1);
                for &(i, v) in self.skill_at(skill, level) {
                    if i == self.refs.cooldown
                        || i == self.refs.mana_cost
                        || i == self.refs.cooldown_reduction_modifier
                        || i == self.refs.mana_cost_reduction_modifier
                    {
                        continue;
                    }
                    base[i as usize] += v;
                }
                return Some(level);
            }
        }
        None
    }

    /// Uptime of an allocated shapeshift form: with an active duration and a
    /// cooldown the form is active `min(1, duration / cooldown)` of the time;
    /// without duration data the form is a toggle held indefinitely.
    pub fn form_uptime(&self, build: &Build) -> f32 {
        let prepared = self.prepare_gear_bonuses(build);
        self.form_uptime_prepared(&prepared)
    }

    pub(crate) fn form_uptime_prepared(
        &self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    ) -> f32 {
        let build = prepared.build();
        for tree in self.trees {
            for skill in &tree.skills {
                if skill.type_name != "Skill_Shapeshift" {
                    continue;
                }
                let Some(&pts) = build.skills.points.get(&skill.path) else {
                    continue;
                };
                if pts == 0 {
                    continue;
                }
                let level = (pts + prepared.skill_bonus(&skill.path))
                    .min(skill.ultimate)
                    .max(1);
                let stats = self.skill_at(skill, level);
                let at = |idx: u16| {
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
                let duration = at(self.refs.skill_active_duration);
                let cooldown = at(self.refs.cooldown);
                if duration > 0.0 && cooldown > 0.0 {
                    return (duration / cooldown).min(1.0);
                }
                return 1.0;
            }
        }
        1.0
    }

    /// Collect the main skill's evaluation-local inputs: its effective level,
    /// the skill's and its tree modifiers' level stats, the skill-side % terms
    /// (computed before item-modifier stats are appended — item-modifier %
    /// stats sit in the character pool, not the terms), the skill conversions,
    /// and the item skill modifiers targeting the skill's scope. Also builds
    /// the evaluation-local base overlay into `scratch`: the folded base plus
    /// combat stats and item-modifier stats. Shared by the DPS hot path and
    /// the damage ledger.
    #[allow(clippy::needless_range_loop)]
    pub fn collect_skill_inputs<'b>(
        &'b self,
        base: &[f32],
        build: &'b Build,
        skill: &'b Skill,
        combat_stats: &[SparseStat],
        scratch: &mut Vec<f32>,
    ) -> SkillInputs<'b> {
        let prepared = self.prepare_gear_bonuses(build);
        self.collect_skill_inputs_prepared(&prepared, base, skill, combat_stats, scratch)
    }

    pub(crate) fn collect_skill_inputs_prepared<'b>(
        &'b self,
        prepared: &crate::gearbonus::PreparedGearBonuses<'b, 'a>,
        base: &[f32],

        skill: &'b Skill,
        combat_stats: &[SparseStat],
        scratch: &mut Vec<f32>,
    ) -> SkillInputs<'b> {
        let build = prepared.build();
        let level = self.effective_skill_level_prepared(prepared, skill);
        // The main skill's stats plus its tree modifiers at their point
        // levels (e.g. Grenado's transmuter/modifiers, Cadence's Fighting
        // Form): their flat/%-fields apply to this skill's damage only.
        let main_skill_stats: &'b [SparseStat] = self.skill_at(skill, level);
        let mut stats: Vec<SparseStat> = main_skill_stats.to_vec();
        let mut term_slices: Vec<&[SparseStat]> = vec![main_skill_stats];
        let mut leech_sources = Vec::new();
        self.push_leech_source(&mut leech_sources, skill.path.clone(), main_skill_stats);
        let mut dot_sources: Vec<(String, Vec<SparseStat>)> =
            vec![(skill.path.clone(), main_skill_stats.to_vec())];
        let mut skill_conversions: Vec<(u8, u8, f32)> = skill.conversions.clone();
        let mut item_scope = vec![skill.path.as_str()];
        item_scope.extend(skill.modifiers.iter().map(String::as_str));
        for mod_path in &skill.modifiers {
            let Some(pts) = build.skills.points.get(mod_path) else {
                continue;
            };
            if *pts == 0 {
                continue;
            }
            if let Some(m) = self.find_skill(mod_path) {
                let level = (*pts + prepared.skill_bonus(mod_path)).min(m.ultimate);
                stats.extend_from_slice(self.skill_at(m, level));
                term_slices.push(self.skill_at(m, level));
                skill_conversions.extend(m.conversions.iter().copied());
                dot_sources.push((m.path.clone(), self.skill_at(m, level).to_vec()));
                self.push_leech_source(&mut leech_sources, m.path.clone(), self.skill_at(m, level));
            }
        }
        // Shapeshift form: when the main skill is the granted attack of an
        // allocated shape, the shape's allocated modifiers apply to it (the
        // modifier's `subSkillName` targets the granted skill; the form's
        // transmuter converts the granted attack).
        for shape in self.trees.iter().flat_map(|t| &t.skills) {
            let Some(&spts) = build.skills.points.get(&shape.path) else {
                continue;
            };
            if spts == 0 || !shape.grants_form_attack(&skill.path) {
                continue;
            }
            for mod_path in &shape.modifiers {
                let Some(&mpts) = build.skills.points.get(mod_path) else {
                    continue;
                };
                if mpts == 0 {
                    continue;
                }
                let Some(m) = self.find_skill(mod_path) else {
                    continue;
                };
                let targets_granted = m.sub_skill.as_deref().is_some_and(|p| p == skill.path);
                let is_form_effect = !m.conversions.is_empty();
                if !targets_granted && !is_form_effect {
                    continue;
                }
                let mlevel = (mpts + prepared.skill_bonus(mod_path)).min(m.ultimate);
                stats.extend_from_slice(self.skill_at(m, mlevel));
                term_slices.push(self.skill_at(m, mlevel));
                skill_conversions.extend(m.conversions.iter().copied());
                dot_sources.push((m.path.clone(), self.skill_at(m, mlevel).to_vec()));
                self.push_leech_source(
                    &mut leech_sources,
                    m.path.clone(),
                    self.skill_at(m, mlevel),
                );
            }
        }
        // Skill-side pool terms — the game's pool formula
        // (SkillAttributeStore):
        //     pool_total[type] = char(type) + |Value[type]|
        //                        x (1 + Modifier[type]/100)
        // `terms` holds the Value stream: the skill chain's own per-type %
        // modifiers (High Impact's offensivePhysicalModifier, Shattering
        // Blast's offensiveFireModifier, ...). `bonus` holds the Modifier
        // stream: percent modifiers authored WITH a non-zero
        // `{field}ModifierChance` (Reckless Tempest tier2_13e +250%
        // lightning @30% is the only devotion star instance;
        // Stormcaller/Savagery carry the player-tree instances). Pairing is
        // per record at the effective level: value and chance arrays index
        // identically (`skill_at` clamps min(level-1, len-1)), so both
        // coexist in one level-stat slice exactly when the level gates.
        // Bare item-skill-modifier % stats are folded into the character pool
        // below; chance-gated item modifiers join `bonus` instead.
        //
        // Each gated entry contributes its expected value to the one
        // deterministic additive percent pool.
        let mut terms = [0.0; N_TYPES];
        let mut bonus = [0.0; N_TYPES];
        let charge_scale = self.max_charge_scale(skill, level).unwrap_or(1.0);
        if charge_scale != 1.0 {
            for (_, stats) in &mut dot_sources {
                for (i, value) in stats {
                    if self.refs.dot_min.contains(i)
                        || self.refs.dot_max.contains(i)
                        || self.refs.dot_pct.contains(i)
                    {
                        *value *= charge_scale;
                    }
                }
            }
        }
        for slice in &term_slices {
            let routing = self.bonus_routing(slice);
            for &(i, v) in slice.iter() {
                // A chance-gated modifier belongs to the Modifier stream,
                // never the Value stream.
                if !routing.is_empty() && routing.machinery.contains(&i) {
                    continue;
                }
                if let Some(types) = routing.target(i) {
                    for &t in types {
                        bonus[t as usize] += v * routing.ev_factor(i) * charge_scale;
                    }
                    continue;
                }
                for t in 0..N_TYPES {
                    if self.refs.pct[t] != u16::MAX && i == self.refs.pct[t] {
                        terms[t] += v * charge_scale;
                    }
                }
            }
            // A skill record can carry its own "% Elemental Damage"; fold it
            // into fire/cold/lightning exactly like the character side does
            // below. A chance-gated elemental modifier was already routed to
            // the three bonus slots by the pass above.
            let ele_pct = self.vocab.get("offensiveElementalModifier");
            if let Some(ele) = ele_pct {
                let gated = routing.target(ele).is_some();
                if !gated {
                    let v = slice
                        .iter()
                        .filter(|(i, _)| *i == ele)
                        .map(|(_, v)| v)
                        .sum::<f32>();
                    if v != 0.0 {
                        for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
                            terms[t as usize] += v * charge_scale;
                        }
                    }
                }
            }
        }
        // Item modifiers are evaluation-local. Their stats may alter any part
        // of this skill's calculation, but must not appear on the global
        // character sheet or affect another main skill.
        let item_modifiers = self.equipped_skill_modifiers(build, &item_scope);
        scratch.clear();
        scratch.extend_from_slice(base);
        for &(idx, value) in combat_stats {
            scratch[idx as usize] += value;
        }
        // Per-source flat pooling: a Min-only (fixed-damage) source's min
        // counts in BOTH the min and the max pool (fixed damage is max = min),
        // so a fixed source coexisting with a ranged source keeps the correct
        // average. Item-modifier flat is also the ONLY skill-side flat present
        // in the folded base (the scratch overlay): the pipeline subtracts
        // exactly this portion from the global pool, never the skill's own.
        let mut flat_min_pool = [0.0; N_TYPES];
        let mut flat_max_pool = [0.0; N_TYPES];
        let mut flat_single_pool = [0.0; N_TYPES];
        let mut itemmod_flat_min = [0.0; N_TYPES];
        let mut itemmod_flat_max = [0.0; N_TYPES];
        let mut itemmod_flat_single = [0.0; N_TYPES];
        let mut mod_flat_min = [0.0; N_TYPES];
        let mut mod_flat_max = [0.0; N_TYPES];
        let mut mod_flat_single = [0.0; N_TYPES];
        #[derive(Clone, Copy, PartialEq)]
        enum FlatSource {
            Main,
            TreeMod,
            ItemMod,
        }
        let mut pool_source = |slice: &[SparseStat], source: FlatSource| {
            let scale = if source == FlatSource::ItemMod {
                1.0
            } else {
                charge_scale
            };
            for t in 0..N_TYPES {
                let mut mn = 0.0f32;
                let mut mx = 0.0f32;
                let mut sg = 0.0f32;
                for &(i, v) in slice {
                    if self.refs.flat_min[t] != u16::MAX && i == self.refs.flat_min[t] {
                        mn += v;
                    } else if self.refs.flat_max[t] != u16::MAX && i == self.refs.flat_max[t] {
                        mx += v;
                    } else if self.refs.flat[t] != u16::MAX && i == self.refs.flat[t] {
                        sg += v;
                    }
                }
                mn *= scale;
                mx *= scale;
                sg *= scale;
                flat_min_pool[t] += mn;
                flat_max_pool[t] += if mx > 0.0 { mx } else { mn };
                flat_single_pool[t] += sg;
                match source {
                    FlatSource::ItemMod => {
                        itemmod_flat_min[t] += mn;
                        itemmod_flat_max[t] += mx;
                        itemmod_flat_single[t] += sg;
                    }
                    FlatSource::TreeMod => {
                        mod_flat_min[t] += mn;
                        mod_flat_max[t] += if mx > 0.0 { mx } else { mn };
                        mod_flat_single[t] += sg;
                    }
                    FlatSource::Main => {}
                }
            }
            // Flat elemental damage splits 1/3 into each of fire, cold, and
            // lightning (official rule).
            let elemental = |idx: u16| {
                if idx == u16::MAX {
                    0.0
                } else {
                    slice
                        .iter()
                        .filter(|(i, _)| *i == idx)
                        .map(|(_, v)| *v)
                        .sum()
                }
            };
            let emn = elemental(self.refs.ele_flat_min) * scale;
            let emx = elemental(self.refs.ele_flat_max) * scale;
            let esg = elemental(self.refs.ele_flat) * scale;
            for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
                flat_min_pool[t as usize] += emn / 3.0;
                flat_max_pool[t as usize] += (if emx > 0.0 { emx } else { emn }) / 3.0;
                flat_single_pool[t as usize] += esg / 3.0;
                match source {
                    FlatSource::ItemMod => {
                        itemmod_flat_min[t as usize] += emn / 3.0;
                        itemmod_flat_max[t as usize] += emx / 3.0;
                        itemmod_flat_single[t as usize] += esg / 3.0;
                    }
                    FlatSource::TreeMod => {
                        mod_flat_min[t as usize] += emn / 3.0;
                        mod_flat_max[t as usize] += (if emx > 0.0 { emx } else { emn }) / 3.0;
                        mod_flat_single[t as usize] += esg / 3.0;
                    }
                    FlatSource::Main => {}
                }
            }
        };
        pool_source(main_skill_stats, FlatSource::Main);
        for mod_path in &skill.modifiers {
            let Some(pts) = build.skills.points.get(mod_path) else {
                continue;
            };
            if *pts == 0 {
                continue;
            }
            if let Some(m) = self.find_skill(mod_path) {
                let mlevel = (*pts + prepared.skill_bonus(mod_path)).min(m.ultimate);
                pool_source(self.skill_at(m, mlevel), FlatSource::TreeMod);
            }
        }
        for modifier in &item_modifiers {
            let routing = self.bonus_routing(&modifier.stats);
            for &(idx, value) in &modifier.stats {
                if routing.is_stream_entry(idx) {
                    if let Some(types) = routing.target(idx) {
                        let value = value * routing.ev_factor(idx);
                        for &t in types {
                            bonus[t as usize] += value;
                        }
                    }
                } else {
                    scratch[idx as usize] += value;
                }
            }
            pool_source(&modifier.stats, FlatSource::ItemMod);
            stats.extend_from_slice(&modifier.stats);
            skill_conversions.extend(modifier.conversions.iter().copied());
            dot_sources.push((modifier.modifier_skill.clone(), modifier.stats.clone()));
            self.push_leech_source(
                &mut leech_sources,
                modifier.modifier_skill.clone(),
                &modifier.stats,
            );
        }
        if skill.is_player_scaled_placement() {
            dot_sources.clear();
        }
        // Join the player-wide Modifier stream (devotion stars,
        // permanent toggles/passives and their linked buffs, granted
        // toggles/passives). The character pools keep every authored value
        // exactly as before (the engine's char(type) read is additive).
        // Deterministic scoring adds each gate's expected value to the typed
        // percent pool.
        let player_wide = self.player_wide_skill_bonus_prepared(prepared);
        for t in 0..N_TYPES {
            bonus[t] += player_wide.bonus[t];
        }
        SkillInputs {
            level,
            main_skill_stats,
            stats,
            terms,
            bonus,
            skill_conversions,
            item_modifiers,
            leech_sources,
            dot_sources,
            itemmod_flat_min,
            itemmod_flat_max,
            itemmod_flat_single,
            mod_flat_min,
            mod_flat_max,
            mod_flat_single,
            flat_min: flat_min_pool,
            flat_max: flat_max_pool,
            flat_single: flat_single_pool,
        }
    }

    pub fn gear_conversions(&self, build: &Build, include_sets: bool) -> Vec<(u8, u8, f32)> {
        let mut out = Vec::new();
        for slot in SLOTS {
            let Some(path) = build.gear.items.get(slot) else {
                continue;
            };
            if let Some(item) = self
                .items
                .by_path
                .get(path)
                .and_then(|&id| self.items.items.get(id as usize))
            {
                // The main-hand weapon's own conversions (incl. pierce ratio)
                // are already applied to the weapon damage only; applying them
                // again to the whole hit would double-count.
                if *slot != Slot::MainHand {
                    out.extend(item.conversions.iter().copied());
                }
            }
            for affix_map in [&build.gear.prefix, &build.gear.suffix] {
                if let Some(path) = affix_map.get(slot)
                    && let Some(affix) = self.find_affix(path)
                {
                    out.extend(affix.conversions.iter().copied());
                }
            }
            if let Some(path) = build.gear.ascended.get(slot)
                && let Some(affix) = self.find_affix(path)
            {
                out.extend(affix.conversions.iter().copied());
            }
            if let Some(path) = build.gear.augment.get(slot)
                && let Some(addon) = self.items.augments.iter().find(|a| a.path == *path)
            {
                out.extend(addon.conversions.iter().copied());
            }
            if let Some(path) = build.gear.component.get(slot)
                && let Some(addon) = self.items.components.iter().find(|a| a.path == *path)
            {
                out.extend(addon.conversions.iter().copied());
            }
        }
        if let Some(path) = build.gear.relic_bonus.as_deref()
            && let Some(bonus) = self
                .items
                .relic_bonuses
                .iter()
                .find(|candidate| candidate.path == path)
        {
            out.extend(bonus.conversions.iter().copied());
        }
        if include_sets {
            // Each equipped set contributes its per-piece-count conversion
            // exactly once (parallel to fold_sets).
            for (set_path, count) in self.set_piece_counts(build) {
                let Some(rec) = self.sets.get(set_path) else {
                    continue;
                };
                if let Some(&(src, dst, pct)) =
                    rec.conversions.get((count as usize).saturating_sub(1))
                {
                    out.push((src, dst, pct));
                }
            }
        }
        out
    }
}

/// The main skill's evaluation-local inputs, collected once and shared by
/// the DPS hot path and the damage ledger.
pub struct SkillInputs<'a> {
    /// Effective level (hard points + gear bonus, capped at ultimate).
    pub level: u8,
    pub main_skill_stats: &'a [SparseStat],
    /// Skill stats at their effective levels plus item-modifier stats.
    pub stats: Vec<SparseStat>,
    /// Skill-side per-type % terms (skill + tree modifiers only).
    pub terms: [f32; N_TYPES],
    /// Expected-value contribution of chance-gated percent modifiers. This
    /// joins the ordinary typed percent pool as one additive accumulator.
    pub bonus: [f32; N_TYPES],
    pub skill_conversions: Vec<(u8, u8, f32)>,
    pub item_modifiers: Vec<&'a ItemSkillModifier>,
    /// Skill-local ADCTH sources, retained separately so targeted item
    /// modifiers and skill-tree nodes remain attributable.
    pub leech_sources: Vec<LeechRateSource>,
    /// Per-source DoT terms: (source record path, level stats) for the main
    /// skill, each allocated tree modifier, and each item skill modifier.
    /// DoTs from different sources stack independently (official rule).
    pub dot_sources: Vec<(String, Vec<SparseStat>)>,
    /// Item-modifier flat damage per type (min/max/single), the portion of
    /// the folded base the skill-side flat pool also contains.
    pub itemmod_flat_min: [f32; N_TYPES],
    pub itemmod_flat_max: [f32; N_TYPES],
    pub itemmod_flat_single: [f32; N_TYPES],

    /// Tree-modifier flat damage per type (min/max/single). When the skill
    /// chain carries a conversion, modifier flat in types no conversion
    /// covers is excluded from the main hit: the game's transmuted tooltip
    /// shows a single converted line (Skyfire Grenado drops High Impact's
    /// fire from the tooltip line; the vanilla tooltip keeps it).
    pub mod_flat_min: [f32; N_TYPES],
    pub mod_flat_max: [f32; N_TYPES],
    pub mod_flat_single: [f32; N_TYPES],
    /// Skill-side flat pools, pooled per source so a Min-only (fixed) source
    /// counts in both the min and max sides.
    pub flat_min: [f32; N_TYPES],
    pub flat_max: [f32; N_TYPES],
    pub flat_single: [f32; N_TYPES],
}

#[derive(Debug, Clone)]
pub struct LeechRateSource {
    pub source: String,
    pub pct: f32,
    pub chance_pct: f32,
}

/// Type-indexed pools and the derived pre-resist hit of the damage
/// pipeline, shared between the DPS hot path and the damage ledger.
#[derive(Debug, Clone)]
pub struct HitResult {
    /// Skill-side flat damage per type (skill + tree modifiers + item
    /// skill modifiers).
    pub flat: [f32; N_TYPES],
    /// Character/gear-side flat damage per type: the folded base minus the
    /// skill-side and weapon-side flat terms.
    pub global_flat: [f32; N_TYPES],
    /// The equipped main-hand weapon's flat damage per type.
    pub weapon: [f32; N_TYPES],
    /// weaponDamagePct scaled by the two-hand factor.
    pub wpct_factor: f32,
    /// Weapon-damage effect scale for global ADCTH. This uses the authored
    /// WD%, not the two-hand damage factor, and caps effects at 100% WD.
    pub weapon_effect_scale: f32,
    /// Per-type character-side % damage bonuses (before skill-side terms).
    pub pct: [f32; N_TYPES],
    /// Global % damage (offensiveDamageMultModifier +
    /// offensiveTotalDamageModifier).
    pub global_pct: f32,
    /// Skill-side per-type % terms (skill + tree modifiers only).
    pub terms: [f32; N_TYPES],
    /// Expected-value Modifier stream per type. It is added to the same
    /// typed percent pool as character and skill terms.
    pub bonus: [f32; N_TYPES],
    /// The skill-side terms summed across types for diagnostics.
    pub terms_total: f32,
    /// Per-type damage after conversions, before % bonuses.
    pub pre_pct: [f32; N_TYPES],
    /// Per-type damage after % bonuses, before target resists.
    pub hit: [f32; N_TYPES],
    /// Per-type additive-pool multipliers used by both deterministic paths.
    pub combat_mult: [f32; N_TYPES],
    pub tooltip_mult: [f32; N_TYPES],
    /// The tooltip-semantics per-type hit: the cross-type multiplier on the
    /// hit WITHOUT the uncovered tree-modifier flat (the game's displayed
    /// line drops it; the combat hit keeps it).
    pub tooltip_hit: [f32; N_TYPES],
    /// Min/max sides of `hit` (the tooltip's displayed range): the same
    /// pipeline with the flat min/max sides carried through conversions and
    /// the % pool. In the unclamped case `(hit_min + hit_max) / 2 == hit`.
    pub hit_min: [f32; N_TYPES],
    pub hit_max: [f32; N_TYPES],
    pub is_weapon_skill: bool,
    /// Attacks per second of the equipped weapon (or unarmed 1.5).
    pub base_aps: f32,
    /// Armor piercing percent of the equipped weapon.
    pub ap_pct: f32,
}

/// Resistance-reduction terms per damage type, in Grim Dawn's three
/// families: stacking "-X% Resistance", strongest "% Reduced", and
/// strongest absolute "X Reduced".
#[derive(Debug, Clone)]
pub struct RrTerms {
    pub stack: [f32; N_TYPES],
    pub reduced: [f32; N_TYPES],
    pub flat: [f32; N_TYPES],
}

/// Cooldown, sustained rate, and cooldown-reset terms of the main skill.
#[derive(Debug, Clone)]
pub struct RateTerms {
    /// The skill's authored cooldown at its effective level.
    pub raw_cooldown: f32,
    /// Local (skill-targeted) cooldown reduction percent.
    pub local_cooldown_reduction: f32,
    /// Cooldown after local and global reduction.
    pub cooldown: f32,
    /// Sustained cast rate (charge skills: the charge-cycle rate; with a
    /// reset passive on a single-charge skill: the isolated model's rate).
    pub rate: f32,
    /// Stored charge count of the skill's charge pool (>= 1; 1 means no
    /// charge pool and the ordinary cooldown/reset rate applies).
    pub charges: f32,
    /// Sum of per-cast reset chances (uncapped).
    pub reset_chance_sum: f32,
    /// Capped per-cast reset probability (0.95).
    pub reset_chance: f32,
    /// Cast/animation time in seconds gating consecutive casts.
    pub cast_time: f32,
    /// Expected reset-chain casts per cooldown cycle, 1/(1-q).
    pub reset_chain_casts: f32,
}

/// One row of the default-attack attack mix: a weapon-pool skill (or the
/// basic attack) at its share of all default attacks, with its pre-resist
/// hit.
#[derive(Debug, Clone)]
pub struct AttackMixRow {
    pub path: String,
    /// Share of all default attacks (renormalized WPS chance, basic-attack
    /// remainder, or the finale's 1/cycle share).
    pub weight: f32,
    /// Pre-resist per-type hit of the row's skill.
    pub hit: [f32; N_TYPES],
    /// The row's own RATA percent (`retaliationDamagePct`).
    pub rata_pct: f32,
    /// Full weapon damage multiplier for weapon-delivered damage.
    pub weapon_damage_scale: f32,
    /// WD effect scale used by global ADCTH (authored WD%, capped at 100%).
    pub weapon_effect_scale: f32,
    /// ADCTH authored on this WPS/default-attack-replacer row.
    pub leech_sources: Vec<LeechRateSource>,
}

/// An allocated on-hit retaliation attack: fires at the attacker with
/// `chance` per incoming hit.
#[derive(Debug, Clone)]
pub struct RetaliationAttack {
    pub path: String,
    pub chance: f32,
    /// Pre-resist per-type hit, including the skill's RATA share.
    pub hit: [f32; N_TYPES],
}

fn dot_conversion_type(t: usize) -> bool {
    matches!(
        t as u8,
        damage::PHYS
            | damage::FIRE
            | damage::COLD
            | damage::LIGHTNING
            | damage::POISON
            | damage::VITALITY
            | damage::BLEEDING
    )
}

/// A pet-scaling pet's modeled DPS: its attack at the summon level, its own
/// % bonuses (innate growth + equipped pet-bonus records), its attack rate
/// (pet-pool attack-speed modifiers applied), the pet crit roll, and the
/// summon uptime factor. Player stats never enter the pet base.
#[derive(Debug, Clone)]
pub struct PetDps {
    pub name: String,
    pub path: String,
    pub level: u8,
    pub rate: f32,
    /// The pet's effective attack-speed percentage (100 + pet-pool
    /// modifiers, capped) that scales the tag's base rate.
    pub attack_speed_pct: f32,
    /// The pet's offensive ability (bio growth + pet-pool % OA) used for
    /// the crit roll against the target's DA.
    pub oa: f32,
    /// Expected damage multiplier of the pet's OA-vs-DA crit roll
    /// (`damage::crit_mult`), 1.0 when the pet has no derivable OA.
    pub crit: f32,
    /// Post-resist per-type per-hit damage, crit multiplier applied.
    pub hit: [f32; N_TYPES],
    /// Post-resist per-second DoT per type, crit multiplier and DoT
    /// saturation applied.
    pub dot: [f32; N_TYPES],
    /// `(hit x rate + dot) x uptime`.
    pub dps: f32,
    /// Fraction of the fight window a copy of this pet is alive.
    pub uptime: f32,
    /// How `uptime` was derived.
    pub uptime_source: gd_model::skills::UptimeSource,
    /// Number of equipped pet-bonus records folded into the pet base.
    pub pet_bonus_sources: usize,
    /// Active permanent class `petBonusName` sources folded into this pet.
    pub class_bonus_applications: Vec<PetBonusApplication>,
}

/// One typed class-skill pet-bonus source applied at its effective skill rank.
#[derive(Debug, Clone, PartialEq)]
pub struct PetBonusApplication {
    pub skill_path: String,
    pub bonus_path: String,
    pub rank: u8,
    pub stats: Vec<SparseStat>,
}

/// Active allocated class-source link shared by pet evaluation and
/// confidence. An absent stat vector retains unresolved/unsupported evidence.
pub(crate) struct ActivePetBonusSource {
    pub skill_path: String,
    pub bonus_path: String,
    pub rank: u8,
    pub stats: Option<Vec<SparseStat>>,
}

/// Fold a full build into a dense base, mirroring `Evaluator::evaluate_target`'s
/// fold order (character, gear, sets, skills, devotions), plus the combat-side
/// stats (pet debuffs) the DPS pipeline overlays. Used by the damage ledger
/// and controlled-diff harness so the ledger's base always equals the
/// evaluator's.
pub fn fold_build_base(
    ev: &Evaluator,
    build: &Build,
    cfg: &CharConfig,
) -> (Vec<f32>, Vec<f32>, Vec<SparseStat>) {
    let prepared = ev.prepare_gear_bonuses(build);
    fold_build_base_prepared(&prepared, cfg)
}

/// [`fold_build_base`] for a caller that already resolved the evaluation's
/// prepared gear-bonus snapshot: the ledger path reuses the evaluation's
/// snapshot instead of paying a second resolve.
pub fn fold_build_base_prepared(
    prepared: &crate::gearbonus::PreparedGearBonuses<'_, '_>,
    cfg: &CharConfig,
) -> (Vec<f32>, Vec<f32>, Vec<SparseStat>) {
    let ev = prepared.evaluator();
    let build = prepared.build();
    let mut base = vec![0.0; ev.vocab.len()];
    let mut min_only = vec![0.0; ev.vocab.len()];
    charsheet::fold_character(&mut base, ev.vocab, cfg);
    ev.fold_gear(&mut base, &mut min_only, build);
    ev.fold_sets(&mut base, &mut min_only, build);
    let fold = ev.fold_skills_scoped_prepared(prepared, &mut base, &mut min_only);
    ev.fold_devotions(&mut base, &mut min_only, build);
    (base, min_only, fold.combat_stats)
}

pub(crate) fn skill_bonus_from_pairs(bonuses: &[(String, u8)], skill_path: &str) -> u8 {
    bonuses
        .iter()
        .filter(|(path, _)| path == skill_path)
        .map(|(_, level)| *level)
        .fold(0u8, u8::saturating_add)
}

/// DPS-pipeline output for the main skill.
///
/// `rate` is the sustained cast rate; with a cooldown-reset passive it is the
/// isolated reset model's rate (see the reset block in
/// [`Evaluator::main_skill_dps_inner`]), and `reset_chance`, `cast_time`, and
/// `reset_chain_casts` document the terms that produced it.
#[derive(Clone)]
pub struct MainSkillDps {
    pub dps: f32,
    /// The sheet-formula DPS (verification mode): per-hit x rate, with NO
    /// crit roll and NO enemy mitigation — the game's in-game sheet line.
    /// Never used for search ranking.
    pub sheet_dps: f32,
    pub dmg_breakdown: [f32; N_TYPES],
    /// Per-type sustained DoT damage per second (after resists).
    pub dot_breakdown: [f32; N_TYPES],
    pub dot_dps: f32,
    /// Pre-resist average hit per attack (the attack mix for weapon-pool
    /// skills).
    pub per_hit: [f32; N_TYPES],
    /// The attack mix rows for weapon-pool mains (WPS chances + basic +
    /// finale); empty for ordinary skills.
    pub attack_mix: Vec<AttackMixRow>,
    /// Channeled skills: ticks per second; 0 otherwise.
    pub ticks_per_sec: f32,
    /// Retaliation Added To Attack damage per hit (RATA).
    pub rata_damage: f32,
    pub energy_cost_per_sec: f32,
    /// Attacks per second used for the main skill (weapon base or unarmed).
    pub rate: f32,
    /// Stored charge count of the main skill's charge pool (>= 1; 1 means
    /// no charge pool).
    pub charges: f32,
    /// The sheet-mode per-hit mean: the tooltip-semantics hit (cross-type
    /// skill terms, no crit, no enemy mitigation).
    pub sheet_per_hit: f32,
    /// Effective main-skill cooldown after local and global deterministic
    /// recharge reduction. Zero denotes a non-cooldown skill.
    pub cooldown: f32,
    /// Effective energy cost of one main-skill use after local and global
    /// deterministic reductions.
    pub energy_cost_per_use: f32,
    /// Per-cast reset probability of cooldown-reset passives (0 when none
    /// applies), capped at 0.95.
    pub reset_chance: f32,
    /// Cast/animation time in seconds gating consecutive casts (scaled by
    /// cast speed); 0 when the skill record or animation data has none.
    pub cast_time: f32,
    /// Expected reset-chain casts per cooldown cycle, 1/(1-q) when a reset
    /// passive applies (the extra casts consume energy); 0 otherwise.
    pub reset_chain_casts: f32,
    /// clear score against the evaluated target's pack (score 0 on
    /// single-target profiles and for non-multi-target skills).
    pub clear: ClearScore,
    /// Target-specific player healing from this skill's eligible direct
    /// damage, with DoT retained as an explicit zero-healing term.
    pub leech: LeechReport,
}

/// The cooldown-charge cycle's sustained rate: a full charge pool drains
/// over `charges` casts gated by the cast animation `a`, then the cooldown
/// recharges the pool. The formula uses the recharge rounded to the displayed
/// tenth: `rate = charges / (charges·a + C)`. The earlier 160,642 sheet
/// comparison is historical and does not validate this rule for the current
/// game build.
pub fn charge_cycle_rate(charges: f32, cast_a: f32, cooldown: f32) -> f32 {
    let displayed = (cooldown * 10.0).round() / 10.0;
    charges / (charges * cast_a + displayed)
}

/// Tree-modifier flat excluded from the main hit when the skill chain
/// carries conversions: types no conversion covers never reach the hit's
/// displayed line (the game's transmuted tooltip is a single converted
/// line — Skyfire Grenado drops High Impact's fire; without a transmuter
/// the fire stays, as in vanilla). Returns the (mean, min, max) exclusions.
pub fn excluded_tree_mod_flat(
    inputs: &SkillInputs<'_>,
) -> ([f32; N_TYPES], [f32; N_TYPES], [f32; N_TYPES]) {
    let mut excluded = [0.0f32; N_TYPES];
    let mut excluded_min = [0.0f32; N_TYPES];
    let mut excluded_max = [0.0f32; N_TYPES];
    if inputs.skill_conversions.is_empty() {
        return (excluded, excluded_min, excluded_max);
    }
    let mut covered = [false; N_TYPES];
    for &(src, _, pct) in &inputs.skill_conversions {
        if pct > 0.0 {
            covered[src as usize] = true;
        }
    }
    for t in 0..N_TYPES {
        if covered[t] {
            continue;
        }
        excluded[t] =
            inputs.mod_flat_single[t] + (inputs.mod_flat_min[t] + inputs.mod_flat_max[t]) * 0.5;
        excluded_min[t] = inputs.mod_flat_single[t] + inputs.mod_flat_min[t];
        excluded_max[t] = inputs.mod_flat_single[t] + inputs.mod_flat_max[t];
    }
    (excluded, excluded_min, excluded_max)
}

/// Isolated cooldown-reset rate model:
///
/// - `a`: minimum time between consecutive casts (cast/animation time)
/// - `C`: post-CDR cooldown measured from cast initiation
/// - `q`: per-cast reset probability
///
/// The expected inter-cast interval is `q·a + (1-q)·max(C, a)` (a reset lets
/// the next cast start when the current animation ends; otherwise the
/// cooldown, or the animation when it is longer, gates the next cast), so the
/// sustained rate is its reciprocal. The expected reset-chain length
/// `1/(1-q)` is returned alongside: it is the number of casts a cooldown
/// cycle produces and names the extra-cast energy term in the ledger.
fn reset_rate_terms(q: f32, cooldown: f32, cast_time: f32) -> (f32, f32) {
    let interval = q * cast_time + (1.0 - q) * cooldown.max(cast_time);
    (interval.recip(), 1.0 / (1.0 - q))
}

#[derive(Debug, Clone, Default)]
pub struct BuildResult {
    pub sheet: Sheet,
    pub dps: f32,
    /// The sheet-formula DPS (verification mode): per-hit x rate, with NO
    /// crit roll and NO enemy mitigation — the game's in-game sheet line.
    /// Never used for search ranking.
    pub sheet_dps: f32,
    /// Attacks per second used for the main skill (weapon base or unarmed).
    /// With a cooldown-reset passive this is the sustained reset rate.
    pub rate: f32,
    /// The sheet-mode rate of the main skill (isolated): the rate the game's
    /// in-game sheet line uses. Equals `rate` in static mode; rotation mode
    /// reports the isolated rate separately because `rate` then carries the
    /// achieved rotation rate. Diagnostic only, never ranked.
    pub sheet_rate: f32,
    /// Stored charge count of the main skill's charge pool (>= 1; 1 means
    /// no charge pool).
    pub charges: f32,
    /// The sheet-mode per-hit mean: the tooltip-semantics hit (cross-type
    /// skill terms, no crit, no enemy mitigation).
    pub sheet_per_hit: f32,
    pub dmg_breakdown: [f32; N_TYPES],
    /// Per-type sustained DoT damage per second (after resists).
    pub dot_breakdown: [f32; N_TYPES],
    pub dot_dps: f32,
    /// Pre-resist average hit per attack (the attack mix for weapon-pool
    /// skills).
    pub per_hit: [f32; N_TYPES],
    /// Channeled mains: ticks per second; 0 otherwise.
    pub ticks_per_sec: f32,
    /// Retaliation Added To Attack damage per hit (RATA).
    pub rata_damage: f32,
    /// Pet-scaling pets' DPS (player stats never enter the pet base).
    pub pets: Vec<PetDps>,
    pub skill_points: u32,
    pub devotion_points: u32,
    /// Effective energy cost of one main-skill use after local and global
    /// deterministic reductions.
    pub energy_cost_per_use: f32,
    pub energy_cost_per_sec: f32,
    /// Energy reserved by allocated toggles (`characterManaLimitReserve` at
    /// their effective levels, after global reserve modifiers/reductions).
    /// Available energy = sheet.energy - energy_reserved.
    pub energy_reserved: f32,
    /// Effective main-skill cooldown after local and global deterministic
    /// recharge reduction. Zero denotes a non-cooldown skill.
    pub main_skill_cooldown: f32,
    /// Per-cast reset probability of cooldown-reset passives (0 when none
    /// applies), capped at 0.95.
    pub reset_chance: f32,
    /// Cast/animation time in seconds gating consecutive casts (scaled by
    /// cast speed); 0 when the skill record or animation data has none.
    pub cast_time: f32,
    /// Expected reset-chain casts per cooldown cycle, 1/(1-q) when a reset
    /// passive applies (the extra casts consume energy); 0 otherwise.
    pub reset_chain_casts: f32,
    /// Number of allocated active skills (press-to-cast and toggled) under
    /// the DEPRECATED `--actives` semantics; equals
    /// `metrics.legacy_active_count`.
    pub active_skills: u16,
    /// Button-burden metrics: per-class button counts, estimated APM,
    /// buff maintenance, ground-targeted count.
    pub metrics: gd_model::skills::ButtonMetrics,
    pub resists_ok: bool,
    /// clear score against the evaluated target's pack (score 0 on
    /// single-target profiles and for non-multi-target skills).
    pub clear: ClearScore,
    /// rotation report when the build was evaluated in rotation mode
    /// (`--rotation`); `None` in static mode.
    pub rotation: Option<gd_model::rotation_report::RotationReport>,
    /// Target-specific source-aware ADCTH result. Survival and every search
    /// path consume this value directly; they never derive healing from DPS.
    pub leech: LeechReport,
    /// Item-granted skill report: every granted skill with its
    /// mechanic, expected relevance, and evaluated/unsupported state. Empty
    /// on the search hot path (the fast score path does not resolve grants).
    pub grants: Vec<gd_model::procs::GrantReport>,
    /// The uptime-weighted proc payload folds behind
    /// this result (one row per modeled term, with its provenance). Empty
    /// when no modeled proc carries a stat window or when the caller is on
    /// the search hot path.
    pub proc_buffs: Vec<crate::procstream::ProcBuffTermReport>,
    /// The uptime-weighted timed self-buff folds behind
    /// this result (one row per folded record, with its cadence assumption).
    /// The sheet never carried these stats; evaluation weights them at
    /// `min(1, duration/(cooldown+cast))`. Empty on the search hot path.
    pub timed_buffs: Vec<TimedBuffRow>,
}

impl BuildResult {
    /// The search-visible total DPS: the build's own DPS (main skill, or the
    /// rotation stream in mode) plus the pet-scaling pets' DPS ( model
    /// with attack speed, crit, and uptime). The
    /// pets term stays a separate field so the ledger reconciles against
    /// the main-skill DPS exactly.
    pub fn dps_total(&self) -> f32 {
        self.dps + self.pets.iter().map(|p| p.dps).sum::<f32>()
    }
}

pub fn print_result(_vocab: &StatVocab, result: &BuildResult) {
    let s = &result.sheet;
    println!("== character sheet ==");
    println!(
        "physique {:.0}  cunning {:.0}  spirit {:.0}",
        s.physique, s.cunning, s.spirit
    );
    println!(
        "life {:.0}  energy {:.0}  regen {:.1}/s  energy_regen {:.1}/s",
        s.life, s.energy, s.life_regen, s.energy_regen
    );
    println!(
        "OA {:.0}  DA {:.0}  PTH {:.1}  crit {:.1}%  crit_damage +{:.0}%  crit_mult {:.2}  life_leech {:.1}%",
        s.oa,
        s.da,
        s.pth,
        s.crit_chance * 100.0,
        s.crit_damage_pct,
        s.crit_mult,
        s.life_leech_pct
    );
    println!(
        "armor {:.0}  absorption {:.1}%  atk_speed {:.1}%  cast_speed {:.1}%  run_speed {:.1}%",
        s.armor, s.absorption, s.attack_speed_pct, s.cast_speed_pct, s.run_speed_pct
    );
    println!(
        "cooldown_reduction {:.1}%  skill_energy_cost -{:.1}%  actives {}",
        s.cooldown_reduction_pct, s.energy_cost_reduction_pct, result.active_skills
    );
    for t in 0..N_TYPES {
        let name = damage::type_name(t as u8);
        println!(
            "  {name:10} resist {:>5.1}% / cap {:.0}  dps_share {:.0}",
            s.resists[t], s.max_resists[t], result.dmg_breakdown[t]
        );
    }
    if result.charges > 1.0 {
        println!(
            "DPS {:.0}  charge cycle {:.0} charges {:.3}/s = {:.0}/({:.0} x {:.3}s + {:.1}s)  cast_time {:.3}s  cooldown {:.3}s  energy_cost {:.1}/use ({:.1}/s)  skill pts {}  devotion pts {}",
            result.dps_total(),
            result.charges,
            result.rate,
            result.charges,
            result.charges,
            result.cast_time,
            (result.main_skill_cooldown * 10.0).round() / 10.0,
            result.cast_time,
            result.main_skill_cooldown,
            result.energy_cost_per_use,
            result.energy_cost_per_sec,
            result.skill_points,
            result.devotion_points
        );
    } else if result.reset_chance > 0.0 {
        println!(
            "DPS {:.0}  sustained rate (reset approx) {:.3}/s  cast_time {:.3}s  reset_chance {:.2}  reset-chain casts/cycle {:.2}  cooldown {:.3}s  energy_cost {:.1}/use ({:.1}/s)  skill pts {}  devotion pts {}",
            result.dps_total(),
            result.rate,
            result.cast_time,
            result.reset_chance,
            result.reset_chain_casts,
            result.main_skill_cooldown,
            result.energy_cost_per_use,
            result.energy_cost_per_sec,
            result.skill_points,
            result.devotion_points
        );
    } else if result.ticks_per_sec > 0.0 {
        println!(
            "DPS {:.0}  channeled {:.3} ticks/s  dot {:.1}/s  energy_cost {:.1}/use ({:.1}/s)  skill pts {}  devotion pts {}",
            result.dps_total(),
            result.ticks_per_sec,
            result.dot_dps,
            result.energy_cost_per_use,
            result.energy_cost_per_sec,
            result.skill_points,
            result.devotion_points
        );
    } else {
        println!(
            "DPS {:.0}  rate {:.3}/s  cooldown {:.3}s  dot {:.1}/s  energy_cost {:.1}/use ({:.1}/s)  skill pts {}  devotion pts {}",
            result.dps_total(),
            result.rate,
            result.main_skill_cooldown,
            result.dot_dps,
            result.energy_cost_per_use,
            result.energy_cost_per_sec,
            result.skill_points,
            result.devotion_points
        );
    }
    if result.rata_damage > 0.0 {
        println!(
            "RATA: {:.1} retaliation damage added per hit",
            result.rata_damage
        );
    }
    if result.sheet_dps > 0.0 {
        println!(
            "SHEET-MODE dps {:.0}  per-hit {:.0} x rate {:.3}/s  (no crit, no enemy mitigation — verification mode, not the combat product)",
            result.sheet_dps, result.sheet_per_hit, result.sheet_rate
        );
    }
    // button-burden metrics block: per-class button counts, estimated
    // APM (approximate until rotation scheduler), buff maintenance,
    // and the deprecated --actives count (the legacy-class sum).
    let m = &result.metrics;
    println!("== button metrics ==");
    println!(
        "rotation_buttons {}  setup_toggles {}  reactive {}  movement {}  transformation {}  debuff {}  ground_targeted {}",
        m.rotation_buttons,
        m.setup_toggles,
        m.reactive_count,
        m.movement_count,
        m.transformation_count,
        m.debuff_count,
        m.ground_targeted_count
    );
    println!(
        "estimated_apm {:.1}  buff maintenance (min duration/cooldown) {:.0}%  legacy button count {}",
        m.estimated_apm,
        m.buff_uptime_min * 100.0,
        m.legacy_active_count
    );
    // clear score against the evaluated target's pack.
    let c = &result.clear;
    println!(
        "clear score {:.3}  (radius {:.1}m  projectiles {:.0}  chain {:.0}  pierce {:.0}%  placement util {:.0}%  expected targets/cast {:.1}  dmg/target {:.0})",
        c.score,
        c.radius,
        c.projectiles,
        c.chain_targets,
        c.pierce_ratio * 100.0,
        c.placement_utilization * 100.0,
        c.expected_targets,
        result.dps / result.rate.max(0.001) / c.expected_targets.max(1.0),
    );
    for pet in &result.pets {
        println!(
            "pet {} @{}: {:.1} per hit x {:.3}/s ({:.0}% atk speed, OA {:.0}, crit x{:.2}) + dot {:.1}/s = {:.0} dps x uptime {:.2} ({}) ({} pet-bonus sources)",
            pet.name,
            pet.level,
            pet.hit.iter().sum::<f32>(),
            pet.rate,
            pet.attack_speed_pct,
            pet.oa,
            pet.crit,
            pet.dot.iter().sum::<f32>(),
            pet.dps,
            pet.uptime,
            pet.uptime_source.label(),
            pet.pet_bonus_sources
        );
    }
    println!("== life leech ==");
    println!(
        "eligible direct {:.1} DPS  health returned {:.1}/s",
        result.leech.direct_damage_per_second, result.leech.health_per_second
    );
    for term in &result.leech.terms {
        if let Some(reason) = &term.reason {
            println!(
                "  {:?} {}: {:.1} DPS -> 0/s ({reason})",
                term.damage_kind, term.damage_source, term.damage_per_second
            );
        } else if term.application == LeechApplication::SkillLocal {
            println!(
                "  {:?} {} via {}: {:.1} DPS x {:.1}% local ADCTH x {:.0}% chance = {:.1}/s",
                term.damage_kind,
                term.damage_source,
                term.leech_source,
                term.damage_per_second,
                term.adcth_pct,
                term.chance_pct,
                term.health_per_second,
            );
        } else {
            println!(
                "  {:?} {} via {}: {:.1} DPS x {:.1}% global ADCTH x {:.0}% WD effect x {:.0}% chance = {:.1}/s",
                term.damage_kind,
                term.damage_source,
                term.leech_source,
                term.damage_per_second,
                term.adcth_pct,
                term.weapon_damage_scale * 100.0,
                term.chance_pct,
                term.health_per_second,
            );
        }
    }
    println!("== granted skills ==");
    if result.grants.is_empty() {
        println!("  none (no item-granted skills equipped)");
    }
    for g in &result.grants {
        let state = match &g.status {
            gd_model::procs::GrantStatus::Evaluated => match g.proc_dps {
                Some(dps) => format!("evaluated: trigger-stream DPS {dps:.1}"),
                None => "evaluated".to_string(),
            },
            gd_model::procs::GrantStatus::Approximate(note) => match g.proc_dps {
                Some(dps) => format!("approximate: trigger-stream DPS {dps:.1} ({note})"),
                None => format!("evaluated (approximate: {note})"),
            },
            gd_model::procs::GrantStatus::Unsupported(reason) => {
                format!("unsupported: {reason}")
            }
        };
        println!(
            "  record {}  level {}  source {}\n    mechanic: {}  relevance: {}\n    state: {state}",
            g.record, g.level, g.source, g.mechanic, g.relevance
        );
    }
    println!("== proc payload folds ==");
    if result.proc_buffs.is_empty() {
        println!("  none (no modeled proc carries a stat window)");
    }
    for t in &result.proc_buffs {
        let kind = match t.kind {
            Some(crate::procstream::PayloadKind::PlayerBuff) => "player buff",
            Some(crate::procstream::PayloadKind::EnemyDebuff) => "enemy debuff",
            None => "skipped",
        };
        let trust = if t.modeled { "modeled" } else { "approximate" };
        match (&t.kind, &t.skipped_reason) {
            (Some(_), _) if !t.stats.is_empty() => {
                let stats: Vec<String> = t
                    .stats
                    .iter()
                    .map(|(n, v)| format!("{n} {v:+.1}"))
                    .collect();
                println!(
                    "  {} [{}] uptime {:.3} ({}) — {} [{trust}]\n    {}\n    {}",
                    t.skill,
                    t.trigger.label(),
                    t.uptime,
                    t.formula,
                    kind,
                    t.note,
                    stats.join(", ")
                );
            }
            _ => {
                println!(
                    "  {} [{}] not folded: {}",
                    t.skill,
                    t.trigger.label(),
                    t.skipped_reason.as_deref().unwrap_or("no stat window")
                );
            }
        }
    }
    println!("== timed buff folds ==");
    if result.timed_buffs.is_empty() {
        println!("  none (no timed self-buff carries stats)");
    }
    for t in &result.timed_buffs {
        let stats: Vec<String> = t
            .stats
            .iter()
            .map(|(n, v)| format!("{n} {v:+.1}"))
            .collect();
        println!(
            "  {} [{}] uptime {:.3} = min(1, {:.3}s / {:.3}s) [approximate]\n    {}",
            t.skill,
            t.source,
            t.uptime,
            t.duration_seconds,
            t.interval_seconds,
            if stats.is_empty() {
                "no character stats on the record".to_string()
            } else {
                stats.join(", ")
            },
        );
    }
    // Energy budget: toggles reserve part of the pool; the rotation can burn
    // the rest (burst) before regen refills it (recovery). The verdicts here
    // use the model's default 14 s burst window and 50% recovery floor; the
    // search path prints the constraint-configured verdicts instead.
    let max_energy = s.energy.max(0.0);
    let available = (max_energy - result.energy_reserved).max(0.0);
    let burn = (result.energy_cost_per_sec - s.energy_regen).max(0.0);
    let burst = if burn > 0.0 {
        available / burn
    } else {
        f32::INFINITY
    };
    let recovery = if s.energy_regen > 0.0 {
        0.5 * available / s.energy_regen
    } else {
        f32::INFINITY
    };
    let secs = |v: f32| {
        if v.is_infinite() {
            "inf".to_string()
        } else {
            format!("{v:.1}")
        }
    };
    println!("== energy ==");
    println!(
        "max {:.0}  reserved {:.0}  available {:.0}  regen {:.1}/s  sustained_cost {:.1}/s",
        max_energy, result.energy_reserved, available, s.energy_regen, result.energy_cost_per_sec
    );
    println!(
        "burst {}s (window 14s)  recovery {}s (floor 50%)",
        secs(burst),
        secs(recovery)
    );
    println!("resists_ok: {}", result.resists_ok);
    if let Some(rot) = &result.rotation {
        gd_model::rotation_report::print_report(rot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procstream::ProcStreamOutcomes;
    use gd_model::items::{Classification, Item, ItemDb, SetRecord, Slot};
    use gd_model::skills::{ClassTree, Skill};
    use gd_model::vocab::StatVocab;

    fn empty_skill() -> Skill {
        Skill {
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

    fn empty_items() -> ItemDb {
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
            known_non_gear_by_path: std::collections::HashMap::new(),
            native_default_attack: None,
        }
    }

    fn item(path: &str, slot: Slot, conversions: Vec<(u8, u8, f32)>) -> Item {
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
            conversions,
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

    /// Synthetic evaluator with no real game data: one empty class tree and
    /// the caller-provided set records.
    fn evaluator<'a>(
        trees: &'a [ClassTree],
        vocab: &'a StatVocab,
        sets: &'a HashMap<String, SetRecord>,
        items: &'a ItemDb,
    ) -> Evaluator<'a> {
        let mut ev = Evaluator {
            trees,
            items,
            vocab,
            constellations: Box::leak(Box::new(HashMap::<String, Vec<String>>::new())),
            star_stats: Box::leak(Box::new(HashMap::<String, Vec<SparseStat>>::new())),
            affinity: Box::leak(Box::new(HashMap::<String, [(f32, f32); 5]>::new())),
            devotion_names: Box::leak(Box::new(HashMap::<String, String>::new())),
            procs: Box::leak(Box::new(HashMap::new())),
            sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: StatRefs::default(),
            sheet_refs: charsheet::SheetRefs::default(),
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

    fn tree0() -> ClassTree {
        ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: Vec::new(),
        }
    }

    #[test]
    fn secondary_rider_pools_fold_into_the_parent_hit() {
        // an allocated SkillSecondary_AttackRadius node attached
        // as its parent's modifier contributes its flat pools to the
        // parent's per-activation hit; unallocated it contributes nothing.
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let sets = HashMap::new();

        let mk_tree = |parent_mods: Vec<String>| {
            let mut parent = empty_skill();
            parent.path = "attack1".to_string();
            parent.type_name = "Skill_AttackProjectile".to_string();
            parent.max_level = 12;
            parent.ultimate = 22;
            parent.level_stats = vec![vec![]];
            parent.modifiers = parent_mods;
            let mut rider = empty_skill();
            rider.path = "flame2".to_string();
            rider.type_name = "SkillSecondary_AttackRadius".to_string();
            rider.max_level = 12;
            rider.ultimate = 22;
            rider.level_stats = vec![vec![(fire_min, 10.0), (fire_max, 20.0)]];
            ClassTree {
                id: 1,
                name: "T".to_string(),
                mastery: empty_skill(),
                skills: vec![parent, rider],
            }
        };

        let fold_pools = |tree: &ClassTree, rider_points: u8| {
            let trees = [ClassTree {
                id: tree.id,
                name: tree.name.clone(),
                mastery: empty_skill(),
                skills: tree
                    .skills
                    .iter()
                    .map(|s| {
                        let mut c = s.clone();
                        if c.path == "attack1" {
                            c.modifiers = tree.skills[0].modifiers.clone();
                        }
                        c
                    })
                    .collect(),
            }];
            let items = empty_items();
            let ev = evaluator(&trees, &vocab, &sets, &items);
            let mut build = Build::default();
            build.skills.points.insert("attack1".to_string(), 1);
            if rider_points > 0 {
                build
                    .skills
                    .points
                    .insert("flame2".to_string(), rider_points);
            }
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            let inputs =
                ev.collect_skill_inputs(&base, &build, &trees[0].skills[0], &[], &mut scratch);
            (
                inputs.flat_min[damage::FIRE as usize],
                inputs.flat_max[damage::FIRE as usize],
            )
        };

        let tree = mk_tree(vec!["flame2".to_string()]);
        let (mn, mx) = fold_pools(&tree, 1);
        assert_eq!(mn, 10.0, "rider min joins the parent's flat pool");
        assert_eq!(mx, 20.0, "rider max joins the parent's flat pool");
        let (mn, mx) = fold_pools(&tree, 0);
        assert_eq!(mn, 0.0, "unallocated rider must not contribute");
        assert_eq!(mx, 0.0, "unallocated rider must not contribute");
    }

    #[test]
    fn roll_modes_scale_affix_stats_into_the_jitter_range() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut base = item("magic-ring", Slot::Ring1, Vec::new());
        base.classification = Classification::Magical;
        let mut affix = item("pref", Slot::Ring1, Vec::new());
        affix.stats = vec![(life, 400.0)];
        affix.jitter = 25.0;
        let mut items = empty_items();
        items.items = vec![base];
        items.by_path.insert("magic-ring".to_string(), 0);
        items.prefixes = vec![affix];

        let ev = |mode| {
            let mut ev = evaluator(&trees, &vocab, &sets, &items);
            ev.roll_mode = mode;
            ev
        };
        let fold = |ev: &Evaluator| {
            let mut build = Build::default();
            build
                .gear
                .items
                .insert(Slot::Ring1, "magic-ring".to_string());
            build.gear.prefix.insert(Slot::Ring1, "pref".to_string());
            let mut base = vec![0.0; vocab.len()];
            ev.fold_gear(&mut base, &mut [], &build);
            base[life as usize]
        };

        let min = fold(&ev(gd_model::rolls::RollMode::Min));
        let nominal = fold(&ev(gd_model::rolls::RollMode::Nominal));
        let max = fold(&ev(gd_model::rolls::RollMode::Max));
        let imported = fold(&ev(gd_model::rolls::RollMode::Imported));
        assert!(min < nominal && nominal < max, "{min} < {nominal} < {max}");
        assert_eq!(min, 300.0, "400 * (1 - 25%)");
        assert_eq!(nominal, 400.0);
        assert_eq!(max, 500.0, "400 * (1 + 25%)");
        assert_eq!(
            imported, nominal,
            "imported values await seed reconstruction"
        );
        // The conservative percentile sits between min and nominal below 50%.
        let conservative = fold(&ev(gd_model::rolls::RollMode::ConservativePercentile(0.25)));
        assert!(min < conservative && conservative < nominal);
        // A base item with no jitter is untouched by every mode.
        let mut items = empty_items();
        items.items = vec![item("plain-ring", Slot::Ring1, Vec::new())];
        items.by_path.insert("plain-ring".to_string(), 0);
        for mode in [
            gd_model::rolls::RollMode::Min,
            gd_model::rolls::RollMode::Nominal,
            gd_model::rolls::RollMode::Max,
            gd_model::rolls::RollMode::ConservativePercentile(0.25),
        ] {
            let mut ev = evaluator(&trees, &vocab, &sets, &items);
            ev.roll_mode = mode;
            let mut build = Build::default();
            build
                .gear
                .items
                .insert(Slot::Ring1, "plain-ring".to_string());
            let mut base = vec![0.0; vocab.len()];
            ev.fold_gear(&mut base, &mut [], &build);
            assert_eq!(base[life as usize], 0.0, "{mode:?}");
        }
    }

    #[test]
    fn gear_folding_carries_shield_recovery_and_additive_reductions_to_the_sheet() {
        let mut vocab = StatVocab::new();
        let recovery = vocab.intern("blockRecoveryTime");
        let reduction = vocab.intern("characterDefensiveBlockRecoveryReduction");
        let sets = HashMap::new();
        let trees = [tree0()];

        let mut shield = item("shield", Slot::OffHand, Vec::new());
        shield.stats = vec![(recovery, 0.8), (reduction, 5.0)];
        shield.block_recovery_seconds = 0.8;
        let mut suffix = item("of-recovery", Slot::OffHand, Vec::new());
        suffix.stats = vec![(reduction, 15.0)];
        let mut component = item("reinforced-shell", Slot::OffHand, Vec::new());
        component.stats = vec![(reduction, 20.0)];
        let mut items = empty_items();
        items.items.push(shield);
        items.by_path.insert("shield".to_string(), 0);
        items.suffixes.push(suffix);
        items.components.push(component);
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::OffHand, "shield".to_string());
        build
            .gear
            .suffix
            .insert(Slot::OffHand, "of-recovery".to_string());
        build
            .gear
            .component
            .insert(Slot::OffHand, "reinforced-shell".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_gear(&mut base, &mut [], &build);
        let sheet = charsheet::compute_sheet(&base, &vocab);

        assert_eq!(sheet.block_recovery_seconds, 0.8);
        assert_eq!(sheet.block_recovery_reduction_pct, 40.0);
    }

    #[test]
    fn fold_sets_applies_once_per_set_by_piece_count() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let total = vocab.intern("offensiveTotalDamageModifier");
        let chance = vocab.intern("offensiveTotalDamageModifierChance");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                // stats[i] is the bonus at i+1 pieces.
                stats: vec![
                    vec![(life, 10.0)],
                    vec![(life, 25.0), (total, 100.0), (chance, 30.0)],
                    vec![(life, 50.0)],
                ],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());

        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &mut [], &build);
        assert_eq!(
            base[life as usize], 25.0,
            "2 pieces fold the 2-piece tier exactly once"
        );
        assert_eq!(base[total as usize], 0.0);
        assert!(
            (ev.player_wide_skill_bonus(&build).bonus[damage::FIRE as usize] - 30.0).abs() < 1e-4
        );

        build.gear.items.insert(Slot::Amulet, "item3".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &mut [], &build);
        assert_eq!(
            base[life as usize], 50.0,
            "3 pieces fold the 3-piece tier exactly once, not 3x"
        );

        build.gear.items.clear();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_sets(&mut base, &mut [], &build);
        assert_eq!(base[life as usize], 10.0, "1 piece folds the 1-piece tier");
    }

    #[test]
    fn gear_conversions_include_set_conversion_once() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                stats: vec![vec![], vec![], vec![]],
                conversions: vec![
                    (damage::PHYS, damage::PIERCE, 0.0),
                    (damage::PHYS, damage::PIERCE, 50.0),
                    (damage::PHYS, damage::PIERCE, 100.0),
                ],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());

        let convs = ev.gear_conversions(&build, true);
        assert!(convs.contains(&(damage::PHYS, damage::PIERCE, 50.0)));
        assert_eq!(
            convs.iter().filter(|c| c.0 == damage::PHYS).count(),
            1,
            "set conversion folded exactly once"
        );

        let convs = ev.gear_conversions(&build, false);
        assert!(
            !convs.contains(&(damage::PHYS, damage::PIERCE, 50.0)),
            "set conversions excluded when include_sets=false"
        );

        build.gear.items.insert(Slot::Amulet, "item3".to_string());
        let convs = ev.gear_conversions(&build, true);
        assert!(convs.contains(&(damage::PHYS, damage::PIERCE, 100.0)));
    }

    #[test]
    fn gear_conversions_include_components_and_augments() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let sets = HashMap::new();
        let mut items = empty_items();
        items.items.push(item("head", Slot::Head, vec![]));
        items.by_path.insert("head".to_string(), 0);
        items.augments.push(item(
            "augment",
            Slot::Head,
            vec![(damage::FIRE, damage::COLD, 20.0)],
        ));
        items.components.push(item(
            "component",
            Slot::Head,
            vec![(damage::COLD, damage::LIGHTNING, 30.0)],
        ));
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.augment.insert(Slot::Head, "augment".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "component".to_string());

        let conversions = ev.gear_conversions(&build, false);
        assert!(conversions.contains(&(damage::FIRE, damage::COLD, 20.0)));
        assert!(conversions.contains(&(damage::COLD, damage::LIGHTNING, 30.0)));
    }

    #[test]
    fn local_bonus_armor_is_region_weighted_and_belt_armor_is_global() {
        let mut vocab = StatVocab::new();
        let armor = vocab.intern("defensiveProtection");
        let bonus = vocab.intern("defensiveBonusProtection");
        let sets = HashMap::new();
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let stats = vec![(bonus, 100.0)];

        let mut head = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut head, &mut [], &stats, Slot::Head, 0.0, None);
        assert!((head[armor as usize] - 15.0).abs() < 1e-5);

        let mut belt = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut belt, &mut [], &stats, Slot::Waist, 0.0, None);
        assert_eq!(belt[armor as usize], 100.0);

        let mut amulet = vec![0.0; vocab.len()];
        ev.fold_slot_stats(&mut amulet, &mut [], &stats, Slot::Amulet, 0.0, None);
        assert_eq!(amulet[armor as usize], 0.0);
    }

    #[test]
    fn gear_skill_bonus_sums_its_equipped_layers() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        let sets = HashMap::new();
        let mut items = empty_items();
        let skill = "records/skills/test.dbr";
        let mut base_item = item("head", Slot::Head, vec![]);
        base_item.classification = gd_model::items::Classification::Magical;
        base_item.skill_bonuses.push((skill.to_string(), 1));
        items.items.push(base_item);
        items.by_path.insert("head".to_string(), 0);
        let mut prefix = item("prefix", Slot::Head, vec![]);
        prefix.skill_bonuses.push((skill.to_string(), 2));
        items.prefixes.push(prefix);
        let mut ascended = item("ascended", Slot::Head, vec![]);
        ascended.skill_bonuses.push((skill.to_string(), 5));
        items.prefixes.push(ascended);
        let mut augment = item("augment", Slot::Head, vec![]);
        augment.skill_bonuses.push((skill.to_string(), 3));
        items.augments.push(augment);
        let mut component = item("component", Slot::Head, vec![]);
        component.skill_bonuses.push((skill.to_string(), 4));
        items.components.push(component);
        let mut relic_bonus = item("relic-bonus", Slot::Relic, vec![]);
        relic_bonus.skill_bonuses.push((skill.to_string(), 1));
        items.relic_bonuses.push(relic_bonus);

        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.prefix.insert(Slot::Head, "prefix".to_string());
        build
            .gear
            .ascended
            .insert(Slot::Head, "ascended".to_string());
        build.gear.augment.insert(Slot::Head, "augment".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "component".to_string());
        build.gear.relic_bonus = Some("relic-bonus".to_string());

        assert_eq!(ev.gear_skill_bonus(&build, skill), 16);
    }

    /// Same-shard cache identity check: the fixture's base skill bonus is 1,
    /// while the prefix variant adds 1 and must return 2.

    #[test]
    fn combo_generator_cap_includes_allocated_modifier() {
        let mut vocab = StatVocab::new();
        let combo_level = vocab.intern("skillComboChargeLevel");
        let modifier_path = "records/skills/test/combo_modifier.dbr";
        let mut generator = empty_skill();
        generator.path = "records/skills/test/combo_generator.dbr".to_string();
        generator.type_name = "Skill_WeaponPool_BasicAttack".to_string();
        generator.ultimate = 3;
        generator.level_stats = vec![
            vec![(combo_level, 3.0)],
            vec![(combo_level, 3.0)],
            vec![(combo_level, 3.0)],
        ];
        generator.modifiers = vec![modifier_path.to_string()];
        let mut modifier = empty_skill();
        modifier.path = modifier_path.to_string();
        modifier.ultimate = 1;
        modifier.level_stats = vec![vec![(combo_level, 2.0)]];
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![generator.clone(), modifier],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(generator.path.clone(), 2);
        build.skills.points.insert(modifier_path.to_string(), 1);

        assert_eq!(ev.combo_generator_cap(&build, &generator, 2), 5);
    }

    #[test]
    fn mastery_and_set_skill_effects_use_only_the_active_piece_tier() {
        let mut vocab = StatVocab::new();
        let lightning = vocab.intern("offensiveLightningMin");
        let demo = "records/skills/playerclass02/_classtree_class02.dbr";
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let canister = "records/skills/playerclass02/canisterbomb1.dbr";
        let skill = |path: &str| Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 12,
            ultimate: 22,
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
        };
        let mut mastery = empty_skill();
        mastery.path = "records/skills/playerclass02/_classtraining_class02.dbr".to_string();
        let trees = [ClassTree {
            id: 2,
            name: "Demolitionist".to_string(),
            mastery,
            skills: vec![skill(grenado), skill(canister)],
        }];

        let mut items = empty_items();
        let mut head = item("head", Slot::Head, vec![]);
        head.mastery_bonuses.push((demo.to_string(), 1));
        items.items.push(head);
        items.by_path.insert("head".to_string(), 0);
        items.items.push(item("chest", Slot::Chest, vec![]));
        items.by_path.insert("chest".to_string(), 1);

        let modifier = |value: f32| ItemSkillModifier {
            modified_skill: grenado.to_string(),
            modifier_skill: format!("modifier-{value}"),
            stats: vec![(lightning, value)],
            conversions: Vec::new(),
        };
        let mut sets = HashMap::new();
        sets.insert(
            "barrelsmith".to_string(),
            SetRecord {
                path: "barrelsmith".to_string(),
                name: "Barrelsmith".to_string(),
                members: vec!["head".to_string(), "chest".to_string()],
                stats: vec![vec![], vec![]],
                conversions: vec![],
                // The 2-piece tier replaces the 1-piece tier. It must not
                // produce 9 + 3 levels or retain modifier-1.
                skill_bonuses: vec![
                    vec![(grenado.to_string(), 9)],
                    vec![(grenado.to_string(), 3), (canister.to_string(), 3)],
                ],
                mastery_bonuses: vec![vec![], vec![]],
                skill_modifiers: vec![vec![modifier(1.0)], vec![modifier(14.0)]],
                granted_skills: vec![vec![], vec![]],
                dual_wield_melee: vec![false; 2],
                dual_wield_ranged: vec![false; 2],
            },
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());

        assert_eq!(ev.gear_skill_bonus(&build, grenado), 10);
        assert_eq!(ev.gear_skill_bonus(&build, canister), 1);
        let one_piece = ev.equipped_skill_modifiers(&build, &[grenado]);
        assert_eq!(one_piece.len(), 1);
        assert_eq!(one_piece[0].stats, vec![(lightning, 1.0)]);

        let one_piece_build = build.clone();
        let prepared_one = ev.prepare_gear_bonuses(&one_piece_build);
        build.gear.items.insert(Slot::Chest, "chest".to_string());
        let prepared_two = ev.prepare_gear_bonuses(&build);
        assert_eq!(prepared_one.skill_bonus(grenado), 10);
        assert_eq!(prepared_two.skill_bonus(grenado), 4);
        assert_eq!(prepared_two.skill_bonus(canister), 4);
        assert_eq!(ev.gear_skill_bonus(&build, grenado), 4);
        assert_eq!(ev.gear_skill_bonus(&build, canister), 4);
        let two_piece = ev.equipped_skill_modifiers(&build, &[grenado]);
        assert_eq!(two_piece.len(), 1, "set modifiers are folded exactly once");
        assert_eq!(two_piece[0].stats, vec![(lightning, 14.0)]);
    }

    #[test]
    fn full_health_baseline_excludes_life_triggered_buffs_but_keeps_permanent_skills() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let conditional_path = "skills/conditional.dbr";
        let linked_buff_path = "skills/conditional_buff.dbr";
        let passive_path = "skills/passive.dbr";
        let toggled_path = "skills/toggled.dbr";
        let skill = |path: &str, type_name: &str, value: f32| Skill {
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
            level_stats: vec![vec![(life, value)]],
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
        };
        let mut conditional = skill(conditional_path, "Skill_PassiveOnLifeBuffSelf", 100.0);
        conditional
            .links
            .push(("buffSkillName".to_string(), linked_buff_path.to_string()));
        let trees = [
            ClassTree {
                id: 0,
                name: "Test A".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    conditional,
                    skill(linked_buff_path, "Skill_BuffSelfDuration", 1_000.0),
                    skill(passive_path, "Skill_Passive", 20.0),
                    skill(toggled_path, "Skill_BuffRadiusToggled", 30.0),
                ],
            },
            ClassTree {
                id: 1,
                name: "Test B".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.skills.points.insert(conditional_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);
        build.skills.points.insert(toggled_path.to_string(), 1);

        let mut base = vec![0.0; vocab.len()];
        assert_eq!(ev.fold_skills(&mut base, &mut [], &build), 3);
        assert_eq!(
            base[life as usize], 50.0,
            "full-health baseline keeps permanent/toggled stats but excludes both the life trigger and its linked buff"
        );
    }

    #[test]
    fn on_hit_regen_toggle_folds_and_lowlife_proc_stays_inactive() {
        let mut vocab = StatVocab::new();
        let regen = vocab.intern("characterLifeRegen");
        let regen_mod = vocab.intern("characterLifeRegenModifier");
        let make_skill = |path: &str, type_name: &str, stats: Vec<SparseStat>| Skill {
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
        };
        let toggle_path = "skills/on_hit_regen.dbr";
        let lowlife_path = "skills/lowlife_regen.dbr";
        let trees = [
            ClassTree {
                id: 0,
                name: "Test A".to_string(),
                mastery: empty_skill(),
                skills: vec![make_skill(
                    toggle_path,
                    "Skill_OnHitAttackRadius",
                    vec![(regen, 100.0), (regen_mod, 50.0)],
                )],
            },
            ClassTree {
                id: 1,
                name: "Test B".to_string(),
                mastery: empty_skill(),
                skills: vec![make_skill(
                    lowlife_path,
                    "Skill_PassiveOnLifeBuffSelf",
                    vec![(regen, 100.0), (regen_mod, 50.0)],
                )],
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.skills.points.insert(toggle_path.to_string(), 1);
        build.skills.points.insert(lowlife_path.to_string(), 1);

        let mut base = vec![0.0; vocab.len()];
        assert_eq!(ev.fold_skills(&mut base, &mut [], &build), 2);
        assert_eq!(base[regen as usize], 100.0);
        assert_eq!(base[regen_mod as usize], 50.0);
        let sheet = charsheet::compute_sheet(&base, &vocab);
        assert_eq!(sheet.life_regen, 150.0);
    }

    #[test]
    fn only_the_highest_level_exclusive_contributes_stats() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let skill = |path: &str, value: f32| Skill {
            path: path.to_string(),
            type_name: "Skill_BuffSelfToggled".to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 16,
            ultimate: 16,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            // One point gives `value` life; every level does (test simplicity).
            level_stats: vec![vec![(life, value)]; 16],
            pet_debuff: None,
            exclusive: true,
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
        };
        let mut trees = [
            ClassTree {
                id: 0,
                name: "Test A".to_string(),
                mastery: empty_skill(),
                skills: vec![skill("skills/excl_a.dbr", 100.0)],
            },
            ClassTree {
                id: 1,
                name: "Test B".to_string(),
                mastery: empty_skill(),
                skills: vec![skill("skills/excl_b.dbr", 50.0)],
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        // Both exclusives learned: A has more points, so only A's stats fold.
        build
            .skills
            .points
            .insert("skills/excl_a.dbr".to_string(), 10);
        build
            .skills
            .points
            .insert("skills/excl_b.dbr".to_string(), 5);

        let mut base = vec![0.0; vocab.len()];
        assert_eq!(
            ev.fold_skills(&mut base, &mut [], &build),
            15,
            "points still spent"
        );
        assert_eq!(
            base[life as usize], 100.0,
            "only the exclusive with the most points contributes"
        );

        // Ties resolve to the first tree.
        build
            .skills
            .points
            .insert("skills/excl_b.dbr".to_string(), 10);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills(&mut base, &mut [], &build);
        assert_eq!(base[life as usize], 100.0, "tie goes to the first tree");

        // With only one exclusive learned, its stats always fold.
        build.skills.points.remove("skills/excl_b.dbr");
        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills(&mut base, &mut [], &build);
        assert_eq!(base[life as usize], 100.0);

        // Fix the unused tree to keep the borrow simple.
        trees[1].skills.clear();
        let _ = trees;
    }

    #[test]
    fn active_skill_count_matches_press_toggle_and_replacer_types() {
        let skill = |path: &str, type_name: &str| Skill {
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
            level_stats: vec![vec![]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![
                skill("skills/grenado.dbr", "Skill_AttackProjectile"),
                skill("skills/firestrike.dbr", "Skill_WeaponPool_BasicAttack"),
                skill("skills/toggle.dbr", "Skill_BuffSelfToggled"),
                skill("skills/passive.dbr", "Skill_Passive"),
                skill("skills/proc.dbr", "Skill_OnHitAttackRadius"),
                skill("skills/stunjacks.dbr", "Skill_AttackProjectileBurst"),
                skill("skills/missile.dbr", "Skill_AttackProjectile"),
                skill("skills/mod.dbr", "Skill_ProjectileModifier"),
            ],
        }];
        let mut build = Build::default();
        for p in [
            "skills/grenado.dbr",
            "skills/firestrike.dbr",
            "skills/toggle.dbr",
            "skills/passive.dbr",
            "skills/proc.dbr",
            "skills/stunjacks.dbr",
            "skills/mod.dbr",
        ] {
            build.skills.points.insert(p.to_string(), 1);
        }
        assert_eq!(
            gd_model::skills::count_active_skills(&build, &trees),
            4,
            "press actives (incl. Stun Jacks' burst type) + default replacer + toggle; passives, procs, and modifiers excluded"
        );
    }

    #[test]
    fn main_skill_damage_uses_gear_bonus_on_modifier_level() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let lightning_min = vocab.intern("offensiveLightningMin");
        let lightning_max = vocab.intern("offensiveLightningMax");
        let main_path = "records/skills/main.dbr";
        let modifier_path = "records/skills/modifier.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: vec![modifier_path.to_string()],
            conversions: Vec::new(),
            level_stats: vec![vec![(fire_min, 100.0), (fire_max, 100.0)]],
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
        };
        let modifier = Skill {
            path: modifier_path.to_string(),
            type_name: "Skill_Modifier".to_string(),
            name: "Modifier".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 2,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![
                vec![(lightning_min, 10.0), (lightning_max, 10.0)],
                vec![(lightning_min, 100.0), (lightning_max, 100.0)],
            ],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, modifier],
        }];
        let sets = HashMap::new();
        let mut items = empty_items();
        let mut helm = item("modifier-helm", Slot::Head, vec![]);
        helm.skill_bonuses.push((modifier_path.to_string(), 1));
        items.items.push(helm);
        items.by_path.insert("modifier-helm".to_string(), 0);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet {
            oa: 2_000.0,
            attack_speed_pct: 100.0,
            ..Sheet::default()
        };
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(modifier_path.to_string(), 1);

        let score = |build: &Build| {
            ev.main_skill_dps(
                &base,
                &[],
                &sheet,
                build,
                main,
                &[],
                DpsContext {
                    target: &target,
                    include_set_bonuses: false,
                },
            )
        };
        let without_bonus = score(&build);
        build
            .gear
            .items
            .insert(Slot::Head, "modifier-helm".to_string());
        let with_bonus = score(&build);

        assert_eq!(
            without_bonus.dmg_breakdown[damage::LIGHTNING as usize],
            10.0
        );
        assert_eq!(with_bonus.dmg_breakdown[damage::LIGHTNING as usize], 100.0);
        assert!(with_bonus.dps > without_bonus.dps);
    }

    /// The skill-side pool terms (the game's `|base| + |base|*bonus/100`
    /// skill-attribute terms, bonus = 0) add the main skill's and its tree
    /// modifiers' own per-type % modifiers to the character pool.
    #[test]
    fn skill_pool_terms_add_the_tree_percent_modifiers() {
        let mut vocab = StatVocab::new();
        let physical_min = vocab.intern("offensivePhysicalMin");
        let physical_max = vocab.intern("offensivePhysicalMax");
        let physical_pct = vocab.intern("offensivePhysicalModifier");
        let main_path = "records/skills/main.dbr";
        let modifier_path = "records/skills/modifier.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: vec![modifier_path.to_string()],
            conversions: Vec::new(),
            level_stats: vec![vec![(physical_min, 100.0), (physical_max, 100.0)]],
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
        };
        let modifier = Skill {
            path: modifier_path.to_string(),
            type_name: "Skill_Modifier".to_string(),
            name: "Modifier".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(physical_pct, 50.0)]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, modifier],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet {
            oa: 2_000.0,
            ..Sheet::default()
        };
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(modifier_path.to_string(), 1);
        let result = ev.main_skill_dps(
            &base,
            &[],
            &sheet,
            &build,
            main,
            &[],
            DpsContext {
                target: &target,
                include_set_bonuses: false,
            },
        );
        // 100 flat physical x (100% + 50% skill-side term) = 150.
        assert_eq!(result.dmg_breakdown[damage::PHYS as usize], 150.0);
        assert!(result.dps > 0.0);
    }

    /// Percentage bonuses do NOT follow conversions: a transmuter's 100%
    /// physical->lightning converts the damage, but the skill tree's +%
    /// physical term stays physical and applies to nothing (official order:
    /// conversion before percentage bonuses; converted damage gets only the
    /// new type's bonuses).
    #[test]
    fn skill_pool_terms_do_not_follow_conversions() {
        let mut vocab = StatVocab::new();
        let physical_min = vocab.intern("offensivePhysicalMin");
        let physical_max = vocab.intern("offensivePhysicalMax");
        let physical_pct = vocab.intern("offensivePhysicalModifier");
        let main_path = "records/skills/main.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: vec![(damage::PHYS, damage::LIGHTNING, 100.0)],
            level_stats: vec![vec![
                (physical_min, 100.0),
                (physical_max, 100.0),
                (physical_pct, 50.0),
            ]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet::default();
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.main_skill_dps(
            &base,
            &[],
            &sheet,
            &build,
            main,
            &[],
            DpsContext {
                target: &target,
                include_set_bonuses: false,
            },
        );
        // 100 flat physical converts to lightning; the 50% physical term
        // does not follow it, so lightning gets 100 and the physical% is
        // inert against the empty physical pool.
        assert_eq!(result.dmg_breakdown[damage::LIGHTNING as usize], 100.0);
        assert_eq!(result.dmg_breakdown[damage::PHYS as usize], 0.0);
    }

    /// Official order: base skill -> skill modifiers -> conversions ->
    /// percentage damage bonuses. Percentage bonuses of the ORIGINAL type do
    /// not apply to converted damage. Fixture: 100 physical, 100% phys->fire
    /// skill-local conversion, +100% physical, +300% fire => 400 fire before
    /// target mitigation (not 200, not 500).
    #[test]
    fn converted_damage_gets_only_the_new_types_percentage_bonuses() {
        let mut vocab = StatVocab::new();
        let physical_min = vocab.intern("offensivePhysicalMin");
        let physical_max = vocab.intern("offensivePhysicalMax");
        let physical_pct = vocab.intern("offensivePhysicalModifier");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let main_path = "records/skills/main.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: vec![(damage::PHYS, damage::FIRE, 100.0)],
            level_stats: vec![vec![
                (physical_min, 100.0),
                (physical_max, 100.0),
                (physical_pct, 100.0),
                (fire_pct, 300.0),
            ]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet::default();
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.main_skill_dps(
            &base,
            &[],
            &sheet,
            &build,
            main,
            &[],
            DpsContext {
                target: &target,
                include_set_bonuses: false,
            },
        );
        assert_eq!(result.dmg_breakdown[damage::PHYS as usize], 0.0);
        assert_eq!(
            result.dmg_breakdown[damage::FIRE as usize],
            400.0,
            "100 physical fully converted to fire gets only the +300% fire, \
             not the +100% physical (and not 200 from physical% alone)"
        );
    }

    /// Item-skill-modifier % stats are character-side (they already sit in the
    /// folded pool) and must not be double-counted by the skill-side terms.
    #[test]
    fn item_modifier_percent_stats_are_not_double_counted_in_the_terms() {
        let mut vocab = StatVocab::new();
        let lightning_min = vocab.intern("offensiveLightningMin");
        let lightning_max = vocab.intern("offensiveLightningMax");
        let lightning_pct = vocab.intern("offensiveLightningModifier");
        let main_path = "records/skills/main.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(lightning_min, 100.0), (lightning_max, 100.0)]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let sets = HashMap::new();
        let mut items = empty_items();
        let mut item = item("pct-helm", Slot::Head, Vec::new());
        item.skill_modifiers.push(ItemSkillModifier {
            modified_skill: main_path.to_string(),
            modifier_skill: "pct-helm/modifier.dbr".to_string(),
            stats: vec![(lightning_pct, 40.0)],
            conversions: Vec::new(),
        });
        items.items.push(item);
        items.by_path.insert("pct-helm".to_string(), 0);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let main = ev.find_skill(main_path).unwrap();
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0; vocab.len()];
        let sheet = Sheet::default();
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.gear.items.insert(Slot::Head, "pct-helm".to_string());
        let result = ev.main_skill_dps(
            &base,
            &[],
            &sheet,
            &build,
            main,
            &[],
            DpsContext {
                target: &target,
                include_set_bonuses: false,
            },
        );
        // The item modifier's +40% sits in the character pool only: 100 x 1.4.
        assert_eq!(result.dmg_breakdown[damage::LIGHTNING as usize], 140.0);
    }

    #[test]
    fn item_skill_modifiers_are_local_and_cover_all_gear_sources() {
        let mut vocab = StatVocab::new();
        let physical_min = vocab.intern("offensivePhysicalMin");
        let physical_max = vocab.intern("offensivePhysicalMax");
        let lightning_min = vocab.intern("offensiveLightningMin");
        let main_path = "records/skills/playerclass02/grenado1.dbr";
        let other_path = "records/skills/playerclass02/canisterbomb1.dbr";
        let skill = |path: &str| Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(physical_min, 100.0), (physical_max, 100.0)]],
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
        };
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![skill(main_path), skill(other_path)],
        }];
        let mut items = empty_items();
        let modifier_item = |path: &str, value: f32| {
            let mut item = item(path, Slot::Head, Vec::new());
            item.skill_modifiers.push(ItemSkillModifier {
                modified_skill: main_path.to_string(),
                modifier_skill: format!("{path}/modifier.dbr"),
                stats: vec![(lightning_min, value)],
                conversions: Vec::new(),
            });
            item
        };
        items.items.push(modifier_item("head", 1.0));
        items.by_path.insert("head".to_string(), 0);
        items.prefixes.push(modifier_item("prefix", 2.0));
        items.suffixes.push(modifier_item("suffix", 4.0));
        items.prefixes.push(modifier_item("ascended", 32.0));
        items.augments.push(modifier_item("augment", 8.0));
        items.components.push(modifier_item("component", 16.0));
        items.relic_bonuses.push(modifier_item("relic-bonus", 64.0));

        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build.gear.prefix.insert(Slot::Head, "prefix".to_string());
        build.gear.suffix.insert(Slot::Head, "suffix".to_string());
        build
            .gear
            .ascended
            .insert(Slot::Head, "ascended".to_string());
        build.gear.augment.insert(Slot::Head, "augment".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "component".to_string());
        build.gear.relic_bonus = Some("relic-bonus".to_string());

        let mut global = vec![0.0; vocab.len()];
        ev.fold_gear(&mut global, &mut [], &build);
        assert_eq!(global[lightning_min as usize], 0.0);

        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let sheet = Sheet::default();
        let score = |path: &str| {
            ev.main_skill_dps(
                &global,
                &[],
                &sheet,
                &build,
                ev.find_skill(path).unwrap(),
                &[],
                DpsContext {
                    target: &target,
                    include_set_bonuses: false,
                },
            )
        };
        assert_eq!(
            score(main_path).dmg_breakdown[damage::LIGHTNING as usize],
            127.0
        );
        assert_eq!(
            score(other_path).dmg_breakdown[damage::LIGHTNING as usize],
            0.0
        );
    }

    #[test]
    fn cooldown_and_energy_cost_keep_global_and_targeted_modifiers_separate() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let weapon_damage = vocab.intern("weaponDamagePct");
        let cooldown = vocab.intern("skillCooldownTime");
        let cooldown_reduction = vocab.intern("skillCooldownReduction");
        let cooldown_reduction_modifier = vocab.intern("skillCooldownReductionModifier");
        let mana_cost = vocab.intern("skillManaCost");
        let mana_cost_reduction = vocab.intern("skillManaCostReduction");
        let mana_cost_reduction_modifier = vocab.intern("skillManaCostReductionModifier");
        let main_path = "skills/cooldown_attack.dbr";
        let passive_path = "skills/global_efficiency.dbr";

        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Cooldown attack".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![
                (fire_min, 100.0),
                (fire_max, 100.0),
                (weapon_damage, 50.0),
                (cooldown, 3.0),
                (mana_cost, 100.0),
            ]],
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
        };
        let passive = Skill {
            path: passive_path.to_string(),
            type_name: "Skill_Passive".to_string(),
            name: "Global efficiency".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![
                (cooldown_reduction, 20.0),
                (mana_cost_reduction, 10.0),
            ]],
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main, passive],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut items = empty_items();
        let mut helm = item("targeted-modifier", Slot::Head, vec![]);
        helm.skill_modifiers.push(ItemSkillModifier {
            modified_skill: main_path.to_string(),
            modifier_skill: "targeted-modifier/skill.dbr".to_string(),
            stats: vec![
                (cooldown, -1.0),
                (cooldown_reduction_modifier, 25.0),
                (mana_cost, -20.0),
                (mana_cost_reduction_modifier, 25.0),
            ],
            conversions: Vec::new(),
        });
        items.items.push(helm);
        items.by_path.insert("targeted-modifier".to_string(), 0);
        let sets = HashMap::from([(
            "efficiency-set".to_string(),
            SetRecord {
                path: "efficiency-set".to_string(),
                name: "Efficiency set".to_string(),
                members: vec!["targeted-modifier".to_string()],
                stats: vec![Vec::new()],
                conversions: Vec::new(),
                skill_bonuses: vec![Vec::new()],
                mastery_bonuses: vec![Vec::new()],
                skill_modifiers: vec![vec![ItemSkillModifier {
                    modified_skill: main_path.to_string(),
                    modifier_skill: "efficiency-set/modifier.dbr".to_string(),
                    stats: vec![(cooldown, -0.5), (mana_cost, -10.0)],
                    conversions: Vec::new(),
                }]],
                granted_skills: vec![Vec::new()],
                dual_wield_melee: vec![false],
                dual_wield_ranged: vec![false],
            },
        )]);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "targeted-modifier".to_string());

        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );

        assert_eq!(result.sheet.cooldown_reduction_pct, 20.0);
        assert_eq!(result.sheet.energy_cost_reduction_pct, 10.0);
        // (3s - 1s item - 0.5s set) * 75% local * 80% global = 0.9s.
        assert!((result.main_skill_cooldown - 0.9).abs() < 0.001);
        assert!((result.rate - 1.0 / 0.9).abs() < 0.001);
        // weaponDamagePct must not switch this recharge skill to attack speed.
        assert!((result.rate - 1.5).abs() > 0.1);
        // (100 - 20 item - 10 set) * 75% local * 90% global = 47.25.
        assert!((result.energy_cost_per_use - 47.25).abs() < 0.001);
        assert!((result.energy_cost_per_sec - 52.5).abs() < 0.001);
    }

    #[test]
    fn toggle_reserve_sums_allocated_skill_reserves_at_effective_level() {
        let mut vocab = StatVocab::new();
        let reserve = vocab.intern("characterManaLimitReserve");
        let toggle_path = "skills/toggle.dbr";
        let proc_path = "skills/onhit.dbr";
        let passive_path = "skills/passive.dbr";
        let skill = |path: &str, type_name: &str, levels: Vec<Vec<SparseStat>>| Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: levels.len() as u8,
            ultimate: levels.len() as u8,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: levels,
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
        };
        let toggle = skill(
            toggle_path,
            "Skill_BuffRadiusToggled",
            vec![
                vec![(reserve, 100.0)],
                vec![(reserve, 200.0)],
                vec![(reserve, 300.0)],
            ],
        );
        // Vindictive-Flame-style: an on-hit wrapper that still reserves.
        let proc = skill(
            proc_path,
            "Skill_OnHitAttackRadius",
            vec![vec![(reserve, 50.0)], vec![(reserve, 100.0)]],
        );
        let passive = skill(passive_path, "Skill_Passive", vec![vec![]]);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![toggle, proc, passive],
        }];
        let mut items = empty_items();
        let mut helm = item("toggle-helm", Slot::Head, vec![]);
        helm.skill_bonuses.push((toggle_path.to_string(), 1));
        items.items.push(helm);
        items.by_path.insert("toggle-helm".to_string(), 0);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build {
            classes: [0, 0],
            ..Build::default()
        };
        build.skills.points.insert(toggle_path.to_string(), 1);
        build.skills.points.insert(proc_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "toggle-helm".to_string());

        let base = vec![0.0; vocab.len()];
        // Gear +1 raises the toggle to effective level 2 (200); the on-hit
        // skill contributes 50 at level 1; the passive reserves nothing.
        assert!((ev.toggle_reserved(&build, &base) - 250.0).abs() < 1e-6);
        // Unallocated skills stop reserving.
        build.skills.points.remove(proc_path);
        assert!((ev.toggle_reserved(&build, &base) - 200.0).abs() < 1e-6);
        build.skills.points.remove(toggle_path);
        assert_eq!(ev.toggle_reserved(&build, &base), 0.0);
    }

    /// Pure-formula checks for the isolated reset model:
    /// expected interval = q·a + (1-q)·max(C, a), rate = 1/interval.
    #[test]
    fn reset_rate_formula_q0_reduces_to_cooldown_or_animation_floor() {
        let cast_time = 0.5758;
        // q = 0: no reset ever fires; the cooldown gates the rate, but never
        // below the animation time.
        let (rate, chain) = reset_rate_terms(0.0, 3.0, cast_time);
        assert!((rate - 1.0 / 3.0).abs() < 1e-6);
        assert!((chain - 1.0).abs() < 1e-6);
        let (rate, _) = reset_rate_terms(0.0, 0.3, cast_time);
        assert!((rate - 1.0 / cast_time).abs() < 1e-6, "animation floor");
    }

    #[test]
    fn reset_rate_formula_q1_approaches_animation_rate() {
        let cast_time = 0.5758;
        // q = 1 would reset every cast; the capped q = 0.95 with a >= C still
        // yields interval = a, so the rate is the animation rate.
        let (rate, chain) = reset_rate_terms(0.95, 0.3, cast_time);
        assert!((rate - 1.0 / cast_time).abs() < 1e-6);
        assert!(((chain - 20.0) / 20.0).abs() < 1e-4);
        // With C > a the interval is q·a + (1-q)·C and approaches a as q→1.
        let (rate, _) = reset_rate_terms(0.95, 3.0, cast_time);
        let interval = 0.95 * cast_time + 0.05 * 3.0;
        assert!((rate - 1.0 / interval).abs() < 1e-6);
    }

    #[test]
    fn reset_rate_formula_matches_hand_computed_fixture_numbers() {
        // The honest fixture's Grenado numbers: q = 0.27, C = 2.4s (2.5s at
        // 4% CDR), FastThrow animation 19 frames @ 30fps / speed 1.1 =
        // 0.5758s at 100% cast speed; the fixture's 131% cast speed shortens
        // a to 0.4395s, giving 1 / 1.8707 = 0.5346/s vs the old 1/(1-q)
        // model's 0.5708/s.
        let cast_time = 0.5758;
        let (rate, chain) = reset_rate_terms(0.27, 2.4, cast_time);
        let interval = 0.27 * cast_time + 0.73 * 2.4;
        assert!((rate - 1.0 / interval).abs() < 1e-6);
        assert!((rate - 0.5243).abs() < 1e-3);
        assert!((chain - 1.3699).abs() < 1e-3);
        let (scaled, _) = reset_rate_terms(0.27, 2.4, cast_time / 1.31);
        assert!((scaled - 0.5346).abs() < 1e-3);
    }

    /// End-to-end evaluator check: a cooldown skill plus a reset passive
    /// (Ulzuin's Chosen style) yields the isolated rate, the extra casts in
    /// the ledger, and the energy cost scaled by the sustained rate.
    #[test]
    fn reset_passive_evaluates_to_isolated_sustained_rate() {
        let mut vocab = StatVocab::new();
        let cooldown_reduction = vocab.intern("skillCooldownReduction");
        let chance = vocab.intern("skillCooldownReductionChance");
        let cooldown = vocab.intern("skillCooldownTime");
        let mana_cost = vocab.intern("skillManaCost");
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let main_path = "skills/reset_main.dbr";
        let passive_path = "skills/reset_passive.dbr";

        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Reset main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![
                (fire_min, 100.0),
                (fire_max, 100.0),
                (cooldown, 3.0),
                (mana_cost, 100.0),
            ]],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            cast_time_seconds: 0.5758,
            cast_time_default: 0.6333,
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
        };
        let passive = Skill {
            path: passive_path.to_string(),
            type_name: "Skill_Modifier".to_string(),
            name: "Reset passive".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(cooldown_reduction, 100.0), (chance, 27.0)]],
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main, passive],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);

        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );

        // C = 3.0s, q = 0.27, a = 0.5758s at 100% cast speed.
        assert!((result.main_skill_cooldown - 3.0).abs() < 0.001);
        assert!((result.reset_chance - 0.27).abs() < 0.001);
        assert!((result.cast_time - 0.5758).abs() < 0.001);
        assert!((result.reset_chain_casts - 1.0 / 0.73).abs() < 0.001);
        let interval = 0.27 * 0.5758 + 0.73 * 3.0;
        assert!((result.rate - 1.0 / interval).abs() < 0.001);
        // Extra casts consume energy: per-use cost x sustained rate.
        assert!((result.energy_cost_per_sec - 100.0 * result.rate).abs() < 0.001);
    }

    /// Cast speed shortens the animation, so a higher cast speed raises the
    /// reset sustained rate.
    #[test]
    fn reset_rate_scales_with_cast_speed() {
        let mut vocab = StatVocab::new();
        let cooldown_reduction = vocab.intern("skillCooldownReduction");
        let chance = vocab.intern("skillCooldownReductionChance");
        let cast_speed = vocab.intern("characterSpellCastSpeedModifier");
        let cooldown = vocab.intern("skillCooldownTime");
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let main_path = "skills/reset_main2.dbr";
        let passive_path = "skills/reset_passive2.dbr";
        let haste_path = "skills/reset_haste.dbr";

        let skill = |path: &str, name: &str, type_name: &str, stats: Vec<SparseStat>| Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: name.to_string(),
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
            cast_time_seconds: if type_name == "Skill_Targeted" {
                0.5758
            } else {
                0.0
            },
            cast_time_default: if type_name == "Skill_Targeted" {
                0.6333
            } else {
                0.0
            },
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    skill(
                        main_path,
                        "Reset main",
                        "Skill_Targeted",
                        vec![(fire_min, 100.0), (fire_max, 100.0), (cooldown, 2.4)],
                    ),
                    skill(
                        passive_path,
                        "Reset passive",
                        "Skill_Modifier",
                        vec![(cooldown_reduction, 100.0), (chance, 27.0)],
                    ),
                    skill(
                        haste_path,
                        "Haste",
                        "Skill_Passive",
                        vec![(cast_speed, 31.0)],
                    ),
                ],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);
        build.skills.points.insert(haste_path.to_string(), 1);

        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );

        // 31% cast speed: a = 0.5758 / 1.31 = 0.4395s, and with C = 2.4s at
        // q = 0.27 the rate is 1 / 1.8707 = 0.5346/s — exactly the honest
        // fixture's numbers.
        assert!((result.sheet.cast_speed_pct - 131.0).abs() < 0.001);
        assert!((result.cast_time - 0.5758 / 1.31).abs() < 0.001);
        let interval = 0.27 * result.cast_time + 0.73 * 2.4;
        assert!((result.rate - 1.0 / interval).abs() < 0.001);
        assert!((result.rate - 0.5346).abs() < 0.0015);
    }

    /// Charge skills (Cadence/Savagery/Righteous Fervor) use the authored
    /// charge time as the cast time.
    #[test]
    fn charge_time_is_used_as_cast_time() {
        let mut vocab = StatVocab::new();
        let cooldown_reduction = vocab.intern("skillCooldownReduction");
        let chance = vocab.intern("skillCooldownReductionChance");
        let cooldown = vocab.intern("skillCooldownTime");
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let main_path = "skills/charge_main.dbr";
        let passive_path = "skills/charge_passive.dbr";

        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_WeaponPool_BasicAttack".to_string(),
            name: "Charge main".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(fire_min, 100.0), (fire_max, 100.0), (cooldown, 1.0)]],
            pet_debuff: None,
            exclusive: false,
            rr_freezebound: false,
            // skillChargeTime = 0.35s (Cadence's authored charge time).
            cast_time_seconds: 0.35,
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
        };
        let passive = Skill {
            path: passive_path.to_string(),
            type_name: "Skill_Modifier".to_string(),
            name: "Charge passive".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(cooldown_reduction, 100.0), (chance, 50.0)]],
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main, passive],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(passive_path.to_string(), 1);

        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );

        // C = 1.0s < a = 0.35s? No: a = 0.35s < C, so interval = q·a +
        // (1-q)·C with q = 0.5.
        assert!((result.cast_time - 0.35).abs() < 0.001);
        let interval = 0.5 * 0.35 + 0.5 * 1.0;
        assert!((result.rate - 1.0 / interval).abs() < 0.001);
    }

    /// Charge skills normalize per-use cost by the base cooldown (engine
    /// behavior at profile load): cost 100 / cooldown 2.5 = 40, unreduced,
    /// matching the fixture's Grenado tooltip. Non-charge skills keep the
    /// reduction pipeline (asserted above).
    #[test]
    fn charge_skill_cost_is_normalized_by_base_cooldown() {
        let mut vocab = StatVocab::new();
        vocab.intern("characterLife");
        vocab.intern("characterMana");
        vocab.intern("characterOffensiveAbility");
        vocab.intern("characterDefensiveAbility");
        let mana_cost = vocab.intern("skillManaCost");
        let cooldown = vocab.intern("skillCooldownTime");
        let main_path = "records/skills/playerclass02/grenado1.dbr";
        let main = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: "Grenado".to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![
                (mana_cost, 100.0),
                (cooldown, 2.5),
                (vocab.intern("offensivePhysicalMin"), 100.0),
            ]],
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
            is_charge_skill: true,
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);

        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );

        assert!((result.energy_cost_per_use - 40.0).abs() < 0.001);
        // Sustained drain = normalized cost x rate (1/2.5).
        assert!((result.energy_cost_per_sec - 16.0).abs() < 0.001);
    }

    #[test]
    fn charge_cycle_rate_uses_charge_count_and_displayed_cooldown() {
        // Independent arithmetic: 3 / (3 * 0.357 + round_tenth(1.152))
        // = 3 / 2.271 = 1.321004... . This rejects omitting the charge
        // multiplier from cast time (which would produce about 1.93/s).
        let rate = charge_cycle_rate(3.0, 0.357, 1.152);
        assert!((rate - 1.321_004).abs() < 1e-5);

        // With one charge and no cast gate, only the displayed cooldown sets
        // the cycle: 1 / round_tenth(1.152) = 1 / 1.2.
        assert!((charge_cycle_rate(1.0, 0.0, 1.152) - 0.833_333_3).abs() < 1e-6);
    }

    #[test]
    fn single_charge_skills_keep_the_plain_cooldown_rate() {
        let mut vocab = StatVocab::new();
        let cooldown = vocab.intern("skillCooldownTime");
        let phys_min = vocab.intern("offensivePhysicalMin");
        let main_path = "skills/onecharge.dbr";
        let skill = |path: &str, stats: Vec<SparseStat>| Skill {
            path: path.to_string(),
            type_name: "Skill_Targeted".to_string(),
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
            cast_time_default: 0.6333,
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill(main_path, vec![(cooldown, 1.5), (phys_min, 100.0)])],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );
        // No charge pool: the rate is the plain 1/cooldown, not a cycle.
        assert!(result.charges < 1.01);
        assert!((result.rate - 1.0 / 1.5).abs() < 1e-4);
    }

    /// A devotion star's crit damage folds into the sheet's crit
    /// damage pool exactly like its other stats (the game sheet shows +7%
    /// for the acceptance build: elemental infusion 2 + the Ultos 14d
    /// star's 5).
    #[test]
    fn devotion_star_crit_damage_folds_into_the_sheet() {
        let mut vocab = StatVocab::new();
        let crit = vocab.intern("offensiveCritDamageModifier");
        let star = "records/skills/devotion/tier3_14d.dbr".to_string();
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let mut ev = evaluator(&trees, &vocab, &sets, &items);
        let mut stars = HashMap::new();
        stars.insert(star.clone(), vec![(crit, 5.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build::default();
        build.devotions.stars.push(star);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        let sheet = charsheet::compute_sheet(&base, &vocab);
        assert_eq!(sheet.crit_damage_pct, 5.0);
    }

    /// A star pairing `offensive{X}Modifier` with a non-zero
    /// `{field}ModifierChance` routes into the typed additive percent pool and
    /// never folds into the character pools (the engine's char accumulator
    /// only carries always-on stats); a bare sibling modifier keeps folding
    /// exactly as before. This is the Reckless Tempest tier2_13e idiom.
    #[test]
    fn chance_gated_star_modifier_joins_the_additive_pool_not_the_char_pool() {
        let mut vocab = StatVocab::new();
        let lmod = vocab.intern("offensiveLightningModifier");
        let lchance = vocab.intern("offensiveLightningModifierChance");
        let gated = "records/skills/devotion/tier2_13e.dbr".to_string();
        let bare = "records/skills/devotion/tier2_13c.dbr".to_string();
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let mut ev = evaluator(&trees, &vocab, &sets, &items);
        let mut stars = HashMap::new();
        stars.insert(gated.clone(), vec![(lmod, 250.0), (lchance, 30.0)]);
        stars.insert(bare.clone(), vec![(lmod, 50.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build::default();
        build.devotions.stars.push(gated);
        build.devotions.stars.push(bare);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        assert_eq!(
            base[lmod as usize], 50.0,
            "the bare star folds; the chance-gated star must not"
        );
        let bonus = ev.player_wide_skill_bonus(&build);
        assert_eq!(
            bonus.bonus[damage::LIGHTNING as usize],
            75.0,
            "the chance-gated value is expected-value weighted"
        );
        assert!(
            (bonus.bonus[damage::LIGHTNING as usize] - 75.0).abs() < 1e-4,
            "the additive stream weights by chance/100 (250 x 30% = 75), got {}",
            bonus.bonus[damage::LIGHTNING as usize]
        );
    }

    /// EV-sheet rule, skill-chain-local idiom (synthetic skill): a main
    /// skill pairing `offensive{X}Modifier` 250 with
    /// `{field}ModifierChance` contributes one expected-value entry to the
    /// additive stream. The 0/30/100 cases distinguish absent, partial, and
    /// ungated chances without a second combat-versus-sheet accumulator.
    #[test]
    fn chance_gated_modifier_sheet_contribution_is_value_times_chance() {
        let cases: &[(&str, f32, f32)] = &[
            ("gated at 0%", 0.0, 0.0),
            ("gated at 30%", 30.0, 75.0),
            ("chance 100 is ungated", 100.0, 250.0),
        ];
        for &(label, chance, want) in cases {
            let mut vocab = StatVocab::new();
            let lmod = vocab.intern("offensiveLightningModifier");
            let lchance = vocab.intern("offensiveLightningModifierChance");
            let path = "skills/evsheet.dbr";
            // The gated pair: value 250 with the case's authored chance
            // (100 exercises the engine's >=100-is-ungated boundary).
            let stats = vec![(lmod, 250.0), (lchance, chance)];
            let trees = [
                ClassTree {
                    id: 0,
                    name: "Test".to_string(),
                    mastery: empty_skill(),
                    skills: vec![skill_with(path, "Skill_Targeted", stats)],
                },
                ClassTree {
                    id: 1,
                    name: "Empty".to_string(),
                    mastery: empty_skill(),
                    skills: Vec::new(),
                },
            ];
            let items = empty_items();
            let sets = HashMap::new();
            let ev = evaluator(&trees, &vocab, &sets, &items);
            let mut build = Build {
                classes: [0, 1],
                ..Build::default()
            };
            build.skills.points.insert(path.to_string(), 1);
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            let inputs =
                ev.collect_skill_inputs(&base, &build, &trees[0].skills[0], &[], &mut scratch);
            assert!(
                (inputs.bonus[damage::LIGHTNING as usize] - want).abs() < 1e-4,
                "{label}: additive bucket {}, want {want}",
                inputs.bonus[damage::LIGHTNING as usize]
            );
        }
    }

    /// The excluded arms of the EV-sheet rule: a zero or absent paired
    /// chance never routes the modifier onto the stream (either reading);
    /// it stays a bare skill-side % term.
    #[test]
    fn unpaired_or_zero_chance_modifier_joins_neither_bonus_bucket() {
        for label in ["chance 0", "chance absent"] {
            let mut vocab = StatVocab::new();
            let lmod = vocab.intern("offensiveLightningModifier");
            let lchance = vocab.intern("offensiveLightningModifierChance");
            let path = "skills/evsheet-bare.dbr";
            let stats = if label == "chance 0" {
                vec![(lmod, 250.0), (lchance, 0.0)]
            } else {
                vec![(lmod, 250.0)]
            };
            let trees = [
                ClassTree {
                    id: 0,
                    name: "Test".to_string(),
                    mastery: empty_skill(),
                    skills: vec![skill_with(path, "Skill_Targeted", stats)],
                },
                ClassTree {
                    id: 1,
                    name: "Empty".to_string(),
                    mastery: empty_skill(),
                    skills: Vec::new(),
                },
            ];
            let items = empty_items();
            let sets = HashMap::new();
            let ev = evaluator(&trees, &vocab, &sets, &items);
            let mut build = Build {
                classes: [0, 1],
                ..Build::default()
            };
            build.skills.points.insert(path.to_string(), 1);
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            let inputs =
                ev.collect_skill_inputs(&base, &build, &trees[0].skills[0], &[], &mut scratch);
            assert_eq!(
                inputs.bonus[damage::LIGHTNING as usize],
                0.0,
                "{label}: no combat-stream entry"
            );
            assert_eq!(
                inputs.bonus[damage::LIGHTNING as usize],
                0.0,
                "{label}: no additive-stream entry"
            );
            assert_eq!(
                inputs.terms[damage::LIGHTNING as usize],
                250.0,
                "{label}: the ungated modifier stays a bare % term"
            );
        }
    }

    /// A `{field}ModifierChance` of zero does not gate: the engine's gate
    /// exists only when the paired chance is non-zero, so the modifier stays
    /// an always-on character-pool stat.
    #[test]
    fn zero_chance_pairs_keep_the_modifier_bare_everywhere() {
        let mut vocab = StatVocab::new();
        let lmod = vocab.intern("offensiveLightningModifier");
        let lchance = vocab.intern("offensiveLightningModifierChance");
        let star = "records/skills/devotion/tier9_00a.dbr".to_string();
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let mut ev = evaluator(&trees, &vocab, &sets, &items);
        let mut stars = HashMap::new();
        stars.insert(star.clone(), vec![(lmod, 120.0), (lchance, 0.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build::default();
        build.devotions.stars.push(star);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        assert_eq!(
            base[lmod as usize], 120.0,
            "a zero chance never gates the modifier"
        );
        let bonus = ev.player_wide_skill_bonus(&build);
        assert_eq!(bonus.bonus[damage::LIGHTNING as usize], 0.0);
    }

    /// Per-level indexing gates only the levels whose stat vector pairs a
    /// non-zero chance, and the len-1 clamp applies per array: once the
    /// arrays end, later levels keep reading the last paired entry.
    #[test]
    fn per_level_chance_indexing_gates_exactly_the_paired_levels() {
        let mut vocab = StatVocab::new();
        let lmod = vocab.intern("offensiveLightningModifier");
        let lchance = vocab.intern("offensiveLightningModifierChance");
        let path = "skills/toggled_buff.dbr";
        // Level 1 pairs chance 0 (bare everywhere); level 2 pairs 30 (gated);
        // the clamp serves both arrays to every later level.
        let mut s = empty_skill();
        s.path = path.to_string();
        s.type_name = "Skill_BuffSelfToggled".to_string();
        s.name = path.to_string();
        s.max_level = 2;
        s.ultimate = 5;
        s.level_stats = vec![
            vec![(lmod, 100.0), (lchance, 0.0)],
            vec![(lmod, 100.0), (lchance, 30.0)],
        ];
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![s],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let skill = ev.find_skill(path).unwrap();
        let lvl1 = ev.bonus_routing(ev.skill_at(skill, 1));
        assert!(lvl1.target(lmod).is_none(), "level 1 pairs chance 0");
        assert!(lvl1.machinery.contains(&lchance));
        let lvl5 = ev.bonus_routing(ev.skill_at(skill, 5));
        assert_eq!(
            lvl5.target(lmod),
            Some(&[damage::LIGHTNING][..]),
            "levels past the array end clamp onto the gated pair"
        );
        // The permanent-sheet fold and the player-wide scan agree at the
        // clamped effective level (3 pts -> level 3 -> gated slice).
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.skills.points.insert(path.to_string(), 3);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills_scoped(&mut base, &mut [], &build);
        assert_eq!(
            base[lmod as usize], 0.0,
            "the gated level's value must stay out of the char pool"
        );
        let bonus = ev.player_wide_skill_bonus(&build);
        assert!((bonus.bonus[damage::LIGHTNING as usize] - 30.0).abs() < 1e-4);
        assert!(
            (bonus.bonus[damage::LIGHTNING as usize] - 30.0).abs() < 1e-4,
            "the gated level's expected value is 30 \
             (100 x 30% = 30), got {}",
            bonus.bonus[damage::LIGHTNING as usize]
        );
    }

    /// Proc-payload stars (`*_skill.dbr`) are owned by the uptime-weighted
    /// proc stream: their payloads' own chance-gated modifiers stage the
    /// payload hits through `proc_inputs`, so the player-wide scan must not
    /// pick them up (double counting).
    #[test]
    fn proc_payload_stars_stay_out_of_the_player_wide_bonus_stream() {
        let mut vocab = StatVocab::new();
        let lmod = vocab.intern("offensiveLightningModifier");
        let lchance = vocab.intern("offensiveLightningModifierChance");
        let payload = "records/skills/devotion/tier7_99_skill.dbr".to_string();
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let mut ev = evaluator(&trees, &vocab, &sets, &items);
        let mut stars = HashMap::new();
        stars.insert(payload.clone(), vec![(lmod, 300.0), (lchance, 40.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build::default();
        build.devotions.stars.push(payload);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        assert_eq!(
            base[lmod as usize], 0.0,
            "payload stats never fold unconditionally"
        );
        let bonus = ev.player_wide_skill_bonus(&build);
        assert_eq!(
            bonus.bonus[damage::LIGHTNING as usize],
            0.0,
            "payload gating belongs to proc_inputs, not the player-wide scan"
        );
        assert_eq!(bonus.bonus[damage::LIGHTNING as usize], 0.0);
    }

    /// The elemental chance field gates all three elemental types (the same
    /// fold rule as the bare elemental percent).
    #[test]
    fn elemental_modifier_chance_routes_to_all_three_types() {
        let mut vocab = StatVocab::new();
        let emod = vocab.intern("offensiveElementalModifier");
        let echance = vocab.intern("offensiveElementalModifierChance");
        let star = "records/skills/devotion/tier8_00a.dbr".to_string();
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let mut ev = evaluator(&trees, &vocab, &sets, &items);
        let mut stars = HashMap::new();
        stars.insert(star.clone(), vec![(emod, 60.0), (echance, 20.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build::default();
        build.devotions.stars.push(star);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_devotions(&mut base, &mut [], &build);
        assert_eq!(base[emod as usize], 0.0);
        let bonus = ev.player_wide_skill_bonus(&build);
        for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
            assert_eq!(bonus.bonus[t as usize], 12.0, "type {t}");
            assert!(
                (bonus.bonus[t as usize] - 12.0).abs() < 1e-4,
                "type {t}: expected value 60 x 20%, got {}",
                bonus.bonus[t as usize]
            );
        }
    }

    /// Gear-side completion records use the same additive chance route as
    /// devotion and skill records. Exercise a base item, suffix, augment,
    /// component, and relic completion record with the data-shaped global
    /// total-damage fields.
    #[test]
    fn gear_addon_and_relic_global_chance_route_to_expected_value() {
        let mut vocab = StatVocab::new();
        let total = vocab.intern("offensiveTotalDamageModifier");
        let chance = vocab.intern("offensiveTotalDamageModifierChance");
        let stats = || vec![(total, 100.0), (chance, 30.0)];
        let base_path = "records/items/test_relic_base.dbr";
        let suffix_path = "records/items/lootaffixes/test_enchant.dbr";
        let augment_path = "records/items/augments/test_addon.dbr";
        let component_path = "records/items/components/test_component.dbr";
        let relic_path = "records/items/lootaffixes/completionrelics/test_relic_bonus.dbr";
        let mut items = empty_items();
        let mut base_item = item(base_path, Slot::Head, Vec::new());
        base_item.stats = stats();
        items.items.push(base_item);
        items.by_path.insert(base_path.to_string(), 0);
        let mut suffix = item(suffix_path, Slot::Head, Vec::new());
        suffix.stats = stats();
        items.suffixes.push(suffix);
        items.affix_by_path.insert(suffix_path.to_string(), (1, 0));
        let mut augment = item(augment_path, Slot::Head, Vec::new());
        augment.stats = stats();
        items.augments.push(augment);
        items.augment_by_path.insert(augment_path.to_string(), 0);
        let mut component = item(component_path, Slot::Head, Vec::new());
        component.stats = stats();
        items.components.push(component);
        items
            .component_by_path
            .insert(component_path.to_string(), 0);
        let mut relic = item(relic_path, Slot::Head, Vec::new());
        relic.stats = stats();
        items.relic_bonuses.push(relic);
        let trees = [tree0()];
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, base_path.to_string());
        build
            .gear
            .suffix
            .insert(Slot::Head, suffix_path.to_string());
        build
            .gear
            .augment
            .insert(Slot::Head, augment_path.to_string());
        build
            .gear
            .component
            .insert(Slot::Head, component_path.to_string());
        build.gear.relic_bonus = Some(relic_path.to_string());
        let mut folded = vec![0.0; vocab.len()];
        ev.fold_gear(&mut folded, &mut [], &build);
        assert_eq!(folded[total as usize], 0.0);
        let bonus = ev.player_wide_skill_bonus(&build);
        for t in 0..N_TYPES {
            assert!((bonus.bonus[t] - 150.0).abs() < 1e-3, "type {t}");
        }
    }

    /// All percent sources share one typed additive accumulator. A chance
    /// gated +250% at 30% therefore adds 75 points to lightning, while a
    /// bare +100% adds 100 points to fire.
    #[test]
    fn chance_gated_modifiers_join_the_additive_percent_pool() {
        let mut vocab = StatVocab::new();
        vocab.intern("offensiveLightningModifier");
        let path = "skills/staged.dbr";
        skill_with(path, "Skill_Targeted", vec![]);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill_with(path, "Skill_Targeted", vec![])],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        let mut terms = [0.0; N_TYPES];
        terms[damage::LIGHTNING as usize] = 100.0;
        terms[damage::FIRE as usize] = 100.0;
        let mut bonus = [0.0; N_TYPES];
        bonus[damage::LIGHTNING as usize] = 250.0;
        bonus[damage::LIGHTNING as usize] = 75.0;
        let mut flat_single = [0.0; N_TYPES];
        flat_single[damage::LIGHTNING as usize] = 10.0;
        flat_single[damage::FIRE as usize] = 10.0;
        let inputs = SkillInputs {
            level: 1,
            main_skill_stats: &[],
            stats: vec![],
            terms,
            bonus,
            skill_conversions: vec![],
            item_modifiers: vec![],
            leech_sources: vec![],
            dot_sources: vec![],
            itemmod_flat_min: [0.0; N_TYPES],
            itemmod_flat_max: [0.0; N_TYPES],
            itemmod_flat_single: [0.0; N_TYPES],
            mod_flat_min: [0.0; N_TYPES],
            mod_flat_max: [0.0; N_TYPES],
            mod_flat_single: [0.0; N_TYPES],
            flat_min: [0.0; N_TYPES],
            flat_max: [0.0; N_TYPES],
            flat_single,
        };
        let base = vec![0.0; vocab.len()];
        let skill = ev.find_skill(path).unwrap();
        let hr = ev.compute_hit(&base, &[], &inputs, &[], &build, 1, skill);
        // Lightning: 10 x (1 + (100 + 75)/100) = 27.5.
        // Fire: 10 x (1 + 100/100) = 20.
        assert!(
            (hr.hit[damage::LIGHTNING as usize] - 27.5).abs() < 1e-3,
            "lightning {}",
            hr.hit[damage::LIGHTNING as usize]
        );
        assert!(
            (hr.hit[damage::FIRE as usize] - 20.0).abs() < 1e-3,
            "fire {}",
            hr.hit[damage::FIRE as usize]
        );
        for (t, want) in [(damage::LIGHTNING, 27.5), (damage::FIRE, 20.0)] {
            assert!(
                (hr.tooltip_hit[t as usize] - want).abs() < 1e-3,
                "{} tooltip hit {}",
                damage::type_name(t),
                hr.tooltip_hit[t as usize]
            );
        }
    }

    #[test]
    fn sheet_mode_is_per_hit_times_rate_without_crit_or_mitigation() {
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let main_path = "skills/sheetmode.dbr";
        let skill = Skill {
            path: main_path.to_string(),
            type_name: "Skill_Targeted".to_string(),
            name: main_path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions: Vec::new(),
            level_stats: vec![vec![(phys_min, 100.0)]],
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
        };
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[90.0; N_TYPES],
            &CharConfig::default(),
        );
        // Sheet mode: the tooltip-semantics per-hit x rate — independent of
        // the target's 90% resists and of the crit roll.
        assert!((result.sheet_dps - result.sheet_per_hit * result.rate).abs() < 1e-2);
        // The combat product applies the target's mitigation, so the
        // headline drops far below the unmitigated sheet line.
        assert!(
            result.dps < result.sheet_dps * 0.5,
            "dps {} sheet {} rate {} dmg {:?} per_hit {:?}",
            result.dps,
            result.sheet_dps,
            result.rate,
            result.dmg_breakdown,
            result.per_hit
        );
        assert!((result.sheet_dps - 100.0 * result.rate).abs() < 1e-2);
    }

    #[test]
    fn transmuted_skill_drops_uncovered_tree_modifier_flat() {
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let fire_min = vocab.intern("offensiveFireMin");
        let main_path = "skills/transmutedmain.dbr";
        let mod_path = "skills/transmutedmod.dbr";
        let transmuter_path = "skills/transmuter.dbr";
        let skill = |path: &str,
                     type_name: &str,
                     stats: Vec<SparseStat>,
                     conversions: Vec<(u8, u8, f32)>| Skill {
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            tier: 0,
            mastery_req: 0,
            max_level: 1,
            ultimate: 1,
            links: Vec::new(),
            modifiers: Vec::new(),
            conversions,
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
        };
        let mut main = skill(
            main_path,
            "Skill_AttackProjectile",
            vec![(phys_min, 100.0)],
            Vec::new(),
        );
        main.modifiers = vec![mod_path.to_string(), transmuter_path.to_string()];
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    main,
                    skill(
                        mod_path,
                        "Skill_Modifier",
                        vec![(fire_min, 50.0)],
                        Vec::new(),
                    ),
                    skill(
                        transmuter_path,
                        "Skill_Transmuter",
                        Vec::new(),
                        vec![(damage::PHYS, damage::LIGHTNING, 100.0)],
                    ),
                ],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(mod_path.to_string(), 1);
        build.skills.points.insert(transmuter_path.to_string(), 1);
        let result = ev.evaluate(
            &build,
            Some(main_path),
            &[0.0; N_TYPES],
            &CharConfig::default(),
        );
        // Skyfire-style: the modifier's fire flat is not covered by the
        // conversion and never reaches the tooltip line (the game's
        // transmuted tooltip is a single lightning line) — the COMBAT hit
        // keeps it (the GI overlay shows real fire per hit).
        assert!(
            result.per_hit[damage::FIRE as usize] > 49.0,
            "combat hit must keep the modifier fire: {:?}",
            result.per_hit
        );
        assert!(
            (result.sheet_per_hit - 100.0).abs() < 1e-2,
            "tooltip per-hit must drop the uncovered fire: {}",
            result.sheet_per_hit
        );
        assert!(result.per_hit[damage::LIGHTNING as usize] > 99.0);
    }

    #[test]
    fn mastery_bonus_applies_only_to_its_own_class_skills() {
        let vocab = StatVocab::new();
        let demo = "records/skills/playerclass02/_classtree_class02.dbr".to_string();
        let demo_mastery = "records/skills/playerclass02/_classtraining_class02.dbr".to_string();
        let demo_skill = "records/skills/playerclass02/some1.dbr".to_string();
        let arc_skill = "records/skills/playerclass03/some1.dbr".to_string();
        let mk = |path: &str| Skill {
            path: path.to_string(),
            type_name: "Skill_Passive".to_string(),
            name: path.to_string(),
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
        };
        let mut demo_mastery_skill = mk(&demo_mastery);
        demo_mastery_skill.type_name = "Skill_Mastery".to_string();
        let trees = [
            ClassTree {
                id: 2,
                name: "Demolitionist".to_string(),
                mastery: demo_mastery_skill,
                skills: vec![mk(&demo_skill)],
            },
            ClassTree {
                id: 3,
                name: "Arcanist".to_string(),
                mastery: empty_skill(),
                skills: vec![mk(&arc_skill)],
            },
        ];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        // "+1 to Demolitionist" (the belt's mastery-wide bonus) adds to the
        // Demo skill only; the Arcanist skill must not leak.
        assert_eq!(ev.mastery_bonus(&[(demo.clone(), 1)], &demo_skill), 1);
        assert_eq!(ev.mastery_bonus(&[(demo.clone(), 1)], &arc_skill), 0);
        // The training-record spelling resolves the same tree.
        assert_eq!(ev.mastery_bonus(&[(demo_mastery, 1)], &demo_skill), 1);
    }

    #[test]
    fn exact_devotion_stars_exclude_proc_payload_but_keep_passive_node() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: Vec::new(),
        }];
        let items = empty_items();
        let sets = HashMap::new();
        let constellations = HashMap::from([(
            "constellation".to_string(),
            vec![
                "records/skills/devotion/tier1_01a.dbr".to_string(),
                "records/skills/devotion/tier1_01b_skill.dbr".to_string(),
            ],
        )]);
        let star_stats = HashMap::from([
            (
                "records/skills/devotion/tier1_01a.dbr".to_string(),
                vec![(life, 100.0)],
            ),
            (
                "records/skills/devotion/tier1_01b_skill.dbr".to_string(),
                vec![(life, 900.0)],
            ),
        ]);
        let affinity = HashMap::new();
        let names = HashMap::new();
        let mut ev = Evaluator {
            trees: &trees,
            items: &items,
            vocab: &vocab,
            constellations: &constellations,
            star_stats: &star_stats,
            affinity: &affinity,
            devotion_names: &names,
            procs: &HashMap::new(),
            sets: &sets,
            skill_index: HashMap::new(),
            item_sets: HashMap::new(),
            refs: StatRefs::default(),
            sheet_refs: charsheet::SheetRefs::default(),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: std::collections::HashMap::new(),
            cache: Default::default(),
            bonus_cache: Default::default(),
        };
        ev.build_index();

        let mut build = Build::default();
        build.devotions.stars = vec![
            "records/skills/devotion/tier1_01a.dbr".to_string(),
            "records/skills/devotion/tier1_01b_skill.dbr".to_string(),
        ];
        build.devotions.points_spent = 55;
        let mut base = vec![0.0; vocab.len()];
        assert_eq!(ev.fold_devotions(&mut base, &mut [], &build), 2);
        assert_eq!(base[life as usize], 100.0);

        build.devotions.stars.clear();
        build
            .devotions
            .constellations
            .push("constellation".to_string());
        let mut base = vec![0.0; vocab.len()];
        assert_eq!(ev.fold_devotions(&mut base, &mut [], &build), 2);
        assert_eq!(base[life as usize], 100.0);
    }

    #[test]
    fn evaluate_folds_set_bonus_in_full_evaluation() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let mut sets = HashMap::new();
        sets.insert(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec![
                    "item1".to_string(),
                    "item2".to_string(),
                    "item3".to_string(),
                ],
                stats: vec![vec![(life, 10.0)], vec![(life, 25.0)], vec![(life, 50.0)]],
                conversions: vec![],
                skill_bonuses: vec![vec![]; 3],
                mastery_bonuses: vec![vec![]; 3],
                skill_modifiers: vec![vec![]; 3],
                granted_skills: vec![vec![]; 3],
                dual_wield_melee: vec![false; 3],
                dual_wield_ranged: vec![false; 3],
            },
        );
        let items = empty_items();
        let trees = [tree0()];
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.gear.items.insert(Slot::Ring1, "item1".to_string());
        build.gear.items.insert(Slot::Ring2, "item2".to_string());
        build.gear.items.insert(Slot::Amulet, "item3".to_string());

        let cfg = CharConfig::default();
        let res = ev.evaluate(&build, None, &[0.0; N_TYPES], &cfg);
        // Base life is 250 at the base 50 attributes; the 3-piece set adds
        // +50 exactly once.
        assert!(
            (res.sheet.life - 300.0).abs() < 1e-3,
            "life was {}",
            res.sheet.life
        );
    }

    // ----: archetype evaluator mechanics ----

    fn skill_with(path: &str, type_name: &str, stats: Vec<SparseStat>) -> Skill {
        let mut s = empty_skill();
        s.path = path.to_string();
        s.type_name = type_name.to_string();
        s.name = path.to_string();
        s.max_level = 16;
        s.ultimate = 26;
        s.level_stats = vec![stats];
        s
    }

    #[test]
    fn player_scaled_mine_applies_player_conversion_rr_and_hellfire() {
        use crate::confidence::{Confidence, Relevance, build_confidence_components};
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let cold_pct = vocab.intern("offensiveColdModifier");
        let fire_dot = vocab.intern("offensiveSlowFireMin");
        let duration = vocab.intern("offensiveSlowFireDurationMin");
        let chaos = vocab.intern("offensiveChaosMin");
        let chaos_resist = vocab.intern("defensiveChaos");
        let rr_ele = vocab.intern("__petRrElemental");
        let limit = vocab.intern("petLimit");
        let burst = vocab.intern("petBurstSpawn");
        let thermite = "records/skills/playerclass02/thermitemines1.dbr";
        let hellfire = "records/skills/playerclass02/thermitemines2_petmod.dbr";
        let mut spawn = skill_with(
            thermite,
            "Skill_TargetedSpawnPet",
            vec![(limit, 6.0), (burst, 3.0)],
        );
        spawn.pet_debuff = Some(vec![vec![(rr_ele, -20.0)]]);
        spawn.pet_spawn = Some(gd_model::skills::PetSpawn {
            attack: Box::new(skill_with(
                "skills/flare.dbr",
                "Skill_BuffRadiusToggled",
                vec![(fire, 100.0), (fire_dot, 30.0), (duration, 2.0)],
            )),
            innate: None,
            attack_speed_tag: None,
            pet_type: "PetPlayerScaling".into(),
            modifier_nodes: vec![hellfire.into()],
            ttl_seconds: Some(18.0),
            base_oa: None,
        });
        let modifier = skill_with(
            hellfire,
            "SkillSecondary_PetModifier",
            vec![(chaos, 50.0), (chaos_resist, -10.0)],
        );
        let trees = [ClassTree {
            id: 2,
            skills: vec![spawn, modifier],
            ..tree0()
        }];
        let mut items = empty_items();
        let mut ring = item(
            "gear/cold.dbr",
            Slot::Ring1,
            vec![(damage::FIRE, damage::COLD, 100.0)],
        );
        // The large player gear flat and pet damage bonus belong to other streams.
        ring.stats = vec![(fire, 1000.0), (cold_pct, 100.0)];
        ring.pet_bonus = vec![(cold_pct, 2000.0)];
        items.by_path.insert(ring.path.clone(), 0);
        items.items.push(ring);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            level: 100,
            classes: [2, 0],
            main_skill: Some(thermite.into()),
            ..Build::default()
        };
        build.gear.items.insert(Slot::Ring1, "gear/cold.dbr".into());
        build.skills.points.insert(thermite.into(), 1);
        build.skills.points.insert(hellfire.into(), 1);
        let mut resists = [0.0; N_TYPES];
        resists[damage::COLD as usize] = 20.0;
        resists[damage::CHAOS as usize] = 10.0;
        let target = TargetProfile::from_resists(&resists);
        let cfg = CharConfig::default();
        let result = ev.evaluate_target(&build, Some(thermite), &target, &cfg);
        let mine = &result.pets[0];
        let near = |got: f32, expected: f32| {
            assert!((got - expected).abs() < 0.001, "{got} vs {expected}")
        };
        near(result.dps, 0.0);
        near(mine.rate, 1.0);
        near(mine.hit[damage::COLD as usize], 200.0 * mine.crit);
        near(mine.hit[damage::CHAOS as usize], 50.0 * mine.crit);
        near(mine.dot[damage::COLD as usize], 30.0 * mine.crit);
        near(result.dps_total(), (200.0 + 50.0 + 30.0) * 6.0 * mine.crit);
        assert_eq!(mine.pet_bonus_sources, 0);
        let (base, _, _) = fold_build_base(&ev, &build, &cfg);
        let rr = ev.compute_rr(&base, &build, false);
        let cadence = [(thermite.into(), 1.0 / 18.0)].into_iter().collect();
        let scheduled = ev.pet_dps_with_cadence(&build, &target, &rr, &cadence);
        near(scheduled[0].uptime, 0.5);
        let confidence = build_confidence_components(&ev, &build, Some(thermite), &result);
        assert!(confidence.iter().any(|entry| entry.record == thermite
            && entry.confidence == Confidence::Approximate
            && entry.relevance == Relevance::Headline));
        assert!(
            confidence
                .iter()
                .all(|entry| entry.confidence != Confidence::Unsupported
                    || entry.relevance != Relevance::Headline)
        );
        crate::ledger::verify_against_evaluator(&ev, &build, thermite, &target, &[], true, &cfg)
            .unwrap();
    }

    #[test]
    fn savagery_and_righteous_fervor_use_max_charge_and_rank_with_approximate_confidence() {
        use crate::confidence::{Confidence, build_confidence_components};
        let mut vocab = StatVocab::new();
        let charge = vocab.intern(gd_model::skills::MAX_CHARGE_SCALE);
        let weapon_damage = vocab.intern("weaponDamagePct");
        let fire = vocab.intern("offensiveFireMin");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let fire_dot = vocab.intern("offensiveSlowFireMin");
        let duration = vocab.intern("offensiveSlowFireDurationMin");
        let paths = [
            "records/skills/playerclass06/savagery1.dbr",
            "records/skills/playerclass09/righteousfervor1.dbr",
        ];
        let stats = vec![
            (weapon_damage, 80.0),
            (fire, 100.0),
            (fire_pct, 50.0),
            (fire_dot, 20.0),
            (duration, 2.0),
        ];
        let skills = paths
            .iter()
            .map(|path| {
                let mut skill = skill_with(path, "Skill_WeaponPool_ChargedScaling", stats.clone());
                skill.level_stats = [1.0, 1.2]
                    .into_iter()
                    .map(|scale| {
                        let mut rank = stats.clone();
                        rank.push((charge, scale));
                        rank
                    })
                    .collect();
                skill
            })
            .collect();
        let trees = [ClassTree {
            id: 6,
            skills,
            ..tree0()
        }];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::default();
        for path in paths {
            let mut build = Build {
                main_skill: Some(path.into()),
                classes: [6, 0],
                ..Build::default()
            };
            build.skills.points.insert(path.into(), 1);
            let lower = ev.evaluate_target(&build, Some(path), &target, &cfg);
            build.skills.points.insert(path.into(), 2);
            let upper = ev.evaluate_target(&build, Some(path), &target, &cfg);
            let t = damage::FIRE as usize;
            assert!((lower.per_hit[t] - 150.0).abs() < 0.01);
            assert!((upper.per_hit[t] - 192.0).abs() < 0.01);
            assert!((upper.dot_dps / lower.dot_dps - 1.2).abs() < 0.01);
            let skill = ev.find_skill(path).unwrap();
            let base = vec![0.0; vocab.len()];
            let mut scratch = Vec::new();
            let inputs = ev.collect_skill_inputs(&base, &build, skill, &[], &mut scratch);
            let hit = ev.compute_hit(&base, &[], &inputs, &[], &build, 2, skill);
            assert!((hit.weapon_effect_scale - 0.96).abs() < 0.001);
            let confidence = build_confidence_components(&ev, &build, Some(path), &upper);
            assert!(confidence.iter().any(|entry| entry.record == path
                && entry.mechanic == "selected main action mechanics"
                && entry.confidence == Confidence::Approximate));
            assert!(
                confidence.iter().all(
                    |entry| entry.record != path || entry.confidence != Confidence::Unsupported
                )
            );
            crate::ledger::verify_against_evaluator(&ev, &build, path, &target, &[], true, &cfg)
                .unwrap();
        }
    }

    #[test]
    fn unmodeled_provoke_on_block_is_supporting() {
        use crate::confidence::{
            Confidence, ConfidenceReport, Relevance, build_confidence_components,
        };
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let provoke = "records/skills/itemskills/item_retribution_01.dbr";
        let controller = "records/controllers/provoke_on_block.dbr";
        let mut skill = skill_with(provoke, "Skill_AttackRadius", vec![(fire, 100.0)]);
        skill.name = "Provoke".into();
        items.grants.skills.insert(provoke.into(), skill);
        items.grants.damage_flags.insert(provoke.into(), true);
        items
            .grants
            .controllers
            .insert(controller.into(), (ProcTrigger::OnBlock, 100.0));
        let medal = grant_item(
            &mut items,
            "gear/provoke.dbr",
            Slot::Medal,
            vec![(provoke.into(), 1, Some(controller.into()))],
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Medal, medal);
        let mut result = ev.evaluate_target(
            &build,
            None,
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        // The empty outcomes simulate a scheduler unable to evaluate the payload.
        result.grants = ev.grant_reports(&build, true, &ProcStreamOutcomes::none());
        let confidence = build_confidence_components(&ev, &build, None, &result);
        assert!(confidence.iter().any(|entry| entry.record == provoke
            && entry.confidence == Confidence::Approximate
            && entry.relevance == Relevance::Supporting));
        assert_ne!(
            ConfidenceReport::new(confidence).absolute(),
            Confidence::Unsupported
        );
    }

    /// A timed self-buff with an authored window and cadence.
    fn timed_skill(
        path: &str,
        stats: Vec<SparseStat>,
        duration: f32,
        cooldown: f32,
        cast: f32,
    ) -> Skill {
        let mut s = skill_with(path, "Skill_BuffSelfDuration", stats);
        s.duration_seconds = duration;
        s.cooldown_seconds = cooldown;
        s.cast_time_seconds = cast;
        s
    }

    /// A pressed timed self-buff never folds into the
    /// raw base; its expected-uptime contribution merges exactly once via
    /// `timed_buff_fold`/`apply_timed_buff_fold` — partial, full, and
    /// near-zero uptimes included. Permanent passives and toggles beside it
    /// stay byte-identical to their authored values.
    #[test]
    fn timed_buff_folds_at_expected_uptime_and_permanents_stay_authored() {
        let mut vocab = StatVocab::new();
        let oa_partial = vocab.intern("characterOffensiveAbility");
        let oa_full = vocab.intern("characterDefensiveAbility");
        let oa_zero = vocab.intern("characterLife");
        let sets = HashMap::new();
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    // 10s window over a 15s cooldown + 5s animation: uptime 1/2.
                    timed_skill(
                        "skills/timed.dbr",
                        vec![(oa_partial, 50.0)],
                        10.0,
                        15.0,
                        5.0,
                    ),
                    // 30s window over the same cycle: clamped at full uptime.
                    timed_skill("skills/full.dbr", vec![(oa_full, 40.0)], 30.0, 15.0, 5.0),
                    // 10s window on a 1000s cooldown: essentially never up.
                    timed_skill("skills/rare.dbr", vec![(oa_zero, 25.0)], 10.0, 1000.0, 0.0),
                    // Authored always-on records must not move.
                    skill_with(
                        "skills/passive.dbr",
                        "Skill_Passive",
                        vec![(oa_partial, 20.0)],
                    ),
                    skill_with(
                        "skills/toggled.dbr",
                        "Skill_BuffSelfToggled",
                        vec![(oa_partial, 30.0)],
                    ),
                ],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        for path in [
            "skills/timed.dbr",
            "skills/full.dbr",
            "skills/rare.dbr",
            "skills/passive.dbr",
            "skills/toggled.dbr",
        ] {
            build.skills.points.insert(path.to_string(), 1);
        }
        assert!(ev.has_timed_buffs(&build));

        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills(&mut base, &mut [], &build);
        // The raw base carries none of the timed buffs' stats...
        assert_eq!(
            base[oa_full as usize], 0.0,
            "full-uptime record still skipped"
        );
        assert_eq!(base[oa_zero as usize], 0.0);
        //...and the permanent records keep their authored values.
        assert_eq!(
            base[oa_partial as usize], 50.0,
            "passive 20 + toggle 30 fold authored; the timed buff does not"
        );

        // The fold owns each timed record exactly once with its uptime.
        let fold = ev.timed_buff_fold(&build);
        assert_eq!(
            fold.rows.len(),
            3,
            "{:?}",
            fold.rows
                .iter()
                .map(|r| r.skill.clone())
                .collect::<Vec<_>>()
        );
        let by_path = |p: &str| fold.rows.iter().find(|r| r.skill == p).unwrap();
        assert!((by_path("skills/timed.dbr").uptime - 0.5).abs() < 1e-6);
        assert!((by_path("skills/full.dbr").uptime - 1.0).abs() < 1e-6);
        assert!((by_path("skills/rare.dbr").uptime - 0.01).abs() < 1e-6);

        let mut combat = base.clone();
        let mut min_only = vec![0.0; vocab.len()];
        ev.apply_timed_buff_fold(&fold, &mut combat, &mut min_only);
        assert!(
            (combat[oa_partial as usize] - 75.0).abs() < 1e-4,
            "authored 50 (passive+toggle) + 50 x 1/2"
        );
        assert!(
            (combat[oa_full as usize] - 40.0).abs() < 1e-4,
            "authored at full uptime"
        );
        assert!((combat[oa_zero as usize] - 0.25).abs() < 1e-4, "25 x 0.01");
    }

    #[test]
    fn timed_chance_modifier_applies_ev_before_uptime() {
        let mut vocab = StatVocab::new();
        let modifier = vocab.intern("offensiveLightningModifier");
        let chance = vocab.intern("offensiveLightningModifierChance");
        let path = "skills/timed-chance.dbr";
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![timed_skill(
                    path,
                    vec![(modifier, 250.0), (chance, 30.0)],
                    10.0,
                    15.0,
                    5.0,
                )],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.skills.points.insert(path.to_string(), 1);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills(&mut base, &mut [], &build);
        assert_eq!(base[modifier as usize], 0.0);
        let fold = ev.timed_buff_fold(&build);
        let mut combat = base;
        ev.apply_timed_buff_fold(&fold, &mut combat, &mut []);
        assert!((combat[modifier as usize] - 37.5).abs() < 1e-4);
        assert_eq!(combat[chance as usize], 0.0);
        assert_eq!(
            ev.player_wide_skill_bonus(&build).bonus[damage::LIGHTNING as usize],
            0.0
        );
    }

    /// A linked timed buff record (`buffSkillName` target) is weighted like
    /// a direct one instead of folding always-on through its parent.
    #[test]
    fn linked_timed_buff_record_is_weighted_not_always_on() {
        let mut vocab = StatVocab::new();
        let oa = vocab.intern("characterOffensiveAbility");
        let sets = HashMap::new();
        let mut parent = skill_with("skills/parent.dbr", "Skill_Passive", vec![(oa, 5.0)]);
        parent.links.push((
            "buffSkillName".to_string(),
            "skills/link_buff.dbr".to_string(),
        ));
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    parent,
                    timed_skill("skills/link_buff.dbr", vec![(oa, 100.0)], 10.0, 15.0, 5.0),
                ],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build
            .skills
            .points
            .insert("skills/parent.dbr".to_string(), 1);

        let mut base = vec![0.0; vocab.len()];
        ev.fold_skills(&mut base, &mut [], &build);
        assert_eq!(
            base[oa as usize], 5.0,
            "only the parent's authored stats reach the base"
        );
        let fold = ev.timed_buff_fold(&build);
        assert_eq!(fold.rows.len(), 1);
        assert_eq!(fold.rows[0].source, "linked buff record");
        assert!((fold.rows[0].uptime - 0.5).abs() < 1e-6);
    }

    /// Dedupe guard: a granted duration buff is
    /// counted exactly once — excluded from the always-on sheet fold, absent
    /// from the proc machinery (no auto-controller means no modeled
    /// proc), owned by the timed-buff fold, and reported once.
    #[test]
    fn granted_duration_buff_is_counted_exactly_once_at_expected_uptime() {
        let mut vocab = StatVocab::new();
        let oa = vocab.intern("characterOffensiveAbility");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let buff_path = "skills/item_timed_buff.dbr";
        items.grants.skills.insert(
            buff_path.to_string(),
            timed_skill(buff_path, vec![(oa, 60.0)], 10.0, 15.0, 5.0),
        );
        let item_path = grant_item(
            &mut items,
            "items/buff_gear.dbr",
            Slot::Chest,
            vec![(buff_path.to_string(), 1, None)],
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Chest, item_path);

        // Not a modeled proc: the §8.1 payload machinery has no term for it.
        assert!(ev.modeled_procs(&build).is_empty());
        // The sheet/gear fold carries none of its stats...
        let mut base = vec![0.0; vocab.len()];
        ev.fold_gear(&mut base, &mut [], &build);
        assert_eq!(
            base[oa as usize], 0.0,
            "granted timed buff stays off the sheet"
        );
        //...the timed fold owns it exactly once...
        let fold = ev.timed_buff_fold(&build);
        assert_eq!(fold.rows.len(), 1);
        assert_eq!(fold.rows[0].source, "item grant");
        let mut combat = base.clone();
        ev.apply_timed_buff_fold(&fold, &mut combat, &mut []);
        assert!(
            (combat[oa as usize] - 30.0).abs() < 1e-4,
            "60 x uptime 1/2, applied exactly once"
        );
        //...and one full evaluation reports the same single row.
        let result = ev.evaluate_target(
            &build,
            None::<&str>,
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert_eq!(result.timed_buffs.len(), 1);
        assert!((result.timed_buffs[0].uptime - 0.5).abs() < 1e-6);
        // Confidence wiring: the fold surfaces as an explicit Approximate
        // component citing the cadence assumption — never silence.
        let comps = crate::confidence::build_confidence_components(&ev, &build, None, &result);
        let fold_comp = comps
            .iter()
            .find(|c| c.record == "timed buff folds")
            .expect("timed buff folds confidence component must exist");
        assert!(
            matches!(
                fold_comp.confidence,
                crate::confidence::Confidence::Approximate
            ),
            "{fold_comp:?}"
        );
        assert!(fold_comp.reason.contains("cooldown+cast"), "{fold_comp:?}");
    }

    #[test]
    fn wps_chances_renormalize_when_total_exceeds_100() {
        // Official combat-guide rule: when the total chance of passively
        // activated weapon skills exceeds 100%, all basic attacks are
        // replaced and the chances determine their relative frequency.
        let [a, b, c] = Evaluator::wps_renormalize(&[50.0, 50.0, 50.0])[..] else {
            panic!("three chances");
        };
        assert!((a - 100.0 / 3.0).abs() < 1e-4, "got {a}");
        assert!((b - 100.0 / 3.0).abs() < 1e-4);
        assert!((c - 100.0 / 3.0).abs() < 1e-4);
        // Totals at or below 100 keep their chances; the basic attack fills
        // the remainder.
        assert_eq!(Evaluator::wps_renormalize(&[30.0, 30.0]), vec![30.0, 30.0]);
        assert_eq!(Evaluator::wps_renormalize(&[100.0]), vec![100.0]);
        assert!(Evaluator::wps_renormalize(&[]).is_empty());
        // 150 total scales down proportionally.
        assert_eq!(
            Evaluator::wps_renormalize(&[50.0, 100.0]),
            vec![100.0 / 3.0, 200.0 / 3.0]
        );
    }

    #[test]
    fn weapon_pool_rows_keep_their_own_local_leech_source() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let chance = vocab.intern("skillChanceWeight");
        let leech = vocab.intern("offensiveLifeLeechMin");
        let main_path = "skills/default_attack.dbr";
        let wps_path = "skills/wps_leech.dbr";
        let main = skill_with(main_path, "Skill_WeaponPool_Default", Vec::new());
        let wps = skill_with(
            wps_path,
            "Skill_WPAttack",
            vec![(fire_min, 100.0), (chance, 100.0), (leech, 25.0)],
        );
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, wps],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            main_skill: Some(main_path.to_string()),
            ..Build::default()
        };
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(wps_path.to_string(), 1);

        let result = ev.evaluate_target(
            &build,
            Some(main_path),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert!(result.dps > 0.0);
        assert!((result.leech.health_per_second - 0.25 * result.dps).abs() < 1e-4);
        assert!(result.leech.terms.iter().any(|term| {
            term.damage_source == wps_path
                && term.leech_source == wps_path
                && term.damage_kind == LeechDamageKind::WeaponPoolSkill
                && term.application == LeechApplication::SkillLocal
        }));
    }

    #[test]
    fn physical_armor_uses_the_post_resistance_hit_in_main_and_attack_mix_paths() {
        for type_name in ["Skill_AttackProjectile", "Skill_WeaponPool_Default"] {
            let mut vocab = StatVocab::new();
            let phys_min = vocab.intern("offensivePhysicalMin");
            let sets = HashMap::new();
            let path = "skills/physical_main.dbr";
            let main = skill_with(path, type_name, vec![(phys_min, 1_000.0)]);
            let trees = [ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![main],
            }];
            let items = empty_items();
            let ev = evaluator(&trees, &vocab, &sets, &items);
            let mut build = Build::default();
            build.skills.points.insert(path.to_string(), 1);
            let mut target = TargetProfile::default();
            target.resists[damage::PHYS as usize] = 50.0;
            target.armor = 400.0;
            target.absorption = 100.0;
            let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);

            let result = ev.evaluate_target(&build, Some(path), &target, &cfg);

            assert!(
                (result.dmg_breakdown[damage::PHYS as usize] - 100.0).abs() < 1e-3,
                "{type_name} dealt {} physical instead of 100",
                result.dmg_breakdown[damage::PHYS as usize]
            );
        }
    }

    #[test]
    fn dot_sources_stack_independently_with_their_own_durations() {
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        let sets = HashMap::new();
        let main_path = "skills/dot_main.dbr";
        let mod_path = "skills/dot_mod.dbr";
        let main = skill_with(
            main_path,
            "Skill_AttackProjectile",
            vec![(dot_min, 100.0), (dot_dur, 2.0)],
        );
        // A second source with a short 0.5s duration: its sustained share
        // saturates at 25%, while the long source saturates fully.
        let mut m = skill_with(
            mod_path,
            "Skill_Modifier",
            vec![(dot_min, 50.0), (dot_dur, 0.5)],
        );
        m.path = mod_path.to_string();
        let mut main = main;
        main.modifiers.push(mod_path.to_string());
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, m],
        }];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(main_path.to_string(), 1);
        build.skills.points.insert(mod_path.to_string(), 1);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(main_path), &target, &cfg);
        // 100/s (rate 1 x 2s = saturated) + 50/s x min(1, 1 x 0.5) = 25.
        assert!((res.dot_dps - 125.0).abs() < 0.5, "got {}", res.dot_dps);
    }

    /// A single bleeding DoT source: `min` damage per second over
    /// `duration` seconds, handed to `compute_dot` directly so the test
    /// controls the application rate. The vocab must have interned the
    /// bleeding DoT fields (including the duration modifier) BEFORE the
    /// evaluator was built, so `ev.refs` resolved them.
    fn dot_case(
        ev: &Evaluator<'_>,
        dot_min: u16,
        dot_dur: u16,
        per_second: f32,
        duration: f32,
        rate: f32,
        global_dur_mod_pct: f32,
    ) -> f32 {
        // The folded base carries only the global duration modifier.
        let dur_mod = ev.refs.dot_duration_mod[damage::BLEEDING as usize];
        assert_ne!(dur_mod, u16::MAX, "duration modifier must be interned");
        let mut base = vec![0.0f32; ev.vocab.len()];
        base[dur_mod as usize] = global_dur_mod_pct;
        let inputs = SkillInputs {
            level: 1,
            main_skill_stats: &[],
            stats: vec![],
            terms: [0.0; N_TYPES],
            bonus: [0.0; N_TYPES],
            skill_conversions: vec![],
            item_modifiers: vec![],
            leech_sources: vec![],
            dot_sources: vec![(
                "skills/dot.dbr".to_string(),
                vec![(dot_min, per_second), (dot_dur, duration)],
            )],
            itemmod_flat_min: [0.0; N_TYPES],
            itemmod_flat_max: [0.0; N_TYPES],
            itemmod_flat_single: [0.0; N_TYPES],
            mod_flat_min: [0.0; N_TYPES],
            mod_flat_max: [0.0; N_TYPES],
            mod_flat_single: [0.0; N_TYPES],
            flat_min: [0.0; N_TYPES],
            flat_max: [0.0; N_TYPES],
            flat_single: [0.0; N_TYPES],
        };
        let rr = RrTerms {
            stack: [0.0; N_TYPES],
            reduced: [0.0; N_TYPES],
            flat: [0.0; N_TYPES],
        };
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        ev.compute_dot(&base, &inputs, rate, &target, &rr)[damage::BLEEDING as usize]
    }

    #[test]
    fn dot_refresh_reset_saturates_at_the_full_per_second_window() {
        // Applications every 1/rate s each reset the window to its full
        // duration: once rate x duration >= 1 the window never expires and
        // a longer duration adds nothing (refresh, not stacking).
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        // Interned before the evaluator so ev.refs resolves it.
        vocab.intern("offensiveSlowBleedingDurationModifier");
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let short = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, 1.0, 0.0);
        let long = dot_case(&ev, dot_min, dot_dur, 100.0, 5.0, 1.0, 0.0);
        assert!(
            (short - 100.0).abs() < 1e-4 && (long - 100.0).abs() < 1e-4,
            "both windows are permanently refreshed at rate 1: {short}, {long}"
        );
    }

    #[test]
    fn dot_saturation_scales_by_the_active_fraction_below_full_coverage() {
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        // Interned before the evaluator so ev.refs resolves it.
        vocab.intern("offensiveSlowBleedingDurationModifier");
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);

        // rate 0.25 x 2s window = half active -> exactly half the
        // per-second damage.
        let half = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, 0.25, 0.0);
        assert!((half - 50.0).abs() < 1e-4, "got {half}");

        // +100% duration modifier doubles the window to full coverage.
        let doubled = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, 0.25, 100.0);
        assert!((doubled - 100.0).abs() < 1e-4, "got {doubled}");
    }

    #[test]
    fn dot_concurrency_is_capped_at_one_refresh_window_per_source() {
        // The refresh rule is the only instance cap: no application rate,
        // however high, may push a source past its own per-second value.
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        // Interned before the evaluator so ev.refs resolves it.
        vocab.intern("offensiveSlowBleedingDurationModifier");
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);

        for rate in [1.0f32, 3.0, 10.0, 1000.0] {
            let dps = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, rate, 0.0);
            assert!(
                (dps - 100.0).abs() < 1e-4,
                "rate {rate} produced {dps}: instances must never stack"
            );
        }
    }

    #[test]
    fn same_family_dot_sources_stack_independently_without_a_shared_cap() {
        // Two sources of the SAME damage type each hold their own refresh
        // window: the total is the sum of the two independently saturated
        // contributions, with no cross-source concurrency cap applied.
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        // Interned before the evaluator so ev.refs resolves it.
        vocab.intern("offensiveSlowBleedingDurationModifier");
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let rr = RrTerms {
            stack: [0.0; N_TYPES],
            reduced: [0.0; N_TYPES],
            flat: [0.0; N_TYPES],
        };
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let base = vec![0.0f32; vocab.len()];
        let inputs = SkillInputs {
            level: 1,
            main_skill_stats: &[],
            stats: vec![],
            terms: [0.0; N_TYPES],
            bonus: [0.0; N_TYPES],
            skill_conversions: vec![],
            item_modifiers: vec![],
            leech_sources: vec![],
            dot_sources: vec![
                (
                    "skills/dot_a.dbr".to_string(),
                    vec![(dot_min, 100.0), (dot_dur, 2.0)],
                ),
                (
                    "skills/dot_b.dbr".to_string(),
                    vec![(dot_min, 50.0), (dot_dur, 0.5)],
                ),
            ],
            itemmod_flat_min: [0.0; N_TYPES],
            itemmod_flat_max: [0.0; N_TYPES],
            itemmod_flat_single: [0.0; N_TYPES],
            mod_flat_min: [0.0; N_TYPES],
            mod_flat_max: [0.0; N_TYPES],
            mod_flat_single: [0.0; N_TYPES],
            flat_min: [0.0; N_TYPES],
            flat_max: [0.0; N_TYPES],
            flat_single: [0.0; N_TYPES],
        };

        let total = ev.compute_dot(&base, &inputs, 1.0, &target, &rr)[damage::BLEEDING as usize];
        // Source A saturates fully (100) while source B sits at 50% of its
        // window (25): independent windows, summed.
        assert!((total - 125.0).abs() < 1e-4, "got {total}");
    }

    #[test]
    fn dot_duration_modifier_of_minus_100_percent_or_worse_closes_the_window() {
        let mut vocab = StatVocab::new();
        let dot_min = vocab.intern("offensiveSlowBleedingMin");
        let dot_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        // Interned before the evaluator so ev.refs resolves it.
        vocab.intern("offensiveSlowBleedingDurationModifier");
        let sets = HashMap::new();
        let trees = [tree0()];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let closed = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, 10.0, -100.0);
        assert!(
            (closed - 0.0).abs() < 1e-4,
            "closed window must deal 0: {closed}"
        );
        let clamped = dot_case(&ev, dot_min, dot_dur, 100.0, 2.0, 10.0, -250.0);
        assert!(
            (clamped - 0.0).abs() < 1e-4 && clamped >= 0.0,
            "a beyond--100% modifier clamps to a closed window, never negative: {clamped}"
        );
    }

    #[test]
    fn flat_elemental_splits_into_three_types() {
        let mut vocab = StatVocab::new();
        let ele_min = vocab.intern("offensiveElementalMin");
        let sets = HashMap::new();
        let path = "skills/ele_main.dbr";
        let main = skill_with(path, "Skill_AttackProjectile", vec![(ele_min, 300.0)]);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(path), &target, &cfg);
        // Official rule: flat elemental is dealt as 1/3 fire + 1/3 cold +
        // 1/3 lightning.
        for t in [damage::FIRE, damage::COLD, damage::LIGHTNING] {
            assert!((res.per_hit[t as usize] - 100.0).abs() < 1e-3);
        }
        assert_eq!(res.per_hit[damage::PHYS as usize], 0.0);
    }

    #[test]
    fn channeled_skills_tick_and_drain_per_second() {
        let mut vocab = StatVocab::new();
        let tick = vocab.intern("duration");
        let mana = vocab.intern("skillManaCost");
        let aether_min = vocab.intern("offensiveAetherMin");
        let sets = HashMap::new();
        let path = "skills/beam.dbr";
        let main = skill_with(
            path,
            "Skill_AttackSpellBeam",
            vec![(tick, 0.25), (mana, 40.0), (aether_min, 100.0)],
        );
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(path), &target, &cfg);
        assert!(
            (res.ticks_per_sec - 4.0).abs() < 1e-4,
            "got {}",
            res.ticks_per_sec
        );
        assert!((res.rate - 4.0).abs() < 1e-4);
        // 4 ticks/s x 100 per tick, scaled by the outgoing crit multiplier
        // (OA vs the zero-DA target).
        let crit = damage::crit_mult(res.sheet.oa, 0.0, res.sheet.crit_damage_pct);
        assert!((res.dps - 400.0 * crit).abs() < 1e-2, "got {}", res.dps);
        // Energy drains per second; a tick costs cost x tick.
        assert!((res.energy_cost_per_sec - 40.0).abs() < 1e-3);
        assert!((res.energy_cost_per_use - 10.0).abs() < 1e-3);
    }

    #[test]
    fn cast_time_limited_spam_rate_uses_the_animation() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let sets = HashMap::new();
        let path = "skills/spam.dbr";
        let mut main = skill_with(path, "Skill_AttackProjectile", vec![(fire_min, 100.0)]);
        main.cast_time_seconds = 0.5;
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(path), &target, &cfg);
        // 100% cast speed: 1 cast per 0.5s animation.
        assert!((res.rate - 2.0).abs() < 1e-4, "got {}", res.rate);
        let crit = damage::crit_mult(res.sheet.oa, 0.0, res.sheet.crit_damage_pct);
        assert!((res.dps - 200.0 * crit).abs() < 1e-2);
    }

    #[test]
    fn charged_finale_hits_every_third_attack() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let weapon_damage = vocab.intern("weaponDamagePct");
        let wps_chance = vocab.intern("skillChanceWeight");
        let physical = vocab.intern("offensivePhysicalMin");
        let sets = HashMap::new();
        let path = "records/skills/playerclass01/cadence1.dbr";
        let fighting_form = "records/skills/playerclass01/cadence2.dbr";
        let momentum = "records/skills/playerclass01/cadence3.dbr";
        let wps = "records/skills/playerclass01/wpattack_test.dbr";
        let mut main = skill_with(
            path,
            "Skill_WeaponPool_ChargedFinale",
            vec![(fire_min, 270.0), (weapon_damage, 250.0)],
        );
        main.charge_level = 2;
        main.modifiers.push(fighting_form.into());
        let mut buff = skill_with(
            momentum,
            "SkillSecondary_BuffSelfDuration",
            vec![(physical, 40.0)],
        );
        buff.duration_seconds = 5.0;
        let trees = [ClassTree {
            id: 1,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![
                main,
                skill_with(fighting_form, "Skill_Modifier", vec![(fire_min, 30.0)]),
                buff,
                skill_with(
                    wps,
                    "Skill_WPAttack",
                    vec![
                        (fire_min, 120.0),
                        (wps_chance, 25.0),
                        (weapon_damage, 100.0),
                    ],
                ),
            ],
        }];
        let mut items = empty_items();
        let weapon_path = "records/items/cadence_test_sword.dbr";
        let mut weapon = item(weapon_path, Slot::MainHand, Vec::new());
        weapon.stats = vec![(physical, 20.0)];
        weapon.attack_speed_tag = Some("tagAttackSpeedAverage".into());
        items.items.push(weapon);
        items.by_path.insert(weapon_path.into(), 0);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.classes = [1, 0];
        build.gear.items.insert(Slot::MainHand, weapon_path.into());
        for skill in [path, fighting_form, momentum, wps] {
            build.skills.points.insert(skill.into(), 1);
        }
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(path), &target, &cfg);
        // 300 fire every finale, 120 fire on a quarter of the other swings.
        assert!((res.per_hit[damage::FIRE as usize] - 120.0).abs() < 1e-3);
        assert!(res.per_hit[damage::PHYS as usize] > 0.0);
        assert!(res.dps > 0.0);
        let confidence = crate::confidence::ConfidenceReport::new(
            crate::confidence::build_confidence_components(&ev, &build, Some(path), &res),
        );
        assert_eq!(
            confidence.absolute(),
            crate::confidence::Confidence::Approximate
        );
        let ledger = crate::ledger::build_ledger(&ev, &build, path, &target, &[], true, &cfg)
            .expect("Cadence ledger reconciles with evaluation");
        assert!((ledger.dps - res.dps).abs() < 1e-3);

        let (base, min_only, _) = fold_build_base(&ev, &build, &cfg);
        let prepared = ev.prepare_gear_bonuses(&build);
        let rows = ev.compute_attack_mix_prepared(
            &prepared,
            &base,
            &min_only,
            &ev.trees[0].skills[0],
            &[],
            &[],
            1,
        );
        assert_eq!(rows.len(), 3);
        assert!((rows[0].weight - 1.0 / 6.0).abs() < 1e-4);
        assert!((rows[1].weight - 1.0 / 2.0).abs() < 1e-4);
        assert!((rows[2].weight - 1.0 / 3.0).abs() < 1e-4);
        // The global flat bonus is 40 in both rows. A 20-damage weapon
        // contributes 20 on a normal strike and 50 on the 250% finale.
        assert!((rows[1].hit[damage::PHYS as usize] - 60.0).abs() < 1e-3);
        assert!((rows[2].hit[damage::PHYS as usize] - 90.0).abs() < 1e-3);
    }

    #[test]
    fn pet_bonus_stats_never_leak_into_player_and_vice_versa() {
        let mut vocab = StatVocab::new();
        let fire_pct = vocab.intern("offensiveFireModifier");
        let fire_min = vocab.intern("offensiveFireMin");
        let phys_min = vocab.intern("offensivePhysicalMin");
        let sets = HashMap::new();
        // Player skill dealing 100 fire.
        let player_path = "skills/pet_player.dbr";
        let player = skill_with(
            player_path,
            "Skill_AttackProjectile",
            vec![(fire_min, 100.0)],
        );
        // A pet-scaling pet: attack 1,000 physical, innate 0.
        let mut pet_attack = skill_with(
            "skills/pet_attack.dbr",
            "Skill_AttackWeapon",
            vec![(phys_min, 1_000.0)],
        );
        pet_attack.max_level = 1;
        pet_attack.ultimate = 1;
        let mut summon = skill_with("skills/pet_summon.dbr", "Skill_SpawnPet", vec![]);
        summon.max_level = 1;
        summon.ultimate = 1;
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(pet_attack),
            innate: None,
            attack_speed_tag: None,
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: None,
        });
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![player, summon],
        }];
        // Player gear: +100% fire (no pet bonus).
        let mut player_gear = item("player-gear", Slot::Head, vec![]);
        player_gear.stats = vec![(fire_pct, 100.0)];
        // Pet gear: a pet bonus record granting +100% fire to pets only
        // (the item itself grants the player nothing).
        let mut pet_gear = item("pet-gear", Slot::Amulet, vec![]);
        pet_gear.stats = Vec::new();
        pet_gear.pet_bonus = vec![(fire_pct, 100.0)];
        let mut items = empty_items();
        items.items.push(player_gear);
        items.by_path.insert("player-gear".to_string(), 0);
        items.items.push(pet_gear);
        items.by_path.insert("pet-gear".to_string(), 1);
        let ev = evaluator(&trees, &vocab, &sets, &items);

        let mut build = Build::default();
        build.skills.points.insert(player_path.to_string(), 1);
        build
            .skills
            .points
            .insert("skills/pet_summon.dbr".to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "player-gear".to_string());
        build
            .gear
            .items
            .insert(Slot::Amulet, "pet-gear".to_string());
        let mut target = TargetProfile::default();
        target.resists[damage::PHYS as usize] = 50.0;
        target.armor = 400.0;
        target.absorption = 100.0;
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some(player_path), &target, &cfg);

        // The player's fire damage doubles from the player-side % bonus
        // only; the pet bonus must NOT leak into the player's fire damage.
        let player_fire = res.per_hit[damage::FIRE as usize];
        assert!(
            (player_fire - 200.0).abs() < 1e-3,
            "player fire got {player_fire}"
        );

        // The pet takes its +100% fire from the pet bonus only. Its 1,000
        // physical hit becomes 500 after resistance, then armor absorbs 400.
        assert_eq!(res.pets.len(), 1);
        let pet = &res.pets[0];
        assert!(
            (pet.hit[damage::PHYS as usize] - 100.0).abs() < 1e-3,
            "pet phys got {}",
            pet.hit[damage::PHYS as usize]
        );
        assert_eq!(pet.hit[damage::FIRE as usize], 0.0);
        assert_eq!(pet.pet_bonus_sources, 1);
        // The search-visible total ( pet-gap fix) folds the pet term
        // exactly once in static mode: dps_total = main-skill dps + pets.
        let pet_sum: f32 = res.pets.iter().map(|p| p.dps).sum();
        assert!(pet_sum > 0.0, "the pet must contribute DPS");
        assert!(
            (res.dps_total() - (res.dps + pet_sum)).abs() < 1e-3,
            "dps_total {} must equal dps {} + pets {}",
            res.dps_total(),
            res.dps,
            pet_sum
        );
        assert!(res.dps_total() > res.dps, "pets must add to the total");
        assert!(res.leech.terms.iter().any(|term| {
            term.damage_kind == LeechDamageKind::Pet
                && term.application == LeechApplication::Ineligible
                && term.health_per_second == 0.0
        }));
        // The player's sheet must not carry the pet bonus (no % fire on the
        // sheet from the pet record).
        let fire_pct_base = {
            let (base, _, _) = fold_build_base(&ev, &build, &cfg);
            base[fire_pct as usize]
        };
        assert!(
            (fire_pct_base - 100.0).abs() < 1e-3,
            "sheet fire pct got {fire_pct_base}"
        );
    }

    #[test]
    fn pet_innate_attack_and_bonus_match_hand_computed_damage() {
        // Synthetic fixture arithmetic: mean physical hit is
        // ((176 + 223) / 2) * (1 + 1.80 + 0.32) = 622.44; bleed is
        // 123 * 3.12 = 383.76/s; DPS is 622.44 * 1.5 + 383.76 = 1317.42.
        // These hand-derived values reject a path that omits innate growth
        // from the pet-side bonus multiplier.
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let bleed = vocab.intern("offensiveSlowBleedingMin");
        let bleed_dur = vocab.intern("offensiveSlowBleedingDurationMin");
        let retal = vocab.intern("retaliationPhysicalMin");
        let total_dmg = vocab.intern("offensiveTotalDamageModifier");
        let mut attack = skill_with(
            "skills/thorned_claws.dbr",
            "Skill_Passive",
            vec![
                (phys_min, 176.0),
                (phys_max, 223.0),
                (bleed, 123.0),
                (bleed_dur, 3.0),
                (retal, 445.0),
            ],
        );
        attack.max_level = 16;
        attack.ultimate = 26;
        let mut innate = skill_with(
            "skills/pet_innate_growth.dbr",
            "Skill_Passive",
            vec![(total_dmg, 180.0)],
        );
        innate.max_level = 16;
        innate.ultimate = 26;
        let mut summon = skill_with(
            "skills/summon_briarthorn.dbr",
            "Skill_TargetedSpawnPet",
            Vec::new(),
        );
        summon.max_level = 16;
        summon.ultimate = 26;
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: Some(Box::new(innate)),
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: None,
        });
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![summon],
        }];
        let mut ring = item("gear/ring.dbr", Slot::Ring1, Vec::new());
        ring.pet_bonus = vec![(total_dmg, 32.0)];
        let mut items = empty_items();
        items.items.push(ring);
        items.by_path.insert("gear/ring.dbr".to_string(), 0);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/summon_briarthorn.dbr".to_string(), 16);
        build
            .gear
            .items
            .insert(Slot::Ring1, "gear/ring.dbr".to_string());
        let target = TargetProfile::default();
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some("skills/summon_briarthorn.dbr"), &target, &cfg);
        assert_eq!(res.pets.len(), 1);
        let pet = &res.pets[0];
        assert_eq!(pet.level, 16);
        assert!((pet.rate - 1.5).abs() < 1e-4, "rate {}", pet.rate);
        assert!(
            (pet.hit[damage::PHYS as usize] - 622.44).abs() < 1e-2,
            "phys hit {}",
            pet.hit[damage::PHYS as usize]
        );
        assert!(
            (pet.dot[damage::BLEEDING as usize] - 383.76).abs() < 1e-2,
            "bleed dot {}",
            pet.dot[damage::BLEEDING as usize]
        );
        assert!((pet.dps - 1317.42).abs() < 1e-2, "pet dps {}", pet.dps);
        assert_eq!(pet.pet_bonus_sources, 1);
    }

    #[test]
    fn class_pet_bonus_rank_and_oa_percent_share_the_pet_pool_only() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let total_damage = vocab.intern("offensiveTotalDamageModifier");
        let oa_pct = vocab.intern("characterOffensiveAbilityModifier");
        let source_path = "skills/master_of_death.dbr";
        let bonus_path = "skills/master_of_death_petbonus.dbr";
        let summon_path = "skills/summon.dbr";

        let mut attack = skill_with(
            "skills/pet_attack.dbr",
            "Skill_AttackProjectile",
            vec![(fire_min, 100.0)],
        );
        attack.max_level = 1;
        attack.ultimate = 1;
        let mut summon = skill_with(summon_path, "Skill_SpawnPet", vec![]);
        summon.max_level = 1;
        summon.ultimate = 1;
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: None,
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: Some((0.0, 1_000.0)),
        });
        let mut source = skill_with(source_path, "Skill_BuffSelfToggled", vec![]);
        source.max_level = 12;
        source.ultimate = 12;
        // The toggled source's own +12% player OA remains in the normal
        // player fold; its linked +12% pet OA is represented separately.
        source.level_stats = vec![vec![(oa_pct, 12.0)]; 12];
        source
            .links
            .push(("petBonusName".into(), bonus_path.into()));
        let mut levels = vec![vec![]; 12];
        levels[11] = vec![(oa_pct, 12.0), (total_damage, 85.0)];
        source.pet_bonuses.push(gd_model::skills::PetBonus {
            path: bonus_path.to_string(),
            level_stats: levels,
        });
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![summon, source],
            },
            ClassTree {
                id: 1,
                name: "Support".to_string(),
                mastery: empty_skill(),
                skills: vec![],
            },
        ];

        let mut ring = item("gear/ring.dbr", Slot::Ring1, vec![]);
        ring.pet_bonus = vec![(oa_pct, 5.0)];
        let mut items = empty_items();
        items.items.push(ring);
        items.by_path.insert("gear/ring.dbr".to_string(), 0);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Default::default()
        };
        build.skills.points.insert(summon_path.into(), 1);
        build.skills.points.insert(source_path.into(), 12);
        build.gear.items.insert(Slot::Ring1, "gear/ring.dbr".into());
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 1]);
        let target = TargetProfile::from_resists(&[0.0; N_TYPES]);

        let combined = ev.evaluate_target(&build, Some(summon_path), &target, &cfg);
        let pet = &combined.pets[0];
        assert_eq!(pet.oa, 1_170.0); // 1000 * (1 + (5 + 12) / 100)
        assert_eq!(pet.class_bonus_applications.len(), 1);
        let application = &pet.class_bonus_applications[0];
        assert_eq!(application.skill_path, source_path);
        assert_eq!(application.bonus_path, bonus_path);
        assert_eq!(application.rank, 12);
        assert_eq!(
            application.stats,
            vec![(oa_pct, 12.0), (total_damage, 85.0)]
        );
        assert!((pet.hit[damage::FIRE as usize] - 185.0 * pet.crit).abs() < 1e-3);

        // The gear-only percentage pool gives 1050 OA; class rank 12 adds
        // twelve percentage points to that same pool, not twelve flat OA.
        let mut gear_only = build.clone();
        gear_only.skills.points.insert(source_path.into(), 0);
        let gear_result = ev.evaluate_target(&gear_only, Some(summon_path), &target, &cfg);
        assert_eq!(gear_result.pets[0].oa, 1_050.0);
        assert!(gear_result.pets[0].class_bonus_applications.is_empty());

        // The linked +85% damage and +12% pet OA remain out of the player's
        // pool; the source skill's own +12% player OA is still folded there.
        let (player_base, _, _) = fold_build_base(&ev, &build, &cfg);
        assert_eq!(player_base[total_damage as usize], 0.0);
        assert_eq!(player_base[oa_pct as usize], 12.0);
    }

    #[test]
    fn pet_attack_speed_modifiers_scale_the_pet_rate() {
        // Gear pet bonuses carry `characterAttackSpeedModifier` (83 of 903
        // pet-bonus records); the pet rate must consume them like the
        // player sheet does, under the same cap.
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let atk_speed = vocab.intern("characterAttackSpeedModifier");
        let mut attack = skill_with(
            "skills/pet_attack.dbr",
            "Skill_Passive",
            vec![(phys_min, 100.0), (phys_max, 100.0)],
        );
        attack.max_level = 1;
        attack.ultimate = 1;
        let mut summon = skill_with("skills/summon.dbr", "Skill_SpawnPet", Vec::new());
        summon.max_level = 1;
        summon.ultimate = 1;
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: None,
        });
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![summon],
        }];
        let mut ring = item("gear/ring.dbr", Slot::Ring1, Vec::new());
        ring.pet_bonus = vec![(atk_speed, 50.0)];
        let mut items = empty_items();
        items.items.push(ring);
        items.by_path.insert("gear/ring.dbr".to_string(), 0);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/summon.dbr".to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Ring1, "gear/ring.dbr".to_string());
        let target = TargetProfile::default();
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some("skills/summon.dbr"), &target, &cfg);
        assert_eq!(res.pets.len(), 1);
        let pet = &res.pets[0];
        // 100 + 50 pet-side % attack speed -> 1.5 APS x 1.5.
        assert!((pet.rate - 2.25).abs() < 1e-4, "rate {}", pet.rate);
        assert!(
            (pet.attack_speed_pct - 150.0).abs() < 1e-3,
            "pct {}",
            pet.attack_speed_pct
        );

        // The 200% engine cap bounds the percentage like the player sheet.
        let mut ring = item("gear/ring.dbr", Slot::Ring1, Vec::new());
        ring.pet_bonus = vec![(atk_speed, 500.0)];
        let mut items = empty_items();
        items.items.push(ring);
        items.by_path.insert("gear/ring.dbr".to_string(), 0);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let res = ev.evaluate_target(&build, Some("skills/summon.dbr"), &target, &cfg);
        assert!(
            (res.pets[0].attack_speed_pct - 200.0).abs() < 1e-3,
            "capped pct {}",
            res.pets[0].attack_speed_pct
        );
    }

    #[test]
    fn pet_crit_uses_bio_oa_and_matches_a_hand_calculated_tier() {
        // At equal 1500 OA and DA, PTH is 90. With +100% crit damage,
        // expected damage is (89*1 + 1*2.1)/100 = 0.911. This fixed point
        // checks pet wiring without calling the production crit helper for
        // its expected value.
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let crit_dmg = vocab.intern("offensiveCritDamageModifier");
        let mut attack = skill_with(
            "skills/pet_attack.dbr",
            "Skill_Passive",
            vec![(phys_min, 100.0), (phys_max, 100.0)],
        );
        attack.max_level = 16;
        attack.ultimate = 26;
        let mut summon = skill_with("skills/summon.dbr", "Skill_TargetedSpawnPet", Vec::new());
        summon.max_level = 16;
        summon.ultimate = 26;
        // Synthetic bio growth reaches exactly 1500 OA at level 16.
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: None,
            base_oa: Some((90.625, 50.0)),
        });
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![summon],
        }];
        let mut ring = item("gear/ring.dbr", Slot::Ring1, Vec::new());
        ring.pet_bonus = vec![(crit_dmg, 100.0)];
        let mut items = empty_items();
        items.items.push(ring);
        items.by_path.insert("gear/ring.dbr".to_string(), 0);
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/summon.dbr".to_string(), 16);
        build
            .gear
            .items
            .insert(Slot::Ring1, "gear/ring.dbr".to_string());
        let target = TargetProfile {
            da: 1500.0,
            ..TargetProfile::default()
        };
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let res = ev.evaluate_target(&build, Some("skills/summon.dbr"), &target, &cfg);
        assert_eq!(res.pets.len(), 1);
        let pet = &res.pets[0];
        let oa = 90.625 * 16.0 + 50.0;
        assert!((pet.oa - oa).abs() < 1e-3, "oa {}", pet.oa);
        let expected_crit = 0.911;
        assert!((pet.crit - expected_crit).abs() < 1e-5, "crit {}", pet.crit);
        assert!((pet.dps - 100.0 * pet.rate * expected_crit).abs() < 1e-2);
    }

    #[test]
    fn temporary_pet_uptime_derives_from_ttl_and_cadence() {
        // spawnObjectsTimeToLive authors the lifespan (manticore: TTL 20 s
        // on a 45 s cooldown; stormtotem: TTL 14 s on a ~4.5 s cooldown).
        // Permanent summons stay uptime-1.0 by data, not assumption.
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let cooldown = vocab.intern("skillCooldownTime");
        let mut attack = skill_with(
            "skills/pet_attack.dbr",
            "Skill_Passive",
            vec![(phys_min, 100.0), (phys_max, 100.0)],
        );
        attack.max_level = 1;
        attack.ultimate = 1;
        let mut summon = skill_with(
            "skills/summon_manticore.dbr",
            "Skill_TargetedSpawnPet",
            vec![(cooldown, 45.0)],
        );
        summon.max_level = 1;
        summon.ultimate = 1;
        summon.cast_time_seconds = 0.0;
        summon.pet_spawn = Some(gd_model::skills::PetSpawn {
            modifier_nodes: Vec::new(),
            attack: Box::new(attack),
            innate: None,
            attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
            pet_type: "Pet".to_string(),
            ttl_seconds: Some(20.0),
            base_oa: None,
        });
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![summon],
        }];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .skills
            .points
            .insert("skills/summon_manticore.dbr".to_string(), 1);
        let target = TargetProfile::default();
        let rr = RrTerms {
            stack: [0.0; N_TYPES],
            reduced: [0.0; N_TYPES],
            flat: [0.0; N_TYPES],
        };
        // Static default cadence: max(cooldown, cast time) = 45 s.
        let pets = ev.pet_dps(&build, &target, &rr);
        assert_eq!(pets.len(), 1);
        assert!((pets[0].uptime - 20.0 / 45.0).abs() < 1e-4);
        assert_eq!(
            pets[0].uptime_source,
            gd_model::skills::UptimeSource::StaticCadence
        );
        // The rotation ledger's achieved cadence replaces the default:
        // recasting every 10 s covers the whole 20 s lifespan.
        let mut cadence = HashMap::new();
        cadence.insert("skills/summon_manticore.dbr".to_string(), 0.1_f64);
        let pets = ev.pet_dps_with_cadence(&build, &target, &rr, &cadence);
        assert!((pets[0].uptime - 1.0).abs() < 1e-4);
        assert_eq!(
            pets[0].uptime_source,
            gd_model::skills::UptimeSource::RotationLedger
        );
        // A slower stream than the lifespan scales the uptime linearly:
        // one cast per 40 s keeps the pet alive half of each interval.
        let mut cadence = HashMap::new();
        cadence.insert("skills/summon_manticore.dbr".to_string(), 1.0 / 40.0);
        let pets = ev.pet_dps_with_cadence(&build, &target, &rr, &cadence);
        assert!((pets[0].uptime - 20.0 / 40.0).abs() < 1e-4);
    }

    #[test]
    fn tree_pet_modifier_nodes_scale_their_pet() {
        // an allocated SkillSecondary_PetModifier node whose
        // resolved pet-side skill belongs to this pet folds its arrays into
        // the pet pool; a node targeting the modeled attack record itself
        // is skipped (that pool already evaluates as the attack).
        let mut vocab = StatVocab::new();
        let phys_min = vocab.intern("offensivePhysicalMin");
        let phys_max = vocab.intern("offensivePhysicalMax");
        let total_dmg = vocab.intern("offensiveTotalDamageModifier");
        let sets = HashMap::new();

        let mk_tree = |node_target: &str| {
            let mut attack = empty_skill();
            attack.path = "skills/petskill_claws.dbr".to_string();
            attack.type_name = "Skill_Passive".to_string();
            attack.max_level = 12;
            attack.ultimate = 22;
            attack.level_stats = vec![vec![(phys_min, 100.0), (phys_max, 200.0)]];
            let mut node = empty_skill();
            node.path = "skills/hound_mod.dbr".to_string();
            node.type_name = "SkillSecondary_PetModifier".to_string();
            node.max_level = 12;
            node.ultimate = 22;
            node.links = vec![("petSkillName".to_string(), node_target.to_string())];
            node.level_stats = vec![vec![(total_dmg, 50.0)]];
            let mut summon = empty_skill();
            summon.path = "skills/summon_hound.dbr".to_string();
            summon.type_name = "Skill_SpawnPet".to_string();
            summon.max_level = 12;
            summon.ultimate = 22;
            summon.pet_spawn = Some(gd_model::skills::PetSpawn {
                modifier_nodes: vec!["skills/hound_mod.dbr".to_string()],
                attack: Box::new(attack),
                innate: None,
                attack_speed_tag: Some("CharacterAttackSpeedAverage".to_string()),
                pet_type: "Pet".to_string(),
                ttl_seconds: None,
                base_oa: None,
            });
            ClassTree {
                id: 0,
                name: "T".to_string(),
                mastery: empty_skill(),
                skills: vec![summon, node],
            }
        };

        let run = |tree: &ClassTree, mod_points: u8| {
            let trees = [ClassTree {
                id: tree.id,
                name: tree.name.clone(),
                mastery: empty_skill(),
                skills: tree.skills.clone(),
            }];
            let items = empty_items();
            let ev = evaluator(&trees, &vocab, &sets, &items);
            let mut build = Build::default();
            build
                .skills
                .points
                .insert("skills/summon_hound.dbr".to_string(), 1);
            if mod_points > 0 {
                build
                    .skills
                    .points
                    .insert("skills/hound_mod.dbr".to_string(), mod_points);
            }
            let target = TargetProfile::default();
            let rr = RrTerms {
                stack: [0.0; N_TYPES],
                reduced: [0.0; N_TYPES],
                flat: [0.0; N_TYPES],
            };
            ev.pet_dps(&build, &target, &rr)
        };
        let tree = mk_tree("skills/petskill_fireclaw.dbr");
        let without = run(&tree, 0);
        let with = run(&tree, 1);
        assert_eq!(without.len(), 1);
        assert!(
            with[0].dps > without[0].dps,
            "the allocated node must scale the pet: {} vs {}",
            with[0].dps,
            without[0].dps
        );
        assert!(with[0].pet_bonus_sources > without[0].pet_bonus_sources);
        // A node resolving to the modeled attack record contributes nothing
        // extra (its arrays already ARE the attack pool).
        let attack_node = mk_tree("skills/petskill_claws.dbr");
        let same = run(&attack_node, 1);
        assert_eq!(same[0].dps, without[0].dps);
    }

    #[test]
    fn both_werewolf_attacks_resolve_at_the_allocated_form_rank() {
        let mut vocab = StatVocab::new();
        let pierce = vocab.intern("offensivePierceMin");
        let path = "records/skills/playerclass10/werewolf1.dbr";
        let claws = "records/skills/playerclass10/werewolf1_skill01_claws.dbr";
        let charge = "records/skills/playerclass10/werewolf1_skill02_charge.dbr";
        let mut form = skill_with(path, "Skill_Shapeshift", vec![]);
        form.ultimate = 3;
        form.granted_attack = Some(claws.into());
        form.links = [claws, charge]
            .map(|path| ("grantedSkills".into(), path.into()))
            .to_vec();
        let trees = [ClassTree {
            id: 10,
            name: "Test".into(),
            mastery: empty_skill(),
            skills: vec![
                form,
                skill_with(claws, "Skill_WeaponPool_BasicAttack", vec![(pierce, 10.0)]),
                skill_with(charge, "Skill_AttackPathCharge", vec![(pierce, 10.0)]),
            ],
        }];
        let items = empty_items();
        let sets = HashMap::new();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.classes = [10, 0];
        for attack in [claws, charge] {
            assert!(
                ev.main_action_role(Some(&build), build.classes, attack, false)
                    .is_err()
            );
        }
        build.skills.points.insert(path.into(), 3);
        for attack in [claws, charge] {
            assert!(
                ev.main_action_role(Some(&build), build.classes, attack, false)
                    .is_ok()
            );
            assert_eq!(ev.effective_skill_level(&build, attack), Some(3));
        }
    }

    #[test]
    fn form_stats_fold_into_the_sheet_exactly() {
        let mut vocab = StatVocab::new();
        let life = vocab.intern("characterLife");
        let sets = HashMap::new();
        let path = "skills/form.dbr";
        let mut form = skill_with(path, "Skill_Shapeshift", vec![(life, 500.0)]);
        form.granted_attack = Some("skills/form_claw.dbr".to_string());
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![form],
        }];
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        let cfg = CharConfig::from_allocations(100, [0; 3], [0, 0]);
        let (base_off, _, _) = fold_build_base(&ev, &build, &cfg);
        let mut base_on = base_off.clone();
        let level = ev.fold_form_stats(&mut base_on, &build).unwrap();
        assert_eq!(level, 1);
        assert!((base_on[life as usize] - base_off[life as usize] - 500.0).abs() < 1e-3);
        assert_eq!(ev.form_uptime(&build), 1.0);
    }

    fn leech_fixture(
        weapon_damage_pct: f32,
        direct: f32,
        dot: f32,
        local_adcth: f32,
        global_adcth: f32,
        target_resist: f32,
    ) -> MainSkillDps {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let fire_max = vocab.intern("offensiveFireMax");
        let wd = vocab.intern("weaponDamagePct");
        let leech = vocab.intern("offensiveLifeLeechMin");
        let dot_min = vocab.intern("offensiveSlowFireMin");
        let dot_max = vocab.intern("offensiveSlowFireMax");
        let dot_duration = vocab.intern("offensiveSlowFireDurationMin");
        let mut stats = Vec::new();
        if direct > 0.0 {
            stats.extend([(fire_min, direct), (fire_max, direct)]);
        }
        if weapon_damage_pct > 0.0 {
            stats.push((wd, weapon_damage_pct));
        }
        if local_adcth > 0.0 {
            stats.push((leech, local_adcth));
        }
        if dot > 0.0 {
            stats.extend([(dot_min, dot), (dot_max, dot), (dot_duration, 1.0)]);
        }
        let path = "skills/leech.dbr";
        let skill = skill_with(path, "Skill_AttackProjectile", stats);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let sets = HashMap::new();
        let items = empty_items();
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.skills.points.insert(path.to_string(), 1);
        build.main_skill = Some(path.to_string());
        let mut base = vec![0.0; vocab.len()];
        base[leech as usize] = global_adcth;
        let mut target = TargetProfile::default();
        target.resists[damage::FIRE as usize] = target_resist;
        ev.main_skill_dps(
            &base,
            &[],
            &Sheet::default(),
            &build,
            &trees[0].skills[0],
            &[],
            DpsContext {
                target: &target,
                include_set_bonuses: true,
            },
        )
    }

    #[test]
    fn source_aware_leech_separates_dot_local_and_global_weapon_rules() {
        let pure_weapon = leech_fixture(100.0, 100.0, 0.0, 0.0, 10.0, 0.0);
        assert!((pure_weapon.leech.health_per_second - 0.10 * pure_weapon.dps).abs() < 1e-4);

        let above_cap = leech_fixture(250.0, 100.0, 0.0, 0.0, 10.0, 0.0);
        assert!((above_cap.leech.health_per_second - 0.10 * above_cap.dps).abs() < 1e-4);

        let half_weapon = leech_fixture(50.0, 100.0, 0.0, 0.0, 10.0, 0.0);
        assert!((half_weapon.leech.health_per_second - 0.05 * half_weapon.dps).abs() < 1e-4);

        let local_only = leech_fixture(0.0, 100.0, 0.0, 20.0, 10.0, 0.0);
        assert!((local_only.leech.health_per_second - 0.20 * local_only.dps).abs() < 1e-4);
        assert_eq!(
            local_only.leech.terms.len(),
            1,
            "0% WD excludes global ADCTH"
        );

        let dot_only = leech_fixture(0.0, 0.0, 1_000.0, 50.0, 50.0, 0.0);
        assert!(dot_only.dot_dps > 0.0);
        assert_eq!(dot_only.leech.health_per_second, 0.0);
        assert!(dot_only.leech.terms.iter().any(|term| {
            term.damage_kind == LeechDamageKind::DamageOverTime
                && term.application == LeechApplication::Ineligible
        }));
    }

    #[test]
    fn leech_uses_the_same_target_mitigated_damage_as_dps() {
        let result = leech_fixture(100.0, 1_000.0, 0.0, 0.0, 10.0, 50.0);
        assert!(result.dps > 0.0);
        assert!((result.leech.direct_damage_per_second - result.dps).abs() < 1e-4);
        assert!((result.leech.health_per_second - result.dps * 0.10).abs() < 1e-4);
    }

    #[test]
    fn chance_gated_global_leech_retains_its_source_pairing() {
        let mut vocab = StatVocab::new();
        let leech = vocab.intern("offensiveLifeLeechMin");
        let chance = vocab.intern("offensiveLifeLeechChance");
        let trees = [tree0()];
        let sets = HashMap::new();
        let mut items = empty_items();
        let mut head = item("head", Slot::Head, Vec::new());
        head.classification = Classification::Magical;
        items.by_path.insert(head.path.clone(), 0);
        items.items.push(head);
        let mut ascended = item("chance-leech", Slot::Head, Vec::new());
        ascended.stats = vec![(leech, 33.0), (chance, 5.0)];
        items.prefixes.push(ascended);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Head, "head".to_string());
        build
            .gear
            .ascended
            .insert(Slot::Head, "chance-leech".to_string());
        let mut base = vec![0.0; vocab.len()];
        ev.fold_gear(&mut base, &mut [], &build);
        assert!((ev.global_life_leech_pct(&base, &build) - 1.65).abs() < 1e-4);
    }

    #[test]
    fn static_item_proc_contributes_source_aware_leech() {
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let leech = vocab.intern("offensiveLifeLeechMin");
        let path = "skills/main.dbr";
        let main = skill_with(path, "Skill_AttackProjectile", vec![(fire, 100.0)]);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        let sets = HashMap::new();
        let mut items = empty_items();
        let mut helm = item("items/proc_helm.dbr", Slot::Head, Vec::new());
        helm.granted_skills.push(gd_model::items::ItemGrant {
            skill: "skills/item_proc.dbr".to_string(),
            level: gd_model::items::GrantLevel::Fixed(1),
            auto_controller: Some("controllers/cast_@enemyonattack_20%.dbr".to_string()),
        });
        items.by_path.insert(helm.path.clone(), 0);
        items.items.push(helm);
        items.grants.controllers.insert(
            "controllers/cast_@enemyonattack_20%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::OnAttack, 20.0),
        );
        let proc_skill = skill_with(
            "skills/item_proc.dbr",
            "Skill_AttackProjectile",
            vec![(fire, 50.0), (leech, 20.0)],
        );
        items
            .grants
            .skills
            .insert(proc_skill.path.clone(), proc_skill);
        items
            .grants
            .damage_flags
            .insert("skills/item_proc.dbr".to_string(), true);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            main_skill: Some(path.to_string()),
            ..Build::default()
        };
        build.skills.points.insert(path.to_string(), 1);
        build
            .gear
            .items
            .insert(Slot::Head, "items/proc_helm.dbr".to_string());
        let result = ev.evaluate_target(
            &build,
            Some(path),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert!(result.leech.terms.iter().all(|term| {
            term.damage_source != "skills/item_proc.dbr"
                || term.health_per_second == 0.0
                || term.damage_kind != LeechDamageKind::Unknown
        }));
        assert!(result.leech.terms.iter().any(|term| {
            term.damage_source == "skills/item_proc.dbr" && term.health_per_second > 0.0
        }));
        // The modeled on-attack stream is evaluated in static mode now, as
        // an explicit isolated-rate approximation.
        assert!(result.grants.iter().any(|g| {
            g.record == "skills/item_proc.dbr"
                && g.mechanic.contains("auto-cast proc")
                && matches!(
                    g.status,
                    gd_model::procs::GrantStatus::Approximate(ref note) if note.contains("static approximation")
                )
        }));
    }

    // --- cache identity (roll mode + imported rolls + semantics) ----

    /// The fixture: one jittered affix and one fixed Ascended bonus on a
    /// magical ring, so every roll mode folds a different rolled value while
    /// retaining the fixed layer.

    /// Charge semantics on installed data (skipped when the game is absent).
    /// Every skill has 1 base charge; authored `cooldownCharges` values add
    /// across the skill, tree modifiers, item modifiers, and dependency
    /// contributors at their own levels.
    #[test]
    fn charge_pool_authored_breakpoints_live_data() {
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
        let ulzuin = "records/skills/playerclass02/passive2.dbr";
        let aegis = "records/skills/playerclass09/aegis1.dbr";
        let reprisal = "records/skills/playerclass09/aegis3.dbr";
        let cfg = CharConfig::from_allocations(100, [0; 3], [50, 50]);
        let target = TargetProfile::default();

        // A +1-charge item skill modifier adds to the base 1 (engine rule:
        // "modifiers that give +X charges"). The data's authored Grenado
        // grant value (gun2h_b203_grenado) is used via a synthetic item;
        // the item db is mutated before the evaluator borrows it.
        let charge_helm_path = "p0a-charge-helm";
        {
            let helm = Item {
                id: 0,
                path: charge_helm_path.to_string(),
                type_name: "ArmorProtective_Head".to_string(),
                name: charge_helm_path.to_string(),
                slot: Slot::Head,
                level: 1,
                attribute_scale: 0.0,
                classification: Classification::Magical,
                stats: Vec::new(),
                conversions: Vec::new(),
                skill_bonuses: Vec::new(),
                mastery_bonuses: Vec::new(),
                skill_modifiers: vec![gd_model::items::ItemSkillModifier {
                    modified_skill: grenado.to_string(),
                    modifier_skill: "p0a-charge-mod.dbr".to_string(),
                    stats: vec![(vocab.intern("cooldownCharges"), 1.0)],
                    conversions: Vec::new(),
                }],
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
            items.by_path.insert(charge_helm_path.to_string(), 0);
            items.items.insert(0, helm);
        }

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
            skill_index: Default::default(),
            item_sets: Default::default(),
            refs: Default::default(),
            sheet_refs: gd_model::charsheet::sheet_refs(&vocab),
            roll_mode: gd_model::rolls::RollMode::Nominal,
            imported_slot_rolls: Default::default(),
            data_fingerprint: 0,
            hash_values: Default::default(),
            cache: Default::default(),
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

        let naked = |main: &str, main_pts: u8, extra: &[(&str, u8)]| -> Build {
            let mut b = Build {
                level: 100,
                classes: [tree_of(main), 5],
                mastery: [50, 50],
                ..Default::default()
            };
            b.skills.points.insert(main.to_string(), main_pts);
            for (path, pts) in extra {
                if *pts > 0 {
                    b.skills.points.insert(path.to_string(), *pts);
                }
            }
            b
        };

        // Authored Grenado/Ulzuin breakpoint values: +1 at ranks 1..14 and
        // +2 at rank 15.
        for (rank, want_charges) in [
            (0u8, 1.0f32),
            (1, 2.0),
            (2, 2.0),
            (13, 2.0),
            (14, 2.0),
            (15, 3.0),
        ] {
            let b = naked(grenado, 16, &[(ulzuin, rank)]);
            let res = ev.evaluate_target(&b, Some(grenado), &target, &cfg);
            assert!(
                (res.charges - want_charges).abs() < 0.01,
                "Ulzuin rank {rank}: charges {} != {}",
                res.charges,
                want_charges
            );
        }
        // Energy: charge-skill per-use cost = base cost / base cooldown,
        // independent of the charge count (the game's profile-load
        // normalization); per-second usage = per-use x rate.
        let energy_per_use = {
            let b = naked(grenado, 16, &[]);
            ev.evaluate_target(&b, Some(grenado), &target, &cfg)
                .energy_cost_per_use
        };
        for rank in [0u8, 1, 15] {
            let b = naked(grenado, 16, &[(ulzuin, rank)]);
            let res = ev.evaluate_target(&b, Some(grenado), &target, &cfg);
            assert!(
                (res.energy_cost_per_use - energy_per_use).abs() < 1e-4,
                "energy per use must not depend on charges at rank {rank}"
            );
            assert!(
                (res.energy_cost_per_sec - res.energy_cost_per_use * res.rate).abs() < 1e-3,
                "energy per sec = per use x rate at rank {rank}"
            );
        }
        // Marginal: the charge-count breakpoints (rank 0 -> 1 and 14 -> 15)
        // must dominate the within-band marginals by a wide factor.
        let mut dps = Vec::new();
        for rank in [0u8, 1, 2, 13, 14, 15] {
            let b = naked(grenado, 16, &[(ulzuin, rank)]);
            dps.push(ev.evaluate_target(&b, Some(grenado), &target, &cfg).dps);
        }
        let margin = |i: usize| (dps[i + 1] - dps[i]).abs();
        let breakpoints = margin(0).max(margin(4));
        let mid = margin(1).max(margin(2)).max(margin(3));
        assert!(
            breakpoints > 5.0 * mid,
            "charge breakpoints must dominate: break {breakpoints:.1} vs mid {mid:.1}"
        );

        // Aegis of Menhir + Reprisal: the tree modifier's per-rank array
        // [1 x9, 2 x11] adds to the base 1: 2 charges at ranks 1..9, 3 at
        // rank 10+.
        for (rank, want) in [(0u8, 1.0f32), (1, 2.0), (9, 2.0), (10, 3.0), (20, 3.0)] {
            let b = naked(aegis, 16, &[(reprisal, rank)]);
            let res = ev.evaluate_target(&b, Some(aegis), &target, &cfg);
            assert!(
                (res.charges - want).abs() < 0.01,
                "Reprisal rank {rank}: charges {} != {}",
                res.charges,
                want
            );
        }
        // Reprisal makes Aegis a charge skill: energy = base cost / base
        // cooldown (generic classification, no hardcode).
        let aegis_skill = trees
            .iter()
            .flat_map(|t| &t.skills)
            .find(|s| s.path == aegis)
            .expect("aegis in trees");
        assert!(
            aegis_skill.is_charge_skill,
            "Aegis of Menhir must classify as a charge skill via Reprisal"
        );

        // A +1-charge item skill modifier adds to the base 1 (engine rule:
        // "modifiers that give +X charges").
        let mut b = naked(grenado, 16, &[]);
        b.gear
            .items
            .insert(Slot::Head, charge_helm_path.to_string());
        let res = ev.evaluate_target(&b, Some(grenado), &target, &cfg);
        assert!(
            (res.charges - 2.0).abs() < 0.01,
            "+1 charge item modifier: charges {} != 2",
            res.charges
        );
        // With Ulzuin rank 15 it stacks additively: 1 + 1 + 2 = 4.
        let mut b = naked(grenado, 16, &[(ulzuin, 15)]);
        b.gear
            .items
            .insert(Slot::Head, charge_helm_path.to_string());
        let res = ev.evaluate_target(&b, Some(grenado), &target, &cfg);
        assert!(
            (res.charges - 4.0).abs() < 0.01,
            "item + Ulzuin 15: charges {} != 4",
            res.charges
        );
    }

    // ----: item-granted skills ----

    fn grant_item(
        items: &mut ItemDb,
        path: &str,
        slot: Slot,
        grants: Vec<(String, u8, Option<String>)>,
    ) -> String {
        // Register an equipped base item carrying the given grants
        // (skill path, fixed level, auto-cast controller) and fill the
        // grant db's parallel tables.
        let mut it = item(path, slot, Vec::new());
        it.granted_skills = grants
            .iter()
            .map(|(skill, level, controller)| gd_model::items::ItemGrant {
                skill: skill.clone(),
                level: gd_model::items::GrantLevel::Fixed(*level),
                auto_controller: controller.clone(),
            })
            .collect();
        items
            .by_path
            .insert(path.to_string(), items.items.len() as u32);
        items.items.push(it);
        for (_skill, _level, controller) in grants {
            if let Some(c) = controller
                && !items.grants.controllers.contains_key(&c)
            {
                items
                    .grants
                    .controllers
                    .insert(c, (gd_model::procs::ProcTrigger::OnAttack, 20.0));
            }
        }
        path.to_string()
    }

    #[test]
    fn granted_toggle_folds_into_base_and_reserves_energy() {
        let mut vocab = StatVocab::new();
        let reserve = vocab.intern("characterManaLimitReserve");
        let fire_pct = vocab.intern("offensiveFireModifier");
        let leech = vocab.intern("offensiveLifeLeechMin");
        let leech_chance = vocab.intern("offensiveLifeLeechChance");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let toggle_path = "skills/item_toggle.dbr";
        let mut toggle = skill_with(toggle_path, "Skill_BuffSelfToggled", Vec::new());
        toggle.level_stats = vec![vec![
            (reserve, 300.0),
            (fire_pct, 50.0),
            (leech, 20.0),
            (leech_chance, 25.0),
        ]];
        items.grants.skills.insert(toggle_path.to_string(), toggle);
        let item_path = grant_item(
            &mut items,
            "items/toggle_gear.dbr",
            Slot::Chest,
            vec![(toggle_path.to_string(), 1, None)],
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Chest, item_path);
        let mut base = vec![0.0; vocab.len()];
        ev.fold_gear(&mut base, &mut [], &build);
        assert_eq!(
            base[reserve as usize], 300.0,
            "granted toggle folds its reserve"
        );
        assert_eq!(
            base[fire_pct as usize], 50.0,
            "granted toggle folds its % damage"
        );
        assert_eq!(ev.toggle_reserved(&build, &base), 300.0);
        assert_eq!(ev.global_life_leech_pct(&base, &build), 5.0);
        let report = ev.grant_reports(&build, false, &ProcStreamOutcomes::none());
        assert_eq!(report.len(), 1);
        assert!(
            matches!(report[0].status, gd_model::procs::GrantStatus::Evaluated),
            "toggles are evaluated: {:?}",
            report[0].status
        );
        assert!(report[0].mechanic.contains("toggled buff"));
    }

    #[test]
    fn granted_wps_join_the_attack_mix_of_a_wps_main() {
        let mut vocab = StatVocab::new();
        let fire_min = vocab.intern("offensiveFireMin");
        let chance = vocab.intern("skillChanceWeight");
        let sets = HashMap::new();
        let main_path = "skills/default_attack.dbr";
        let wps_path = "skills/item_crossfire.dbr";
        let main = skill_with(main_path, "Skill_WeaponPool_Default", Vec::new());
        let mut wps = skill_with(
            wps_path,
            "Skill_WPAttack_ProjectileBurst",
            vec![(fire_min, 200.0), (chance, 40.0)],
        );
        wps.max_level = 1;
        wps.ultimate = 1;
        let mut items = empty_items();
        items
            .grants
            .skills
            .insert(wps_path.to_string(), wps.clone());
        items.grants.damage_flags.insert(wps_path.to_string(), true);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main, wps],
        }];
        let item_path = grant_item(
            &mut items,
            "items/gun.dbr",
            Slot::MainHand,
            vec![(wps_path.to_string(), 1, None)],
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            main_skill: Some(main_path.to_string()),
            ..Build::default()
        };
        build.gear.items.insert(Slot::MainHand, item_path);
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.evaluate_target(
            &build,
            Some(main_path),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        // The granted WPS fires 40% of the attack mix at 200 fire per hit
        // (the basic attack carries the remainder).
        assert!(
            result.dps > 0.0,
            "the WPS main with a granted WPS deals damage"
        );
        let report = ev.grant_reports(&build, false, &ProcStreamOutcomes::none());
        assert_eq!(report.len(), 1);
        assert!(
            matches!(report[0].status, gd_model::procs::GrantStatus::Evaluated),
            "a granted WPS under a WPS main is evaluated: {:?}",
            report[0].status
        );
        assert!(report[0].mechanic.contains("weapon-pool attack"));
    }

    #[test]
    fn resolved_grants_keep_the_highest_level_of_a_duplicate_skill() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let proc_path = "skills/item_chain.dbr";
        let mut proc = skill_with(proc_path, "Skill_AttackProjectile", Vec::new());
        proc.max_level = 6;
        proc.ultimate = 6;
        proc.level_stats = vec![vec![]; 6];
        items.grants.skills.insert(proc_path.to_string(), proc);
        let item_path = grant_item(
            &mut items,
            "items/legs.dbr",
            Slot::Legs,
            vec![(proc_path.to_string(), 2, None)],
        );
        let item2_path = grant_item(
            &mut items,
            "items/ring.dbr",
            Slot::Ring1,
            vec![(proc_path.to_string(), 5, None)],
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Legs, item_path);
        build.gear.items.insert(Slot::Ring1, item2_path.clone());
        let grants = ev.resolved_grants(&build);
        assert_eq!(grants.len(), 1, "duplicate grants collapse to one");
        assert_eq!(grants[0].level, 5, "the highest level wins");
        assert_eq!(grants[0].source, item2_path);
    }

    #[test]
    fn granted_skill_levels_cap_at_the_skill_maximum() {
        let vocab = StatVocab::new();
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let proc_path = "skills/item_scaling.dbr";
        let mut proc = skill_with(proc_path, "Skill_AttackProjectile", Vec::new());
        proc.max_level = 4;
        proc.ultimate = 4;
        proc.level_stats = vec![vec![]; 4];
        items.grants.skills.insert(proc_path.to_string(), proc);
        let mut it = item("items/scaling.dbr", Slot::Head, Vec::new());
        it.granted_skills = vec![gd_model::items::ItemGrant {
            skill: proc_path.to_string(),
            level: gd_model::items::GrantLevel::ItemLevelQuarterPlus(1),
            auto_controller: None,
        }];
        it.level = 100;
        items
            .by_path
            .insert(it.path.clone(), items.items.len() as u32);
        items.items.push(it);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .gear
            .items
            .insert(Slot::Head, "items/scaling.dbr".to_string());
        let grants = ev.resolved_grants(&build);
        assert_eq!(grants.len(), 1);
        assert_eq!(
            grants[0].level, 4,
            "itemLevel/4+1 = 26, capped at the skill's max level 4"
        );
    }

    #[test]
    fn flat_pool_keeps_the_authored_max_side_and_fills_min_only_sources() {
        // The global flat pool uses the pooled base entries: an absent max
        // side (min-only sources) fills the max side with the min — the
        // engine's min = max convention for fixed flat. A PRESENT authored
        // max side is kept as authored: the pooled entries cannot
        // reconstruct the per-source min-only pool, and substituting the
        // pooled min side there moved the pipeline off the ledger's
        // capture-validated residual gate (5% check in `ledger.rs`).
        let mut vocab = StatVocab::new();
        let l_min = vocab.intern("offensiveLightningMin");
        let l_max = vocab.intern("offensiveLightningMax");
        let sets = HashMap::new();
        let mut items = empty_items();
        let main_path = "skills/lightning_main.dbr";
        let main = skill_with(main_path, "Skill_AttackProjectile", vec![(l_min, 100.0)]);
        let trees = [ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![main],
        }];
        // Case 1: authored min AND max present — the pool keeps the max
        // side (skill flat 100 + (566+374)/2 = 470 -> 570 per hit).
        let mut gear = item("items/lightning_gear.dbr", Slot::Head, Vec::new());
        gear.stats = vec![(l_min, 566.0), (l_max, 374.0)];
        items
            .by_path
            .insert(gear.path.clone(), items.items.len() as u32);
        items.items.push(gear);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .gear
            .items
            .insert(Slot::Head, "items/lightning_gear.dbr".to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.evaluate_target(
            &build,
            Some(main_path),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert!(
            (result.dmg_breakdown[damage::LIGHTNING as usize] - 570.0).abs() < 1.0,
            "authored-max case: lightning per hit {} != 570",
            result.dmg_breakdown[damage::LIGHTNING as usize]
        );
        // Case 2: min-only source (no max side anywhere) — the max side
        // fills with the min (100 + (566+566)/2 = 666 per hit).
        let mut items = empty_items();
        let mut gear = item("items/lightning_only.dbr", Slot::Head, Vec::new());
        gear.stats = vec![(l_min, 566.0)];
        items
            .by_path
            .insert(gear.path.clone(), items.items.len() as u32);
        items.items.push(gear);
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build
            .gear
            .items
            .insert(Slot::Head, "items/lightning_only.dbr".to_string());
        build.skills.points.insert(main_path.to_string(), 1);
        let result = ev.evaluate_target(
            &build,
            Some(main_path),
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert!(
            (result.dmg_breakdown[damage::LIGHTNING as usize] - 666.0).abs() < 1.0,
            "min-only case: lightning per hit {} != 666",
            result.dmg_breakdown[damage::LIGHTNING as usize]
        );
    }

    // ---- static trigger streams ----

    /// The static when-hit stream is hand-checkable end to end: lambda is
    /// the documented encounter's landed-hit rate against this sheet, the
    /// trigger rate is the renewal rate with the record's icd, and the
    /// reported DPS is that rate x the shared payload pipeline's per-hit
    /// number. Proves the rates (not just "some" numbers) flow.
    #[test]
    fn static_when_hit_stream_matches_the_hand_computed_rate() {
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let icd_stat = vocab.intern("skillCooldownTime");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let when_hit = "skills/item_whenhit.dbr";
        let mut proc = skill_with(
            when_hit,
            "Skill_AttackProjectile",
            vec![(fire, 100.0), (icd_stat, 3.0)],
        );
        proc.max_level = 1;
        proc.ultimate = 1;
        items.grants.skills.insert(when_hit.to_string(), proc);
        items.grants.damage_flags.insert(when_hit.to_string(), true);
        let item_path = grant_item(
            &mut items,
            "items/legguards.dbr",
            Slot::Legs,
            vec![(
                when_hit.to_string(),
                1,
                Some("controllers/cast_@enemyonanyhit_20%.dbr".to_string()),
            )],
        );
        items.grants.controllers.insert(
            "controllers/cast_@enemyonanyhit_20%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::HitTaken, 20.0),
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Legs, item_path);
        let result = ev.evaluate_target(
            &build,
            None,
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let report = result
            .grants
            .iter()
            .find(|g| g.record == when_hit)
            .expect("the when-hit grant is reported");
        match &report.status {
            gd_model::procs::GrantStatus::Approximate(note) => {
                assert!(note.contains("encounter"), "{note}");
            }
            other => panic!("expected approximate-with-assumption state: {other:?}"),
        }
        let dps = report.proc_dps.expect("the stream carries a DPS number");
        assert!(dps > 0.0);

        // Recompute both sides of the product independently.
        let e = gd_model::procs::EncounterAssumptions::default();
        let lambda = e.hits_taken_per_sec(result.sheet.da, result.sheet.dodge_pct);
        let trig = gd_model::procs::renewal_trigger_rate(0.2, lambda, 3.0);
        let grant = ev
            .resolved_grants(&build)
            .into_iter()
            .find(|g| g.skill == when_hit)
            .unwrap();
        let skill_proc = ev.grant_proc(&grant).unwrap();
        let (base, min_only, _) =
            crate::build::fold_build_base(&ev, &build, &CharConfig::default());
        let (per_trigger, _, _) = crate::procstream::proc_payload(
            &ev,
            &build,
            &TargetProfile::default(),
            &base,
            &min_only,
            &result.sheet,
            &skill_proc,
        );
        let expected = trig * per_trigger;
        assert!(
            (f64::from(dps) - expected).abs() < 1e-3,
            "reported {dps} vs hand-computed {expected}"
        );
    }

    /// A low-health damage proc has no event-rate grounding in any DPS
    /// path: it stays explicitly unsupported with its precise reason (no
    /// blanket text, no invented mechanics).
    #[test]
    fn static_low_health_trigger_keeps_its_precise_unsupported_reason() {
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let at_low = "skills/item_atlowhealth.dbr";
        let mut proc = skill_with(at_low, "Skill_AttackProjectile", vec![(fire, 100.0)]);
        proc.max_level = 1;
        proc.ultimate = 1;
        items.grants.skills.insert(at_low.to_string(), proc);
        items.grants.damage_flags.insert(at_low.to_string(), true);
        let item_path = grant_item(
            &mut items,
            "items/belt.dbr",
            Slot::Waist,
            vec![(
                at_low.to_string(),
                1,
                Some("controllers/cast_@enemyonlowhealth25%.dbr".to_string()),
            )],
        );
        items.grants.controllers.insert(
            "controllers/cast_@enemyonlowhealth25%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::LowHealth, 25.0),
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Waist, item_path);
        let result = ev.evaluate_target(
            &build,
            None,
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        let report = result
            .grants
            .iter()
            .find(|g| g.record == at_low)
            .expect("the low-health grant is reported");
        match &report.status {
            gd_model::procs::GrantStatus::Unsupported(reason) => {
                assert!(
                    reason.contains("time-below-threshold"),
                    "the reason names the missing grounding: {reason}"
                );
            }
            other => panic!("low-health trigger must stay unsupported: {other:?}"),
        }
        // Its zero healing is an explicit leech exclusion naming the gap.
        assert!(
            result
                .leech
                .terms
                .iter()
                .any(|term| { term.damage_source == at_low && term.reason.is_some() })
        );
    }

    #[test]
    fn grant_reports_mark_unbindable_procs_unsupported_in_both_modes() {
        let mut vocab = StatVocab::new();
        let fire = vocab.intern("offensiveFireMin");
        let icd_stat = vocab.intern("skillCooldownTime");
        let sets = HashMap::new();
        let trees = [tree0()];
        let mut items = empty_items();
        let when_hit = "skills/item_whenhit.dbr";
        let mut proc = skill_with(
            when_hit,
            "Skill_AttackProjectile",
            vec![(fire, 100.0), (icd_stat, 3.0)],
        );
        proc.max_level = 1;
        proc.ultimate = 1;
        items.grants.skills.insert(when_hit.to_string(), proc);
        items.grants.damage_flags.insert(when_hit.to_string(), true);
        let item_path = grant_item(
            &mut items,
            "items/legguards.dbr",
            Slot::Legs,
            vec![(
                when_hit.to_string(),
                1,
                Some("controllers/cast_@enemyonanyhit_20%.dbr".to_string()),
            )],
        );
        items.grants.controllers.insert(
            "controllers/cast_@enemyonanyhit_20%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::HitTaken, 20.0),
        );
        // A second slot grants an attack-triggered proc; the rotation binds
        // it and the report carries its DPS.
        let on_attack = "skills/item_onattack.dbr";
        let mut proc = skill_with(on_attack, "Skill_AttackProjectile", vec![(fire, 100.0)]);
        proc.max_level = 1;
        proc.ultimate = 1;
        items.grants.skills.insert(on_attack.to_string(), proc);
        items
            .grants
            .damage_flags
            .insert(on_attack.to_string(), true);
        let item2_path = grant_item(
            &mut items,
            "items/gloves.dbr",
            Slot::Hands,
            vec![(
                on_attack.to_string(),
                1,
                Some("controllers/cast_@enemyonattack_20%.dbr".to_string()),
            )],
        );
        items.grants.controllers.insert(
            "controllers/cast_@enemyonattack_20%.dbr".to_string(),
            (gd_model::procs::ProcTrigger::OnAttack, 20.0),
        );
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build::default();
        build.gear.items.insert(Slot::Legs, item_path);
        build.gear.items.insert(Slot::Hands, item2_path);
        // Static mode: both trigger streams are now scheduled by
        // `evaluate_target` itself — the when-hit stream from the documented
        // encounter assumption rolled against the sheet, the attack stream
        // from the main skill's isolated rate (zero here: no main skill is
        // evaluated) — so both rows report their approximate state instead
        // of blanket unsupported.
        let result = ev.evaluate_target(
            &build,
            None,
            &TargetProfile::default(),
            &CharConfig::default(),
        );
        assert_eq!(result.grants.len(), 2);
        let hit_report = result
            .grants
            .iter()
            .find(|g| g.record == when_hit)
            .expect("the when-hit grant is reported");
        assert!(hit_report.mechanic.contains("when hit"));
        match &hit_report.status {
            gd_model::procs::GrantStatus::Approximate(note) => {
                assert!(
                    note.contains("encounter"),
                    "the when-hit number rides on the encounter assumption: {note}"
                );
                assert!(
                    hit_report.proc_dps.is_some_and(|d| d > 0.0),
                    "the defensive stream does not depend on a cast rate"
                );
            }
            other => panic!("when-hit proc must be approximate-with-numbers: {other:?}"),
        }
        let attack_report = result
            .grants
            .iter()
            .find(|g| g.record == on_attack)
            .expect("the on-attack grant is reported");
        match &attack_report.status {
            gd_model::procs::GrantStatus::Approximate(note) => {
                assert!(note.contains("isolated rate"), "{note}");
            }
            other => panic!("static on-attack proc must be approximate: {other:?}"),
        }
        // Rotation mode: a hand-built outcome table feeds the report; a
        // ledger-bound attack proc reports Evaluated with its DPS.
        let mut outcomes = ProcStreamOutcomes::none();
        outcomes.insert(on_attack, 1234.5, None);
        let rotation_report = ev.grant_reports(&build, true, &outcomes);
        let attack_report = rotation_report
            .iter()
            .find(|g| g.record == on_attack)
            .expect("the on-attack grant is reported");
        assert!(
            matches!(
                attack_report.status,
                gd_model::procs::GrantStatus::Evaluated
            ),
            "a ledger-bound proc is evaluated outright: {:?}",
            attack_report.status
        );
        assert_eq!(attack_report.proc_dps, Some(1234.5));
    }

    // ---- fixed/min-only flat pool acceptance ----
    //
    // A source whose stats carry `offensive{Type}Min` with NO
    // `offensive{Type}Max` is a FIXED value (min = max). The fold's side
    // channel tracks it, and the pipeline adds it back into the pooled max
    // side so the pooled result equals the source-aware ledger exactly
    // (Sigma source ranges == folded range; the ledger gate stays as strict
    // as before).

    /// The lightning min/max vocab indices of a fresh vocab (deterministic:
    /// the two names are the first interned entries).
    fn flat_refs() -> (u16, u16) {
        let v = Box::leak(Box::new(StatVocab::new()));
        let l_min = v.intern("offensiveLightningMin");
        let l_max = v.intern("offensiveLightningMax");
        (l_min, l_max)
    }

    /// One leaked self-contained case: an empty tree, a main skill with no
    /// own flat, the given gear stats, and the given granted min-only
    /// toggles. Returns the evaluator, the build, the main skill path, and
    /// the lightning min/max vocab indices.
    fn flat_case(
        gear: Vec<(u16, f32)>,
        toggles: Vec<Vec<(u16, f32)>>,
    ) -> (Evaluator<'static>, Build, String, u16, u16) {
        let main_path = "skills/flat_main.dbr".to_string();
        let vocab = Box::leak(Box::new(StatVocab::new()));
        let l_min = vocab.intern("offensiveLightningMin");
        let l_max = vocab.intern("offensiveLightningMax");
        let sets = Box::leak(Box::new(HashMap::<String, SetRecord>::new()));
        let items = Box::leak(Box::new(empty_items()));
        let mut gear_item = item("items/flat_gear.dbr", Slot::Head, Vec::new());
        gear_item.stats = gear;
        items.by_path.insert(gear_item.path.clone(), 0);
        items.items.push(gear_item);
        for (i, stats) in toggles.iter().enumerate() {
            let path = format!("skills/toggle_{i}.dbr");
            let toggle = skill_with(&path, "Skill_BuffSelfToggled", stats.clone());
            items.grants.skills.insert(path.clone(), toggle);
            let item_path = format!("items/toggle_gear_{i}.dbr");
            let mut it = item(&item_path, Slot::Chest, Vec::new());
            it.granted_skills = vec![gd_model::items::ItemGrant {
                skill: path,
                level: gd_model::items::GrantLevel::Fixed(1),
                auto_controller: None,
            }];
            items
                .by_path
                .insert(item_path.clone(), items.items.len() as u32);
            items.items.push(it);
        }
        let trees = Box::leak(Box::new([ClassTree {
            id: 0,
            name: "Test".to_string(),
            mastery: empty_skill(),
            skills: vec![skill_with(&main_path, "Skill_AttackProjectile", Vec::new())],
        }]));
        let ev = evaluator(trees, vocab, sets, items);
        let mut build = Build {
            main_skill: Some(main_path.clone()),
            ..Default::default()
        };
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        for i in 0..toggles.len() {
            build
                .gear
                .items
                .insert(Slot::Chest, format!("items/toggle_gear_{i}.dbr"));
        }
        (ev, build, main_path, l_min, l_max)
    }

    #[test]
    fn fixed_min_only_sources_reproduce_the_source_aware_pool() {
        let cfg = CharConfig::default();
        let target = TargetProfile::default();
        let ledger_ok = |ev: &Evaluator<'_>, build: &Build, main: &str| {
            crate::ledger::build_ledger(ev, build, main, &target, &[], true, &cfg).is_ok()
        };
        // Ulzuin's-Presence exactness + mixed adversarial: gear 100-200
        // plus a fixed 50 toggle -> aggregate 150-250, mean 200.
        let (l_min, l_max) = flat_refs();
        let (ev, build, main, _, _) = flat_case(
            vec![(l_min, 100.0), (l_max, 200.0)],
            vec![vec![(l_min, 50.0)]],
        );
        let avg = ev
            .evaluate_target(&build, Some(&main), &target, &cfg)
            .dmg_breakdown[damage::LIGHTNING as usize];
        assert!((avg - 200.0).abs() < 1e-3, "mixed avg {avg}");
        assert!(
            ledger_ok(&ev, &build, &main),
            "provenance equivalence (mixed): source ranges must equal the folded range"
        );
        // Multiple fixed sources: 50 + 20 -> 70-70.
        let (ev, build, main, _, _) = flat_case(vec![(l_min, 50.0)], vec![vec![(l_min, 20.0)]]);
        let avg = ev
            .evaluate_target(&build, Some(&main), &target, &cfg)
            .dmg_breakdown[damage::LIGHTNING as usize];
        assert!((avg - 70.0).abs() < 1e-3, "fixed+fixed avg {avg}");
        assert!(
            ledger_ok(&ev, &build, &main),
            "provenance equivalence (fixed+fixed)"
        );
        // Ordinary ranged sources unchanged: 50-100 + 20-40 -> 70-140.
        let (ev, build, main, _, _) = flat_case(
            vec![(l_min, 50.0), (l_max, 100.0)],
            vec![vec![(l_min, 20.0), (l_max, 40.0)]],
        );
        let avg = ev
            .evaluate_target(&build, Some(&main), &target, &cfg)
            .dmg_breakdown[damage::LIGHTNING as usize];
        assert!((avg - 105.0).abs() < 1e-3, "ranged avg {avg}");
        assert!(
            ledger_ok(&ev, &build, &main),
            "provenance equivalence (ranged)"
        );
        // A single fixed source: 102 -> 102-102 (Ulzuin's Presence exact).
        let (ev, build, main, _, _) = flat_case(vec![(l_min, 102.0)], vec![]);
        let avg = ev
            .evaluate_target(&build, Some(&main), &target, &cfg)
            .dmg_breakdown[damage::LIGHTNING as usize];
        assert!((avg - 102.0).abs() < 1e-3, "fixed-only avg {avg}");
        assert!(
            ledger_ok(&ev, &build, &main),
            "provenance equivalence (fixed-only)"
        );
    }

    #[test]
    fn fixed_min_only_sources_fold_from_set_bonuses_passives_and_stars() {
        let mut vocab = StatVocab::new();
        let l_min = vocab.intern("offensiveLightningMin");
        let l_max = vocab.intern("offensiveLightningMax");
        let cfg = CharConfig::default();
        let target = TargetProfile::default();
        let main_path = "skills/flat_main.dbr";
        let ledger_ok = |ev: &Evaluator<'_>, build: &Build| {
            crate::ledger::build_ledger(ev, build, main_path, &target, &[], true, &cfg).is_ok()
        };
        let avg = |ev: &Evaluator<'_>, build: &Build| {
            ev.evaluate_target(build, Some(main_path), &target, &cfg)
                .dmg_breakdown[damage::LIGHTNING as usize]
        };
        let gear = vec![(l_min, 100.0), (l_max, 200.0)];
        // Set bonus family: a 1-piece tier with fixed 30 plus ranged gear
        // 100-200 -> 130-230, mean 180.
        let sets = HashMap::from([(
            "set_a".to_string(),
            SetRecord {
                path: "set_a".to_string(),
                name: "Set A".to_string(),
                members: vec!["items/flat_gear.dbr".to_string()],
                stats: vec![vec![(l_min, 30.0)]],
                conversions: Vec::new(),
                skill_bonuses: vec![Vec::new()],
                mastery_bonuses: vec![Vec::new()],
                skill_modifiers: vec![Vec::new()],
                granted_skills: vec![Vec::new()],
                dual_wield_melee: vec![false],
                dual_wield_ranged: vec![false],
            },
        )]);
        let mut items = empty_items();
        let mut gear_item = item("items/flat_gear.dbr", Slot::Head, Vec::new());
        gear_item.stats = gear.clone();
        items.by_path.insert(gear_item.path.clone(), 0);
        items.items.push(gear_item);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill_with(main_path, "Skill_AttackProjectile", Vec::new())],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let ev = evaluator(&trees, &vocab, &sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        assert!(
            (avg(&ev, &build) - 180.0).abs() < 1e-3,
            "set avg {}",
            avg(&ev, &build)
        );
        assert!(ledger_ok(&ev, &build), "provenance equivalence (set)");
        // Ordinary passive skill family: a Skill_Passive with fixed 40.
        let mut items = empty_items();
        let mut gear_item = item("items/flat_gear.dbr", Slot::Head, Vec::new());
        gear_item.stats = gear.clone();
        items.by_path.insert(gear_item.path.clone(), 0);
        items.items.push(gear_item);
        let passive_path = "skills/flat_passive.dbr";
        let passive = skill_with(passive_path, "Skill_Passive", vec![(l_min, 40.0)]);
        let empty_sets = HashMap::new();
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![
                    skill_with(main_path, "Skill_AttackProjectile", Vec::new()),
                    passive,
                ],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let ev = evaluator(&trees, &vocab, &empty_sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        build.skills.points.insert(passive_path.to_string(), 1);
        assert!(
            (avg(&ev, &build) - 190.0).abs() < 1e-3,
            "passive avg {}",
            avg(&ev, &build)
        );
        assert!(ledger_ok(&ev, &build), "provenance equivalence (passive)");
        // Devotion family: a star with fixed 60.
        let mut items = empty_items();
        let mut gear_item = item("items/flat_gear.dbr", Slot::Head, Vec::new());
        gear_item.stats = gear;
        items.by_path.insert(gear_item.path.clone(), 0);
        items.items.push(gear_item);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill_with(main_path, "Skill_AttackProjectile", Vec::new())],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let mut ev = evaluator(&trees, &vocab, &empty_sets, &items);
        let star = "devotion/flat_star.dbr";
        let mut stars = HashMap::new();
        stars.insert(star.to_string(), vec![(l_min, 60.0)]);
        ev.star_stats = Box::leak(Box::new(stars));
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        build.devotions.stars = vec![star.to_string()];
        assert!(
            (avg(&ev, &build) - 210.0).abs() < 1e-3,
            "star avg {}",
            avg(&ev, &build)
        );
        assert!(ledger_ok(&ev, &build), "provenance equivalence (star)");
        // Component family: a component with fixed 25 (folds through the
        // same fold_slot_stats path as augments).
        let mut items = empty_items();
        let mut gear_item = item("items/flat_gear.dbr", Slot::Head, Vec::new());
        gear_item.stats = vec![(l_min, 100.0), (l_max, 200.0)];
        items.by_path.insert(gear_item.path.clone(), 0);
        items.items.push(gear_item);
        let mut comp = item("items/flat_comp.dbr", Slot::Head, Vec::new());
        comp.stats = vec![(l_min, 25.0)];
        items.components = vec![comp];
        items
            .component_by_path
            .insert("items/flat_comp.dbr".to_string(), 0);
        let trees = [
            ClassTree {
                id: 0,
                name: "Test".to_string(),
                mastery: empty_skill(),
                skills: vec![skill_with(main_path, "Skill_AttackProjectile", Vec::new())],
            },
            ClassTree {
                id: 1,
                name: "Empty".to_string(),
                mastery: empty_skill(),
                skills: Vec::new(),
            },
        ];
        let ev = evaluator(&trees, &vocab, &empty_sets, &items);
        let mut build = Build {
            classes: [0, 1],
            ..Build::default()
        };
        build.main_skill = Some(main_path.to_string());
        build
            .gear
            .items
            .insert(Slot::Head, "items/flat_gear.dbr".to_string());
        build
            .gear
            .component
            .insert(Slot::Head, "items/flat_comp.dbr".to_string());
        assert!(
            (avg(&ev, &build) - 175.0).abs() < 1e-3,
            "component avg {}",
            avg(&ev, &build)
        );
        assert!(ledger_ok(&ev, &build), "provenance equivalence (component)");
    }
}
