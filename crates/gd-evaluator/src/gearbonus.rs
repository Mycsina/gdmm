//! Per-incumbent gear bonus snapshots.
//!
//! `Evaluator::gear_skill_bonus` re-resolves every +skill-level source
//! (base items, affixes, augments, components, the relic bonus, active set
//! tiers) on each call, paying string-keyed map lookups plus a
//! mastery-table walk per source. Within a search phase the gear state is
//! unchanged across candidate evaluations, so the resolved sources are
//! cached in an immutable [`GearBonusSources`] snapshot keyed by the exact
//! source-path list. A candidate whose sources differ rebuilds the
//! snapshot once; identical candidates reuse it.
//!
//! The snapshot preserves the original walk order exactly, including the
//! saturating-add chain, so results are bit-identical with the uncached
//! path.

use crate::build::Evaluator;
use gd_model::build_spec::Build;
use gd_model::items::{Classification, Item, SLOTS, Slot};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

/// Which record pool a resolved source lives in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pool {
    Main,
    Prefix,
    Suffix,
    Augment,
    Component,
    Relic,
}

/// Per-class mastery totals for one source's `mastery_bonuses`.
///
/// `mastery_bonus` folds the levels of every pair whose path matches the
/// querying skill's class (`is_mastery_bar_path` or the class mastery
/// record). Precomputing the saturating fold per class keeps query time at
/// one small scan with no string work.
#[derive(Clone, Default)]
struct MasteryByClass {
    /// `(class id, saturating sum)` for every class with a nonzero total.
    sums: Vec<(u8, u8)>,
}

impl MasteryByClass {
    fn build<'p>(ev: &Evaluator<'_>, pairs: impl Iterator<Item = (&'p String, &'p u8)>) -> Self {
        let pairs: Vec<(&str, u8)> = pairs.map(|(p, l)| (p.as_str(), *l)).collect();
        let mut sums: Vec<(u8, u8)> = Vec::new();
        for tree in ev.trees {
            let mut total = 0u8;
            for (path, level) in &pairs {
                if Evaluator::is_mastery_bar_path(path, tree.id) || *path == tree.mastery.path {
                    total = total.saturating_add(*level);
                }
            }
            if total > 0 {
                sums.push((tree.id, total));
            }
        }
        Self { sums }
    }

    #[inline]
    fn total_for(&self, tree_ctx: Option<&gd_model::skills::ClassTree>) -> u8 {
        match tree_ctx {
            None => 0,
            Some(tree) => self
                .sums
                .iter()
                .find(|(class, _)| *class == tree.id)
                .map_or(0, |&(_, total)| total),
        }
    }
}

/// One resolved +skill-level source.
#[derive(Clone)]
struct SourceBonus {
    pool: Pool,
    idx: u32,
    mastery: MasteryByClass,
}

impl SourceBonus {
    #[inline]
    fn item<'a>(&self, ev: &Evaluator<'a>) -> &'a Item {
        let items = ev.items;
        match self.pool {
            Pool::Main => &items.items[self.idx as usize],
            Pool::Prefix => &items.prefixes[self.idx as usize],
            Pool::Suffix => &items.suffixes[self.idx as usize],
            Pool::Augment => &items.augments[self.idx as usize],
            Pool::Component => &items.components[self.idx as usize],
            Pool::Relic => &items.relic_bonuses[self.idx as usize],
        }
    }
}

fn resolve_affix_source(ev: &Evaluator<'_>, path: &str) -> Option<SourceBonus> {
    let (pool, idx) = if ev.items.affix_by_path.is_empty() {
        ev.items
            .prefixes
            .iter()
            .position(|item| item.path == path)
            .map(|idx| (Pool::Prefix, idx as u32))
            .or_else(|| {
                ev.items
                    .suffixes
                    .iter()
                    .position(|item| item.path == path)
                    .map(|idx| (Pool::Suffix, idx as u32))
            })?
    } else {
        let &(pool, idx) = ev.items.affix_by_path.get(path)?;
        (
            if pool == 0 {
                Pool::Prefix
            } else {
                Pool::Suffix
            },
            idx,
        )
    };
    let affix = ev.find_affix(path)?;
    Some(SourceBonus {
        pool,
        idx,
        mastery: MasteryByClass::build(ev, affix.mastery_bonuses.iter().map(|(p, l)| (p, l))),
    })
}

/// One slot's resolved sources in evaluation order: base item, prefix,
/// suffix, augment, component.
#[derive(Clone)]
struct SlotSources {
    item: Option<SourceBonus>,
    affixes: [Option<SourceBonus>; 2],
    ascended: Option<SourceBonus>,
    augment: Option<SourceBonus>,
    component: Option<SourceBonus>,
}

/// An active set's queried tier data.
#[derive(Clone)]
struct ResolvedSetTier {
    skill_bonuses: Vec<(String, u8)>,
    mastery: MasteryByClass,
}

/// Immutable resolved view of every gear +skill-level source for one build.
pub struct GearBonusSources {
    slots: Vec<SlotSources>,
    relic_bonus: Option<SourceBonus>,
    sets: Vec<ResolvedSetTier>,
}

/// Evaluation-local bonus queries tied to one immutable evaluator and build.
/// The borrowed build prevents mutation while the prepared snapshot is live.
/// Fields are private so callers cannot replace the snapshot or its evaluator.
pub struct PreparedGearBonuses<'e, 'data> {
    evaluator: &'e Evaluator<'data>,
    build: &'e Build,
    sources: Arc<GearBonusSources>,
}

impl<'e, 'data> PreparedGearBonuses<'e, 'data> {
    pub fn build(&self) -> &'e Build {
        self.build
    }

    /// The bound evaluator, for folds that mirror the evaluation's exact
    /// data identity.
    pub fn evaluator(&self) -> &'e Evaluator<'data> {
        self.evaluator
    }

    pub fn skill_bonus(&self, skill_path: &str) -> u8 {
        self.sources.skill_bonus(self.evaluator, skill_path)
    }
}

impl<'data> Evaluator<'data> {
    /// Resolve once for a sequence of skill queries over this exact build.
    pub fn prepare_gear_bonuses<'e>(&'e self, build: &'e Build) -> PreparedGearBonuses<'e, 'data> {
        PreparedGearBonuses {
            evaluator: self,
            build,
            sources: self.bonus_cache.get(self, build),
        }
    }
}

/// The exact source-set identity a snapshot was built from.
///
/// Stored in canonical `SLOTS` order so the per-candidate comparison walks
/// the build's maps directly: no sorting, no allocation on the query side.
#[derive(Default)]
struct GearSourcesKey {
    /// Per `SLOTS` position, the equipped source path (empty = absent).
    items: Vec<Option<String>>,
    prefix: Vec<Option<String>>,
    suffix: Vec<Option<String>>,
    ascended: Vec<Option<String>>,
    augment: Vec<Option<String>>,
    component: Vec<Option<String>>,
    relic_bonus: Option<String>,
}

fn slots_vec(map: &std::collections::HashMap<Slot, String>) -> Vec<Option<String>> {
    SLOTS.iter().map(|slot| map.get(slot).cloned()).collect()
}

/// Canonical `SLOTS` position of every slot variant.
#[inline]
fn slot_index(slot: Slot) -> Option<usize> {
    SLOTS.iter().position(|s| *s == slot)
}

impl GearSourcesKey {
    fn of(build: &Build) -> Self {
        Self {
            items: slots_vec(&build.gear.items),
            prefix: slots_vec(&build.gear.prefix),
            suffix: slots_vec(&build.gear.suffix),
            ascended: slots_vec(&build.gear.ascended),
            augment: slots_vec(&build.gear.augment),
            component: slots_vec(&build.gear.component),
            relic_bonus: build.gear.relic_bonus.clone(),
        }
    }

    fn hash_build(build: &Build) -> u64 {
        let mut hasher = DefaultHasher::new();
        for slot in SLOTS {
            build.gear.items.get(slot).hash(&mut hasher);
            build.gear.prefix.get(slot).hash(&mut hasher);
            build.gear.suffix.get(slot).hash(&mut hasher);
            build.gear.ascended.get(slot).hash(&mut hasher);
            build.gear.augment.get(slot).hash(&mut hasher);
            build.gear.component.get(slot).hash(&mut hasher);
        }
        build.gear.relic_bonus.hash(&mut hasher);
        hasher.finish()
    }

    /// Exact equality against the candidate's sources. Iterates the
    /// candidate's maps (hash-free) and resolves each slot's canonical
    /// position by integer comparison, so the guard pays no hashing.
    fn matches(&self, build: &Build) -> bool {
        fn same(stored: &[Option<String>], map: &std::collections::HashMap<Slot, String>) -> bool {
            let mut present = 0usize;
            for (slot, path) in map {
                let Some(idx) = slot_index(*slot) else {
                    return false;
                };
                match stored.get(idx) {
                    Some(Some(stored_path)) if stored_path == path => {}
                    _ => return false,
                }
                present += 1;
            }
            present == stored.iter().filter(|entry| entry.is_some()).count()
        }
        same(&self.items, &build.gear.items)
            && same(&self.prefix, &build.gear.prefix)
            && same(&self.suffix, &build.gear.suffix)
            && same(&self.ascended, &build.gear.ascended)
            && same(&self.augment, &build.gear.augment)
            && same(&self.component, &build.gear.component)
            && self.relic_bonus == build.gear.relic_bonus
    }
}

impl GearBonusSources {
    /// Resolve all sources for `build`, mirroring the walk order of
    /// `Evaluator::gear_skill_bonus` exactly.
    pub fn resolve(ev: &Evaluator<'_>, build: &Build) -> Self {
        let mut slots = Vec::with_capacity(SLOTS.len());
        for slot in SLOTS {
            let mut entry = SlotSources {
                item: None,
                affixes: [None, None],
                ascended: None,
                augment: None,
                component: None,
            };
            // No base item in the slot: the original loop skips the whole
            // slot, augments and components included.
            if let Some(path) = build.gear.items.get(slot) {
                if let Some(&id) = ev.items.by_path.get(path) {
                    entry.item = Some(SourceBonus {
                        pool: Pool::Main,
                        idx: id,
                        mastery: MasteryByClass::build(
                            ev,
                            ev.items.items[id as usize]
                                .mastery_bonuses
                                .iter()
                                .map(|(p, l)| (p, l)),
                        ),
                    });
                    // Only Magical/Rare items roll affixes; Epics and
                    // Legendaries are fixed and carry none.
                    let affix_eligible = ev.items.items[id as usize].classification
                        == Classification::Magical
                        || ev.items.items[id as usize].classification == Classification::Rare;
                    for (ai, affix_map) in [&build.gear.prefix, &build.gear.suffix]
                        .into_iter()
                        .enumerate()
                    {
                        if !affix_eligible {
                            break;
                        }
                        if let Some(affix_path) = affix_map.get(slot) {
                            entry.affixes[ai] = resolve_affix_source(ev, affix_path);
                        }
                    }
                    if let Some(path) = build.gear.ascended.get(slot) {
                        entry.ascended = resolve_affix_source(ev, path);
                    }
                }
                if let Some(augment_path) = build.gear.augment.get(slot) {
                    // Mirror find_augment.
                    let idx = if ev.items.augment_by_path.is_empty() {
                        ev.items
                            .augments
                            .iter()
                            .position(|a| a.path == *augment_path)
                            .map(|idx| idx as u32)
                    } else {
                        ev.items.augment_by_path.get(augment_path.as_str()).copied()
                    };
                    if let Some(idx) = idx {
                        entry.augment = Some(SourceBonus {
                            pool: Pool::Augment,
                            idx,
                            mastery: MasteryByClass::build(
                                ev,
                                ev.items.augments[idx as usize]
                                    .mastery_bonuses
                                    .iter()
                                    .map(|(p, l)| (p, l)),
                            ),
                        });
                    }
                }
                if let Some(component_path) = build.gear.component.get(slot) {
                    // Mirror find_component.
                    let idx = if ev.items.component_by_path.is_empty() {
                        ev.items
                            .components
                            .iter()
                            .position(|a| a.path == *component_path)
                            .map(|idx| idx as u32)
                    } else {
                        ev.items
                            .component_by_path
                            .get(component_path.as_str())
                            .copied()
                    };
                    if let Some(idx) = idx {
                        entry.component = Some(SourceBonus {
                            pool: Pool::Component,
                            idx,
                            mastery: MasteryByClass::build(
                                ev,
                                ev.items.components[idx as usize]
                                    .mastery_bonuses
                                    .iter()
                                    .map(|(p, l)| (p, l)),
                            ),
                        });
                    }
                }
            }
            slots.push(entry);
        }
        let relic_bonus = build.gear.relic_bonus.as_deref().and_then(|path| {
            ev.items
                .relic_bonuses
                .iter()
                .position(|bonus| bonus.path == path)
                .map(|idx| SourceBonus {
                    pool: Pool::Relic,
                    idx: idx as u32,
                    mastery: MasteryByClass::build(
                        ev,
                        ev.items.relic_bonuses[idx]
                            .mastery_bonuses
                            .iter()
                            .map(|(p, l)| (p, l)),
                    ),
                })
        });
        let mut sets = Vec::new();
        for (set_path, count) in ev.set_piece_counts(build) {
            let Some(set) = ev.sets.get(set_path) else {
                continue;
            };
            let tier = (count as usize).saturating_sub(1);
            let mut resolved = ResolvedSetTier {
                skill_bonuses: Vec::new(),
                mastery: MasteryByClass::default(),
            };
            if let Some(skill_bonuses) = set.skill_bonuses.get(tier) {
                resolved.skill_bonuses = skill_bonuses.clone();
            }
            if let Some(mastery_bonuses) = set.mastery_bonuses.get(tier) {
                resolved.mastery =
                    MasteryByClass::build(ev, mastery_bonuses.iter().map(|(p, l)| (p, l)));
            }
            sets.push(resolved);
        }
        Self {
            slots,
            relic_bonus,
            sets,
        }
    }

    /// Total +skill-level bonus for `skill_path`: identical to the original
    /// uncached walk, including saturation behavior.
    pub fn skill_bonus(&self, ev: &Evaluator<'_>, skill_path: &str) -> u8 {
        // The original resolved the skill's tree once per source inside
        // `mastery_bonus`; resolving once per query yields the same value.
        let tree_ctx = ev
            .skill_index
            .get(skill_path)
            .map(|&idx| &ev.trees[idx / 10_000]);
        let mut bonus = 0u8;
        for slot in &self.slots {
            if let Some(src) = &slot.item {
                bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
            }
            for src in slot.affixes.iter().flatten() {
                bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
            }
            if let Some(src) = &slot.ascended {
                bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
            }
            if let Some(src) = &slot.augment {
                bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
            }
            if let Some(src) = &slot.component {
                bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
            }
        }
        if let Some(src) = &self.relic_bonus {
            bonus = bonus.saturating_add(self.source_bonus(ev, src, tree_ctx, skill_path));
        }
        for set in &self.sets {
            bonus = bonus.saturating_add(crate::build::skill_bonus_from_pairs(
                &set.skill_bonuses,
                skill_path,
            ));
            bonus = bonus.saturating_add(set.mastery.total_for(tree_ctx));
        }
        bonus
    }

    #[inline]
    fn source_bonus(
        &self,
        ev: &Evaluator<'_>,
        src: &SourceBonus,
        tree_ctx: Option<&gd_model::skills::ClassTree>,
        skill_path: &str,
    ) -> u8 {
        let item = src.item(ev);
        // Debug parity with the original walk: only base items printed.
        if src.pool == Pool::Main && crate::build::dbg_enabled() && !item.skill_bonuses.is_empty() {
            println!(
                "DEBUG gear {} bonuses: {:?} (looking for {skill_path})",
                item.path, item.skill_bonuses
            );
        }
        crate::build::skill_bonus_from_pairs(&item.skill_bonuses, skill_path)
            .saturating_add(src.mastery.total_for(tree_ctx))
    }
}

const BONUS_CACHE_SHARDS: usize = 16;
type BonusCacheEntry = Mutex<Option<(GearSourcesKey, Arc<GearBonusSources>)>>;

/// The shard selection for a build's gear state, exposed to tests only so a
/// shard collision can be forced deterministically.
#[cfg(test)]
pub(crate) fn test_shard_of(build: &Build) -> u64 {
    GearSourcesKey::hash_build(build) & 15
}

/// Bounded snapshot cache keyed by the exact gear source list.
pub struct BonusCache {
    entries: [BonusCacheEntry; BONUS_CACHE_SHARDS],
    /// Test-only diagnostics. Absent from release builds, so no measurement
    /// distortion; scoped to this cache, never a global counter.
    #[cfg(test)]
    gets: std::sync::atomic::AtomicU64,
    /// Test-only count of full snapshot resolves (cache misses).
    #[cfg(test)]
    resolves: std::sync::atomic::AtomicU64,
}

impl Default for BonusCache {
    fn default() -> Self {
        Self {
            entries: std::array::from_fn(|_| Mutex::new(None)),
            #[cfg(test)]
            gets: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            resolves: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl BonusCache {
    /// Diagnostics for test assertions of lazy/ reused snapshots.
    #[cfg(test)]
    pub(crate) fn counters(&self) -> (u64, u64) {
        (
            self.gets.load(std::sync::atomic::Ordering::Relaxed),
            self.resolves.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// The resolved snapshot for `build`'s gear state, rebuilt only when the
    /// source paths changed since the cached snapshot was taken.
    pub fn get(&self, ev: &Evaluator<'_>, build: &Build) -> Arc<GearBonusSources> {
        #[cfg(test)]
        self.gets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let shard = GearSourcesKey::hash_build(build) as usize & (BONUS_CACHE_SHARDS - 1);
        let mut guard = self.entries[shard]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((key, snap)) = guard.as_ref()
            && key.matches(build)
        {
            return Arc::clone(snap);
        }
        #[cfg(test)]
        self.resolves
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let snap = Arc::new(GearBonusSources::resolve(ev, build));
        *guard = Some((GearSourcesKey::of(build), Arc::clone(&snap)));
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_key_hash_tracks_every_cached_gear_source() {
        let base = Build::default();
        let mut changed = base.clone();
        changed.gear.component.insert(
            Slot::Head,
            "records/items/materia/test_component.dbr".to_string(),
        );

        let key = GearSourcesKey::of(&base);
        assert!(key.matches(&base));
        assert!(!key.matches(&changed));
        assert_ne!(
            GearSourcesKey::hash_build(&base),
            GearSourcesKey::hash_build(&changed)
        );
    }
}
