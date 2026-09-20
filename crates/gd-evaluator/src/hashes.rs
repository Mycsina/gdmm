//! Canonical build hashes and subsystem signatures.
//!
//! Every evaluation cache of this implementation is keyed by a deterministic
//! hash of the build (or of a subsystem), so that:
//!
//! - the **full hash** identifies a whole build: ordered fields folded in a
//!   canonical order, subsystem hashes combined in a fixed sequence;
//! - the **subsystem hashes** (skills / gear / devotions / attributes)
//!   identify the parts the evaluator can fold independently — a gear-slot
//!   change alters the gear hash and only the gear-dependent slices;
//! - the **gear hash is Zobrist-style**: XOR of per-slot values, so it is
//!   order-independent and incrementally updatable per slot (the scheme
//!   `DevotionHasher` uses for layouts; gear search can reuse this).
//!
//! Collisions are resolved exactly: alongside every hash the caller keeps a
//! **signature** (the canonical, sorted component list the hash was derived
//! from) and compares signatures on hash match, exactly like
//! transposition table compares layouts. A hash collision can only cost a
//! missed reuse, never a wrong result.

use gd_model::build_spec::{Build, DevotionSet, GearChoice, SkillPoints};
use gd_model::damage::TargetProfile;
use gd_model::devotions::SplitMix64;
use gd_model::items::{SLOTS, Slot};
use gd_model::rolls::RollMode;
use gd_model::vocab::{SparseStat, StatVocab};

/// Mix a single value into a running hash (SplitMix64 finalizer).
#[inline]
pub fn combine(mut h: u64, part: u64) -> u64 {
    h ^= part.wrapping_add(0x9E37_79B9_7F4A_7C15);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Deterministic hash of a byte string (FNV-1a 64).
#[inline]
pub fn hash_bytes(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed ^ 0xCBF2_9CE4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01B3);
    }
    h
}

/// Deterministic hash of a string.
#[inline]
pub fn hash_str(seed: u64, s: &str) -> u64 {
    hash_bytes(seed, s.as_bytes())
}

/// Hash of a dense f32 vector (raw bit patterns). The score-cache key uses
/// this over the caller's pre-folded base.
#[inline]
pub fn hash_base(seed: u64, base: &[f32]) -> u64 {
    let mut h = seed ^ 0xBF58_476D_1CE4_E5B9;
    for &v in base {
        h ^= u64::from(v.to_bits());
        h = h.wrapping_mul(0x1000_0000_01B3);
    }
    h ^= (base.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h
}

/// Hash of a sparse stat vector (combat stats / folded fragments).
#[inline]
pub fn hash_sparse(seed: u64, sparse: &[SparseStat]) -> u64 {
    let mut h = seed ^ 0x94D0_49BB_1331_11EB;
    for &(i, v) in sparse {
        h = combine(h, (u64::from(i) << 32) | v.to_bits() as u64);
    }
    h ^= (sparse.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h
}

/// Hash of a roll mode: the discriminant plus the parameter bits (only the
/// conservative-percentile mode carries one). Two modes that fold the same
/// record values differently always hash differently.
#[inline]
pub fn hash_roll_mode(mode: RollMode) -> u64 {
    let (tag, bits) = match mode {
        RollMode::Nominal => (0u64, 0.0f32),
        RollMode::Min => (1, 0.0),
        RollMode::Max => (2, 0.0),
        RollMode::ConservativePercentile(p) => (3, p),
        RollMode::Imported => (4, 0.0),
    };
    combine(tag, bits.to_bits() as u64)
}

/// Hash of the actual imported slot rolls: the merged per-slot stat maps
/// (vocab index -> exact rolled value) in canonical order (slot index, then
/// stat index), so map iteration order never changes the value.
pub fn hash_imported_rolls(
    rolls: &std::collections::HashMap<Slot, std::collections::HashMap<u16, f32>>,
) -> u64 {
    let mut slots: Vec<&Slot> = rolls.keys().collect();
    slots.sort_unstable();
    let mut h = 0x51E7_3A44_7E2C_1D39u64;
    for slot in slots {
        h = combine(h, gd_model::items::slot_index(*slot) as u64);
        let mut stats: Vec<(&u16, &f32)> = rolls[slot].iter().collect();
        stats.sort_unstable_by_key(|(idx, _)| **idx);
        for (idx, v) in stats {
            h = combine(h, (u64::from(*idx) << 32) | v.to_bits() as u64);
        }
        h = combine(h, rolls[slot].len() as u64);
    }
    combine(h, rolls.len() as u64)
}

/// The roll identity of an evaluation: the roll mode plus the actual
/// imported slot rolls. Two evaluations that differ in either must never
/// share a cached result: the fold applies both, and the DPS pipeline
/// additionally reads the weapon pool and the jittered leech terms outside
/// the pre-folded base.
pub fn roll_identity_hash(
    mode: RollMode,
    rolls: &std::collections::HashMap<Slot, std::collections::HashMap<u16, f32>>,
) -> u64 {
    combine(hash_roll_mode(mode), hash_imported_rolls(rolls))
}

/// Stable roll identity for persisted/reporting boundaries. Dense stat indices
/// are assigned while model records are loaded and therefore are not stable
/// across processes; use their canonical names for an identity that survives
/// model construction order.
pub fn roll_identity_hash_with_vocab(
    mode: RollMode,
    rolls: &std::collections::HashMap<Slot, std::collections::HashMap<u16, f32>>,
    vocab: &StatVocab,
) -> u64 {
    let mut slots: Vec<&Slot> = rolls.keys().collect();
    slots.sort_unstable();
    let mut h = 0x51E7_3A44_7E2C_1D39u64;
    for slot in slots {
        h = combine(h, gd_model::items::slot_index(*slot) as u64);
        let mut stats: Vec<(&u16, &f32)> = rolls[slot].iter().collect();
        stats.sort_unstable_by_key(|(idx, _)| vocab.name(**idx));
        for (idx, value) in stats {
            h = combine(h, hash_str(0, vocab.name(*idx)));
            h = combine(h, value.to_bits() as u64);
        }
        h = combine(h, rolls[slot].len() as u64);
    }
    combine(hash_roll_mode(mode), combine(h, rolls.len() as u64))
}

/// Evaluator semantic version: the compile-time identity of the evaluator's
/// result semantics, including report and confidence fields. Bump this string
/// (and only this string) whenever a rule change makes the evaluator produce
/// a different result for the same inputs, even when numeric metrics stay the
/// same: every evaluation-cache key mixes
/// [`evaluator_semantics_fingerprint`] in, so a bump invalidates every
/// in-process entry instead of serving results computed under the old
/// semantics.
pub const EVALUATOR_SEMANTIC_VERSION: &str = "gd-evaluator-semantics-2026-09-20-v12";

/// The semantic fingerprint of the evaluator code in this binary.
pub fn evaluator_semantics_fingerprint() -> u64 {
    hash_str(0x51E7_3A44_7E2C_1D39, EVALUATOR_SEMANTIC_VERSION)
}

/// The semantics identity of one evaluation context: the evaluator semantic
/// fingerprint mixed with the game-data provenance fingerprint of the
/// data the evaluator was built over (0 = unknown/synthetic data; in-process
/// caches are per-evaluator, so a constant is sound — real-data callers set
/// the provenance fingerprint hash, see
/// [`crate::build::Evaluator::data_fingerprint`]).
pub fn semantics_identity_hash(data_fingerprint: u64) -> u64 {
    combine(evaluator_semantics_fingerprint(), data_fingerprint)
}

/// Hash of one target profile (resists, DA, armor, absorption, eligibility,
/// pack geometry).
#[inline]
pub fn hash_target(t: &TargetProfile) -> u64 {
    let mut h = 0x9E37_79B9_7F4A_7C15u64;
    for &r in &t.resists {
        h = combine(h, r.to_bits() as u64);
    }
    h = combine(h, t.da.to_bits() as u64);
    h = combine(h, t.armor.to_bits() as u64);
    h = combine(h, t.absorption.to_bits() as u64);
    h = combine(h, u64::from(t.freeze_eligible));
    h = combine(h, t.pack_size.to_bits() as u64);
    h = combine(h, t.pack_radius.to_bits() as u64);
    h
}

/// Hash of a target list (evaluation results depend on every profile).
pub fn hash_targets(targets: &[TargetProfile]) -> u64 {
    let mut h = 0u64;
    for t in targets {
        h = combine(h, hash_target(t));
    }
    h
}

/// SplitMix64 value of a path string: the deterministic per-element value
/// behind the Zobrist-style subsystem hashes (identical inputs hash to the
/// same value on every run and across data orders).
pub fn path_value(path: &str) -> u64 {
    let mut rng = SplitMix64::new(hash_bytes(0, path.as_bytes()));
    rng.next_u64()
}

/// Path lookup type: a memoized path -> value table (the Evaluator builds
/// one over every model path at `build_index`, so the search hot path never
/// re-hashes strings). Values are `path_value` — the memo is only a cache.
pub type PathLookup<'a> = Option<&'a std::collections::HashMap<String, u64>>;

#[inline]
pub fn path_value_with(lookup: PathLookup<'_>, path: &str) -> u64 {
    lookup
        .and_then(|t| t.get(path).copied())
        .unwrap_or_else(|| path_value(path))
}

/// Canonical signature of a whole build: the ordered component list.
/// Two builds are equal iff their signatures are equal; the full hash is a
/// mix over the same list, so a signature comparison on hash match resolves
/// collisions exactly.
pub struct BuildSig {
    pub components: Vec<u64>,
}

/// Per-subsystem signatures (each `Vec` sorted / in canonical order).
pub struct SubSigs {
    pub attributes: Vec<u64>,
    pub skills: Vec<u64>,
    pub gear: Vec<u64>,
    pub devotions: Vec<u64>,
}

pub fn attributes_components(
    level: u32,
    classes: [u8; 2],
    mastery: [u16; 2],
    attributes: [u16; 3],
) -> Vec<u64> {
    vec![
        u64::from(level),
        u64::from(classes[0]),
        u64::from(classes[1]),
        u64::from(mastery[0]),
        u64::from(mastery[1]),
        u64::from(attributes[0]),
        u64::from(attributes[1]),
        u64::from(attributes[2]),
    ]
}

/// Canonical skills signature: (path value, points) pairs sorted by path.
pub fn skills_components_with(lookup: PathLookup<'_>, points: &SkillPoints) -> Vec<u64> {
    let mut entries: Vec<(u64, u64)> = points
        .points
        .iter()
        .filter(|(_, p)| **p > 0)
        .map(|(path, p)| (path_value_with(lookup, path), u64::from(*p)))
        .collect();
    entries.sort_unstable();
    let mut out = Vec::with_capacity(entries.len() * 2);
    for (path, p) in entries {
        out.push(path);
        out.push(p);
    }
    out
}

pub fn skills_components(points: &SkillPoints) -> Vec<u64> {
    skills_components_with(None, points)
}

pub fn skills_hash_with(lookup: PathLookup<'_>, points: &SkillPoints) -> u64 {
    let mut h = 0u64;
    for c in skills_components_with(lookup, points) {
        h = combine(h, c);
    }
    h
}

pub fn skills_hash(points: &SkillPoints) -> u64 {
    skills_hash_with(None, points)
}

/// Per-slot tag so the XOR composition never cancels two kinds of the same
/// slot (an item and a prefix with identical paths are distinct entries).
fn slot_tag(kind: u8, slot: u8) -> u64 {
    0x517C_C1B7_2722_0A95u64
        .wrapping_mul(u64::from(kind).wrapping_add(1))
        .wrapping_add(u64::from(slot).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Every equipped entry of a gear choice, each as a tagged path value:
/// (slot, kind, path) in canonical slot order. The gear hash XORs these, so
/// it is order-independent and a single-slot change toggles exactly that
/// slot's entries (incremental add/remove by slot).
pub fn gear_components_with(lookup: PathLookup<'_>, gear: &GearChoice) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for (slot_idx, slot) in SLOTS.iter().enumerate() {
        let mut push = |kind: u8, path: &str| {
            if !path.is_empty() {
                out.push(slot_tag(kind, slot_idx as u8) ^ path_value_with(lookup, path));
            }
        };
        if let Some(p) = gear.items.get(slot) {
            push(0, p);
        }
        if let Some(p) = gear.prefix.get(slot) {
            push(1, p);
        }
        if let Some(p) = gear.suffix.get(slot) {
            push(2, p);
        }
        if let Some(p) = gear.ascended.get(slot) {
            push(6, p);
        }
        if let Some(p) = gear.augment.get(slot) {
            push(3, p);
        }
        if let Some(p) = gear.component.get(slot) {
            push(4, p);
        }
    }
    if let Some(p) = &gear.relic_bonus {
        out.push(slot_tag(5, SLOTS.len() as u8) ^ path_value_with(lookup, p));
    }
    out.sort_unstable();
    out
}

pub fn gear_components(gear: &GearChoice) -> Vec<u64> {
    gear_components_with(None, gear)
}

pub fn gear_hash_with(lookup: PathLookup<'_>, gear: &GearChoice) -> u64 {
    let mut h = 0u64;
    for c in gear_components_with(lookup, gear) {
        h ^= c;
    }
    h
}

pub fn gear_hash(gear: &GearChoice) -> u64 {
    gear_hash_with(None, gear)
}

/// Canonical devotion signature: the selected star skill paths (or the
/// selected constellations when no exact stars are given — the fold treats
/// the two representations as distinct inputs), sorted with an occurrence
/// tag so duplicate selections never cancel in the hash.
pub fn devotions_components_with(lookup: PathLookup<'_>, devotions: &DevotionSet) -> Vec<u64> {
    let paths: &[String] = if !devotions.stars.is_empty() {
        &devotions.stars
    } else {
        &devotions.constellations
    };
    // One allocation: values are collected, sorted, and then tagged in
    // place. Sorted order makes duplicates adjacent, so each value's
    // occurrence index is its position inside its run — no hash map.
    let mut out: Vec<u64> = paths.iter().map(|p| path_value_with(lookup, p)).collect();
    out.sort_unstable();
    let mut run_start = 0usize;
    for i in 1..=out.len() {
        if i < out.len() && out[i] == out[run_start] {
            continue;
        }
        for (occurrence, value) in out[run_start..i].iter_mut().enumerate() {
            *value ^= occurrence as u64;
        }
        run_start = i;
    }
    out
}

pub fn devotions_components(devotions: &DevotionSet) -> Vec<u64> {
    devotions_components_with(None, devotions)
}

pub fn devotions_hash_with(lookup: PathLookup<'_>, devotions: &DevotionSet) -> u64 {
    let mut h = 0u64;
    for c in devotions_components_with(lookup, devotions) {
        h ^= c;
    }
    h
}

pub fn devotions_hash(devotions: &DevotionSet) -> u64 {
    devotions_hash_with(None, devotions)
}

/// All subsystem signatures of a build, in a fixed order.
pub fn subsystem_sigs_with(lookup: PathLookup<'_>, build: &Build) -> SubSigs {
    SubSigs {
        attributes: attributes_components(
            build.level,
            build.classes,
            build.mastery,
            build.attributes,
        ),
        skills: skills_components_with(lookup, &build.skills),
        gear: gear_components_with(lookup, &build.gear),
        devotions: devotions_components_with(lookup, &build.devotions),
    }
}

/// The canonical whole-build signature: attributes, skills, gear, devotions,
/// and the main-skill path, in that fixed order.
pub fn build_signature_with(lookup: PathLookup<'_>, build: &Build) -> BuildSig {
    let mut components = Vec::with_capacity(24);
    let subs = subsystem_sigs_with(lookup, build);
    components.extend(subs.attributes);
    components.extend(subs.skills);
    components.extend(subs.gear);
    components.extend(subs.devotions);
    if let Some(ms) = &build.main_skill {
        components.push(path_value_with(lookup, ms));
    }
    components.shrink_to_fit();
    BuildSig { components }
}

/// The canonical whole-build hash: a deterministic mix over the signature's
/// components in their fixed order.
pub fn full_hash_with(lookup: PathLookup<'_>, build: &Build) -> u64 {
    let sig = build_signature_with(lookup, build);
    mix_components(&sig.components)
}

/// Deterministic mix over a component list (the canonical whole-build hash
/// of a signature's components in their fixed order).
pub fn mix_components(components: &[u64]) -> u64 {
    let mut h = 0x9E37_79B9_7F4A_7C15u64;
    for c in components {
        h = combine(h, *c);
    }
    h
}

/// Hash of a character config (level + attribute values + mastery floats):
/// evaluation results depend on the caller-supplied config, so the fold
/// cache keys on it.
pub fn hash_cfg(cfg: &gd_model::charsheet::CharConfig) -> u64 {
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
        h = combine(h, v.to_bits() as u64);
    }
    h
}

pub fn build_signature(build: &Build) -> BuildSig {
    build_signature_with(None, build)
}

pub fn full_hash(build: &Build) -> u64 {
    full_hash_with(None, build)
}

/// True iff two builds are exactly equal (the canonical signature
/// comparison used to resolve hash collisions).
pub fn signatures_equal(a: &BuildSig, b: &BuildSig) -> bool {
    a.components == b.components
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn build() -> Build {
        let mut b = Build {
            level: 100,
            classes: [2, 5],
            mastery: [50, 50],
            attributes: [50, 15, 44],
            ..Default::default()
        };
        b.skills.points.insert("skills/a.dbr".to_string(), 10);
        b.skills.points.insert("skills/b.dbr".to_string(), 3);
        b.gear
            .items
            .insert(gd_model::items::Slot::Head, "items/helm.dbr".to_string());
        b.gear
            .items
            .insert(gd_model::items::Slot::Feet, "items/boots.dbr".to_string());
        b.gear
            .prefix
            .insert(gd_model::items::Slot::Head, "affixes/p1.dbr".to_string());
        b.devotions
            .constellations
            .push("constellations/c1.dbr".to_string());
        b.devotions
            .constellations
            .push("constellations/c2.dbr".to_string());
        b
    }

    #[test]
    fn full_hash_is_deterministic_and_ordered_fields_are_canonical() {
        let a = build();
        let mut b = build();
        // Insertion order must not matter for maps.
        b.skills.points.clear();
        b.skills.points.insert("skills/b.dbr".to_string(), 3);
        b.skills.points.insert("skills/a.dbr".to_string(), 10);
        assert_eq!(full_hash(&a), full_hash(&b));
        // Same build, different field order in gear maps.
        let mut c = build();
        c.gear.items.remove(&gd_model::items::Slot::Feet);
        let mut gear = HashMap::new();
        gear.insert(gd_model::items::Slot::Feet, "items/boots.dbr".to_string());
        gear.insert(gd_model::items::Slot::Head, "items/helm.dbr".to_string());
        c.gear.items = gear;
        assert_eq!(full_hash(&a), full_hash(&c));
        assert!(signatures_equal(&build_signature(&a), &build_signature(&b)));
    }

    #[test]
    fn subsystem_hashes_change_only_when_their_subsystem_changes() {
        let base = build();
        let gh = gear_hash(&base.gear);
        let sh = skills_hash(&base.skills);
        let dh = devotions_hash(&base.devotions);

        let mut boots = base.clone();
        boots.gear.items.insert(
            gd_model::items::Slot::Feet,
            "items/other-boots.dbr".to_string(),
        );
        assert_ne!(gear_hash(&boots.gear), gh, "boots change the gear hash");
        assert_eq!(
            skills_hash(&boots.skills),
            sh,
            "boots change must not touch the skills hash"
        );
        assert_eq!(
            devotions_hash(&boots.devotions),
            dh,
            "boots change must not touch the devotions hash"
        );

        let mut ascended = base.clone();
        ascended.gear.ascended.insert(
            gd_model::items::Slot::Head,
            "affixes/ascended.dbr".to_string(),
        );
        assert_ne!(gear_hash(&ascended.gear), gh);
        assert_ne!(full_hash(&ascended), full_hash(&base));

        let mut skills = base.clone();
        skills.skills.points.insert("skills/c.dbr".to_string(), 1);
        assert_eq!(gear_hash(&skills.gear), gh, "skills change keeps gear hash");
        assert_ne!(skills_hash(&skills.skills), sh);
        assert_eq!(devotions_hash(&skills.devotions), dh);

        let mut devos = base.clone();
        devos
            .devotions
            .constellations
            .push("constellations/c3.dbr".to_string());
        assert_eq!(gear_hash(&devos.gear), gh);
        assert_eq!(skills_hash(&devos.skills), sh);
        assert_ne!(devotions_hash(&devos.devotions), dh);
    }

    #[test]
    fn gear_hash_is_zobrist_composable_per_slot() {
        let base = build();
        let h = gear_hash(&base.gear);
        let empty = GearChoice::default();
        // XOR composition: the full gear hash equals the XOR of the
        // per-slot hashes of the individual equipped slots.
        let mut xor = 0u64;
        for (slot_idx, slot) in SLOTS.iter().enumerate() {
            let mut one = GearChoice::default();
            if let Some(p) = base.gear.items.get(slot) {
                one.items.insert(*slot, p.clone());
            }
            if let Some(p) = base.gear.prefix.get(slot) {
                one.prefix.insert(*slot, p.clone());
            }
            if let Some(p) = base.gear.suffix.get(slot) {
                one.suffix.insert(*slot, p.clone());
            }
            if let Some(p) = base.gear.ascended.get(slot) {
                one.ascended.insert(*slot, p.clone());
            }
            if let Some(p) = base.gear.augment.get(slot) {
                one.augment.insert(*slot, p.clone());
            }
            if let Some(p) = base.gear.component.get(slot) {
                one.component.insert(*slot, p.clone());
            }
            if let Some(p) = &base.gear.relic_bonus {
                one.relic_bonus = Some(p.clone());
            }
            let _ = slot_idx;
            xor ^= gear_hash(&one);
        }
        assert_eq!(h, xor, "gear hash is the XOR of its per-slot hashes");
        assert_eq!(gear_hash(&empty), 0, "empty gear hashes to zero");
    }

    #[test]
    fn devotions_hash_marks_duplicate_stars() {
        let mut one = DevotionSet::default();
        one.stars.push("star/a.dbr".to_string());
        one.stars.push("star/a.dbr".to_string());
        let mut two = DevotionSet::default();
        two.stars.push("star/a.dbr".to_string());
        assert_ne!(
            devotions_hash(&one),
            devotions_hash(&two),
            "a duplicate star must not cancel in the hash"
        );
        // Distinct orderings of the same star set hash identically.
        let mut rev = DevotionSet::default();
        rev.stars.push("star/a.dbr".to_string());
        rev.stars.push("star/b.dbr".to_string());
        rev.stars.reverse();
        let mut fwd = DevotionSet::default();
        fwd.stars.push("star/a.dbr".to_string());
        fwd.stars.push("star/b.dbr".to_string());
        assert_eq!(devotions_hash(&fwd), devotions_hash(&rev));
    }

    #[test]
    fn signature_comparison_resolves_collisions() {
        let a = build();
        let mut b = build();
        b.attributes[0] = b.attributes[0].saturating_add(1);
        // Different builds hash differently here; the exact check must agree
        // with the hash for equal builds and disagree for unequal ones.
        assert!(signatures_equal(&build_signature(&a), &build_signature(&a)));
        assert!(!signatures_equal(
            &build_signature(&a),
            &build_signature(&b)
        ));
        assert_ne!(full_hash(&a), full_hash(&b));
    }

    #[test]
    fn target_hash_distinguishes_profiles() {
        let a = TargetProfile::from_resists(&[60.0; gd_model::damage::N_TYPES]);
        let mut b = a;
        b.da = 3000.0;
        assert_ne!(hash_target(&a), hash_target(&b));
        let mut c = a;
        c.freeze_eligible = true;
        assert_ne!(hash_target(&a), hash_target(&c));
        let mut d = a;
        d.resists[0] = 61.0;
        assert_ne!(hash_target(&a), hash_target(&d));
    }

    #[test]
    fn sparse_and_base_hashes_are_seed_sensitive() {
        let base = [1.0f32, 2.0, 3.0];
        assert_ne!(hash_base(1, &base), hash_base(2, &base));
        let sparse = [(0u16, 1.0f32)];
        assert_ne!(hash_sparse(1, &sparse), hash_sparse(2, &sparse));
    }

    #[test]
    fn roll_identity_distinguishes_modes_and_imported_rolls() {
        let empty: std::collections::HashMap<Slot, std::collections::HashMap<u16, f32>> =
            Default::default();
        assert_eq!(
            roll_identity_hash(RollMode::Nominal, &empty),
            roll_identity_hash(RollMode::Nominal, &empty),
            "the roll identity is deterministic"
        );
        let modes = [
            RollMode::Nominal,
            RollMode::Min,
            RollMode::Max,
            RollMode::ConservativePercentile(0.25),
            RollMode::Imported,
        ];
        for (i, a) in modes.iter().enumerate() {
            for (j, b) in modes.iter().enumerate() {
                if i != j {
                    assert_ne!(
                        roll_identity_hash(*a, &empty),
                        roll_identity_hash(*b, &empty),
                        "modes {a:?} and {b:?} must not share a roll identity"
                    );
                }
            }
        }
        assert_ne!(
            roll_identity_hash(RollMode::ConservativePercentile(0.25), &empty),
            roll_identity_hash(RollMode::ConservativePercentile(0.75), &empty),
            "the percentile parameter is part of the identity"
        );
        let mut rolls = std::collections::HashMap::new();
        rolls.insert(Slot::Ring1, {
            let mut m = std::collections::HashMap::new();
            m.insert(7u16, 450.0f32);
            m.insert(3u16, 12.5f32);
            m
        });
        let mut reordered = std::collections::HashMap::new();
        reordered.insert(Slot::Ring1, {
            let mut m = std::collections::HashMap::new();
            m.insert(3u16, 12.5f32);
            m.insert(7u16, 450.0f32);
            m
        });
        assert_eq!(
            roll_identity_hash(RollMode::Imported, &rolls),
            roll_identity_hash(RollMode::Imported, &reordered),
            "imported rolls hash canonically regardless of map order"
        );
        assert_ne!(
            roll_identity_hash(RollMode::Imported, &rolls),
            roll_identity_hash(RollMode::Imported, &empty),
            "attached imported rolls change the identity"
        );
        let mut different = rolls.clone();
        different
            .get_mut(&Slot::Ring1)
            .unwrap()
            .insert(7u16, 300.0f32);
        assert_ne!(
            roll_identity_hash(RollMode::Imported, &rolls),
            roll_identity_hash(RollMode::Imported, &different),
            "a different imported roll value changes the identity"
        );
        // The same rolls must not transfer identity across modes: an
        // imported map evaluated under Nominal is not the same evaluation as
        // the same map under Imported (the mode decides whether the map is
        // read at all).
        assert_ne!(
            roll_identity_hash(RollMode::Imported, &rolls),
            roll_identity_hash(RollMode::Nominal, &rolls)
        );
    }

    #[test]
    fn reported_roll_identity_ignores_dense_vocab_assignment_order() {
        let mut first = StatVocab::new();
        let first_a = first.intern("characterLife");
        let first_b = first.intern("offensiveFireMin");
        let mut second = StatVocab::new();
        let second_b = second.intern("offensiveFireMin");
        let second_a = second.intern("characterLife");
        let rolls_a = std::collections::HashMap::from([(
            Slot::Head,
            std::collections::HashMap::from([(first_a, 100.0), (first_b, 25.0)]),
        )]);
        let rolls_b = std::collections::HashMap::from([(
            Slot::Head,
            std::collections::HashMap::from([(second_a, 100.0), (second_b, 25.0)]),
        )]);
        assert_eq!(
            roll_identity_hash_with_vocab(RollMode::Imported, &rolls_a, &first),
            roll_identity_hash_with_vocab(RollMode::Imported, &rolls_b, &second),
            "reported identity must use stat names, not run-local dense indices"
        );
    }

    #[test]
    fn semantics_identity_is_stable_and_sensitive() {
        assert!(!EVALUATOR_SEMANTIC_VERSION.is_empty());
        assert_ne!(evaluator_semantics_fingerprint(), 0);
        assert_eq!(
            evaluator_semantics_fingerprint(),
            evaluator_semantics_fingerprint(),
            "the semantic fingerprint is a stable per-binary constant"
        );
        assert_eq!(
            semantics_identity_hash(7),
            semantics_identity_hash(7),
            "the semantics identity is deterministic"
        );
        assert_ne!(
            semantics_identity_hash(7),
            semantics_identity_hash(8),
            "a different game-data fingerprint changes the semantics identity"
        );
    }
}
