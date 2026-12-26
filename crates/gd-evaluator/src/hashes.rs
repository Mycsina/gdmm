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
pub const EVALUATOR_SEMANTIC_VERSION: &str = "gd-evaluator-semantics-2026-12-26-v16";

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
    // Preserve legacy hypothetical identities while distinguishing explicit
    // ceilings, including an explicit maximum, in whole-build identity.
    if let Some(budgets) = build.point_budgets {
        components.extend([
            0x504f_494e_5453_0001,
            u64::from(budgets.skills),
            u64::from(budgets.attributes),
            u64::from(budgets.devotions),
        ]);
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
