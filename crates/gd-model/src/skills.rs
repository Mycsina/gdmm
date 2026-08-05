use std::collections::HashMap;

use crate::clear::ClearMeta;
use crate::store::Store;
use crate::vocab::{SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Numeric metadata fields that are NOT character stats (skill system fields).
const NON_STAT_FIELDS: &[&str] = &[
    "skillTier",
    "skillMasteryLevelRequired",
    "skillMaxLevel",
    "skillUltimateLevel",
    "exclusiveSkill",
    "unarmedOnly",
    "dualWieldOnly",
    "isPetDisplayable",
    "excludeRacialDamage",
    "skillChargeTime",
    "skillChargeTimeRanged",
    "skillChargeLevel",
    "skillChargeDuration",
    "skillChargeMultipliers",
    "skillComboChargeMultipliers",
    "skillComboChargeSpendReduction",
    "skillDamagePercentage",
    "ProjectileSpeedFactor",
    "skillConnectionOff",
];

#[derive(Debug, Clone)]
pub struct Skill {
    pub path: String,
    pub type_name: String,
    pub name: String,
    pub tier: u8,
    pub mastery_req: u8,
    pub max_level: u8,
    pub ultimate: u8,
    /// Named string references to other records (skill graph links).
    pub links: Vec<(String, String)>,
    /// Modifier skills attached to this skill in the class tree (e.g. the
    /// Grenado transmuter/modifiers). Their stats fold into this skill's hit.
    pub modifiers: Vec<String>,
    /// Skill damage conversions (transmuters): (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
    /// [level-1] sparse stat vector for each level 1..=ultimate.
    pub level_stats: Vec<Vec<SparseStat>>,
    /// For pet-spawn skills (Skill_TargetedSpawnPet): the debuff stats of the
    /// pet's attack (e.g. Thermite Mines' defensiveElementalResistance),
    /// as [level-1] sparse vectors mirroring `level_stats`.
    pub pet_debuff: Option<Vec<Vec<SparseStat>>>,
    /// Whether the skill is an Exclusive Skill (`exclusiveSkill = 1`). Only
    /// one exclusive may be active at a time in-game; the evaluator folds
    /// the stats of at most one (the one with the most points).
    pub exclusive: bool,
    /// Whether the skill's debuff RR only applies to frozen targets (its
    /// terminal buff record is `SkillBuff_DebufFreeze`, e.g. Olexra's Flash
    /// Freeze). Ordinary bosses resist freeze, so their fire-resist debuff
    /// must not count against them unless the target is freeze-eligible.
    pub rr_freezebound: bool,
    /// Charge-building hits before the charged finale (`skillChargeLevel`,
    /// e.g. Cadence's 2: the finale hits every 3rd attack).
    pub charge_level: u8,
    /// Base cast/animation time in seconds (before cast speed scaling): the
    /// authored `skillChargeTime` when present, otherwise the duration of the
    /// skill's named cast animation (`skillSpecialAnimationName`) resolved
    /// through the player animation table, otherwise the default spell-cast
    /// animation. Zero for instant-cast skills and when no animation data is
    /// available.
    pub cast_time_seconds: f32,
    /// For pet-spawn skills of pet-scaling pets (`Pet` monster records): the
    /// pet's attack and innate growth skills, level-indexed like any other
    /// skill. Player-scaling pets (`PetPlayerScaling`, e.g. Thermite Mines)
    /// have no separate scaling and resolve to `None`.
    pub pet_spawn: Option<PetSpawn>,
    /// Shapeshift form: the first granted attack skill (`grantedSkills`).
    pub granted_attack: Option<String>,
    /// Modifier's `subSkillName`: the granted skill it modifies (e.g.
    /// werewolf2's bleed/crit stats target the form's claw attack).
    pub sub_skill: Option<String>,
    /// Strings that identify the skill (for search + display).
    pub name_tag: Option<String>,
    /// Clear/AoE metadata (M15): radius, projectile count, chain, pierce,
    /// placement behavior, parsed from the skill's data fields.
    pub clear_meta: ClearMeta,
}

/// A pet-scaling pet's attack chain, parsed from the spawn skill's
/// `spawnObjects` monster record.
#[derive(Debug, Clone)]
pub struct PetSpawn {
    /// The pet's basic attack (its `Skill_AttackWeapon` weapon-pool hit).
    pub attack: Box<Skill>,
    /// The pet's innate growth passive (its per-level % stats).
    pub innate: Option<Box<Skill>>,
    /// The attack's `characterBaseAttackSpeedTag` (governs pet APS).
    pub attack_speed_tag: Option<String>,
    /// The pet monster record's type name (`Pet` = pet-scaling).
    pub pet_type: String,
}

/// Whether a skill is an "active" skill: one the player presses (attack/cast
/// skills, default-attack replacers) or toggles on (buffs/exclusives).
///
/// Passives (`Skill_Passive*`, `Skill_OnHit*`) and modifier nodes
/// (`Skill_*Modifier`, `Skill_*Transmuter`, `SkillSecondary_*`) are not
/// actives. The classifier is type-name based, with one known data quirk:
/// `Skill_BuffRadiusToggled` covers both genuine toggles (Iskandra's
/// Elemental Exchange) and always-on auras (Flame Touched), which the data
/// does not distinguish — such auras count as one active.
pub fn is_active_skill(type_name: &str) -> bool {
    let t = type_name;
    if t.starts_with("Skill_Attack")
        || t == "Skill_TargetedSpawnPet"
        || t == "Skill_DispelMagic"
        || t == "Skill_BuffAttackRadiusDrop"
        || t == "Skill_BuffAttackRadiusToggled"
        || t == "Skill_BuffSelfToggled"
        || t == "Skill_BuffRadiusToggled"
        || t == "Skill_WeaponPool_BasicAttack"
        || t == "Skill_Shapeshift"
    {
        // Inherent weapon passives (e.g. skill_weaponpool entries that are
        // not the basic-attack replacer) are not pressed skills.
        !t.starts_with("Skill_AttackInherent")
    } else {
        false
    }
}

/// Whether a skill is a toggled buff (always-on aura/stance/exclusive).
///
/// The reserve-eligible types are the toggled buff wrappers plus shapeshifts.
/// Note that the data carries the actual reservation on `characterManaLimit-
/// Reserve` regardless of type: e.g. Vindictive Flame and Counterstrike are
/// `Skill_OnHitAttackRadius` yet reserve energy while toggled. The energy
/// model sums reserves from the skill records directly, so this classifier is
/// for actives-style counting and reporting only.
pub fn is_toggle_skill(type_name: &str) -> bool {
    matches!(
        type_name,
        "Skill_BuffSelfToggled"
            | "Skill_BuffRadiusToggled"
            | "Skill_BuffAttackRadiusToggled"
            | "Skill_Shapeshift"
    )
}

/// Number of allocated active skills for a build: active skills with at
/// least one point across both class trees.
pub fn count_active_skills(build: &crate::build::Build, trees: &[ClassTree]) -> u16 {
    trees
        .iter()
        .flat_map(|tree| &tree.skills)
        .filter(|skill| {
            is_active_skill(&skill.type_name)
                && build.skills.points.get(&skill.path).copied().unwrap_or(0) > 0
        })
        .count() as u16
}

pub struct ClassTree {
    pub id: u8,
    pub name: String,
    pub mastery: Skill,
    pub skills: Vec<Skill>,
}

fn float_of(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Float(x) => Some(*x),
                FieldValue::UInt(u) => Some(*u as f32),
                FieldValue::Str(_) => None,
            })
        })
        .unwrap_or(0.0)
}

fn string_values<'a>(rec: &'a Record, name: &'a str) -> Vec<&'a str> {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| {
            f.values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn numeric_arrays(rec: &Record) -> Vec<(&str, Vec<f32>)> {
    rec.fields
        .iter()
        .filter_map(|f| {
            if NON_STAT_FIELDS.contains(&f.name.as_str()) {
                return None;
            }
            let values: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect();
            (!values.is_empty()).then_some((f.name.as_str(), values))
        })
        .collect()
}

/// Parse one skill record into a level-indexed stat vector table.
pub fn parse_skill(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Skill {
    let type_name = rec.type_name.clone();
    // Several class-tree entries are only activation/toggle wrappers. Their
    // allocatable metadata and level arrays live on the record reached through
    // `buffSkillName` (Blast Shield and Iskandra's Elemental Exchange are
    // representative examples). Keep the tree record as the public identity,
    // but parse the terminal buff record as its implementation.
    let mut implementation = rec;
    let mut chain = vec![rec];
    let mut seen = std::collections::HashSet::from([rec.path.as_str()]);
    while let Some(target) = string_values(implementation, "buffSkillName").first()
        && seen.insert(target)
        && let Some(next) = store.get(target)
    {
        implementation = next;
        chain.push(next);
    }

    let metadata = |name| {
        chain
            .iter()
            .map(|record| float_of(record, name))
            .find(|value| *value != 0.0)
            .unwrap_or(0.0)
    };
    let string_metadata = |name| {
        chain
            .iter()
            .find_map(|record| {
                string_values(record, name)
                    .into_iter()
                    .find(|value| !value.is_empty())
            })
            .map(str::to_string)
    };
    // Minimum time between consecutive casts: the authored charge time when
    // the skill charges (Cadence/Savagery/Righteous Fervor), otherwise the
    // named cast animation's duration, otherwise the default spell-cast
    // animation. Instant-cast skills have no cast time.
    let cast_time_seconds = if metadata("instantCast") != 0.0 {
        0.0
    } else if metadata("skillChargeTime") > 0.0 {
        metadata("skillChargeTime")
    } else {
        let named = string_metadata("skillSpecialAnimationName")
            .and_then(|name| store.anim_durations.get(&name).copied());
        named
            .or_else(|| {
                store
                    .anim_durations
                    .get(crate::animations::DEFAULT_CAST_ANIM)
                    .copied()
            })
            .unwrap_or(0.0)
    };
    let tier = metadata("skillTier") as u8;
    let mastery_req = metadata("skillMasteryLevelRequired") as u8;
    let max_level = metadata("skillMaxLevel") as u8;
    let ultimate = metadata("skillUltimateLevel") as u8;
    let name_tag = chain.iter().find_map(|record| {
        string_values(record, "skillDisplayName")
            .into_iter()
            .next()
            .map(str::to_string)
    });
    let name = name_tag
        .as_ref()
        .and_then(|t| store.display_name(t))
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            rec.path
                .rsplit('/')
                .next()
                .unwrap_or(&rec.path)
                .trim_end_matches(".dbr")
                .to_string()
        });

    let mut links = Vec::new();
    for record in &chain {
        for f in &record.fields {
            // This link has been incorporated into the parsed skill. Retaining
            // it would make the evaluator fold the same buff a second time.
            if f.name == "buffSkillName" {
                continue;
            }
            for v in &f.values {
                if let FieldValue::Str(s) = v
                    && s.ends_with(".dbr")
                    && !s.starts_with("records/fx/")
                    && !s.starts_with("records/sounds/")
                    && !s.starts_with("ui/")
                    && !links.contains(&(f.name.clone(), s.clone()))
                {
                    links.push((f.name.clone(), s.clone()));
                }
            }
        }
    }

    // Skill damage conversions (transmuter-style, like item conversions).
    let mut conversions = Vec::new();
    for suffix in ["", "2"] {
        let in_field = format!("conversionInType{suffix}");
        let out_field = format!("conversionOutType{suffix}");
        let pct_field = format!("conversionPercentage{suffix}");
        if let Some(in_type) = string_values(implementation, &in_field).first()
            && let Some(out_type) = string_values(implementation, &out_field).first()
            && let Some((i, o)) =
                crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
        {
            let pct = implementation
                .fields
                .iter()
                .find(|f| f.name == pct_field)
                .and_then(|f| {
                    f.values.iter().find_map(|v| match v {
                        FieldValue::Float(x) => Some(*x),
                        FieldValue::UInt(u) => Some(*u as f32),
                        _ => None,
                    })
                })
                .unwrap_or(0.0);
            if pct > 0.0 {
                conversions.push((i, o, pct));
            }
        }
    }

    // Build per-level sparse vectors. Array length is the level axis
    // (arrays are indexed by level); bucket count = longest array.
    let arrays = numeric_arrays(implementation);
    let buckets = arrays
        .iter()
        .map(|(_, v)| v.len())
        .max()
        .unwrap_or(ultimate as usize)
        .max(1);
    let mut by_level: Vec<HashMap<u16, f32>> = vec![HashMap::new(); buckets];
    for (name, values) in &arrays {
        let idx = vocab.intern(name);
        // Single-entry arrays are level-independent constants (e.g.
        // skillCooldownTime = [2.5] applies at every level).
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    *slot.entry(idx).or_default() += v;
                }
            } else {
                *by_level[i].entry(idx).or_default() += v;
            }
        }
    }
    let level_stats: Vec<Vec<SparseStat>> = by_level
        .into_iter()
        .map(|m| {
            let mut v: Vec<SparseStat> = m.into_iter().collect();
            v.sort_unstable_by_key(|&(i, _)| i);
            v
        })
        .collect();

    Skill {
        path: rec.path.clone(),
        type_name,
        name,
        tier,
        mastery_req,
        max_level,
        ultimate,
        links,
        modifiers: vec![],
        conversions,
        level_stats,
        pet_debuff: pet_debuff_stats(rec, store, vocab),
        exclusive: metadata("exclusiveSkill") != 0.0,
        rr_freezebound: string_values(implementation, "Class")
            .iter()
            .any(|c| c == &"SkillBuff_DebufFreeze"),
        cast_time_seconds,
        charge_level: metadata("skillChargeLevel") as u8,
        pet_spawn: pet_spawn_chain(rec, store, vocab),
        granted_attack: string_values(implementation, "grantedSkills")
            .into_iter()
            .find(|s| s.ends_with(".dbr"))
            .map(str::to_string),
        sub_skill: string_values(implementation, "subSkillName")
            .into_iter()
            .next()
            .map(str::to_string),
        name_tag,
        clear_meta: clear_metadata(&chain),
    }
}

/// Clear/AoE metadata (M15) from the skill chain: per field, the maximum
/// over the chain records of the top-level (highest-level) array value.
///
/// Field semantics (all data-defined):
/// - `projectileExplosionRadius` / `explosionRadius` / `skillTargetRadius`:
///   the effect radius in meters (sky shard's `dropRadius` is the drop
///   *spread*, not the blast, and is deliberately excluded).
/// - `skillProjectileNumber` / `numProjectiles`: projectiles per cast;
///   `projectileFragmentsLaunchNumberMax`: fragment launches (Panetti's).
/// - `sparkMaxNumber` (chain skills), scaled by `sparkChance`.
/// - `offensivePierceRatioMin`/`Max`: the fraction of the hit that pierces
///   through to the next target.
/// - `skillProjectileTargetGroundOnly`: ground-aimed projectile (placement
///   cost); the `Skill_AttackRadiusLeap`/`Spin`/`Skill_AttackWave` classes
///   are the melee-movement archetypes.
fn clear_metadata(chain: &[&Record]) -> ClearMeta {
    // Max over the chain records of the top-level value of a numeric field.
    let max_field = |name: &str| {
        chain
            .iter()
            .filter_map(|r| {
                r.fields.iter().find(|f| f.name == name).and_then(|f| {
                    let top = f
                        .values
                        .iter()
                        .filter_map(|v| match v {
                            FieldValue::Float(x) => Some(*x),
                            FieldValue::UInt(u) => Some(*u as f32),
                            _ => None,
                        })
                        .fold(f32::NEG_INFINITY, f32::max);
                    top.is_finite().then_some(top)
                })
            })
            .fold(0.0, f32::max)
    };
    let has_class = |wanted: &[&str]| {
        chain.iter().any(|r| {
            r.fields.iter().any(|f| {
                f.name == "Class"
                    && f.values.iter().any(|v| match v {
                        FieldValue::Str(s) => wanted.contains(&s.as_str()),
                        _ => false,
                    })
            })
        })
    };
    let radius = max_field("projectileExplosionRadius")
        .max(max_field("explosionRadius"))
        .max(max_field("skillTargetRadius"));
    let projectiles = max_field("skillProjectileNumber")
        .max(max_field("numProjectiles"))
        .max(max_field("projectileFragmentsLaunchNumberMax"));
    let chain_targets = max_field("sparkMaxNumber") * (max_field("sparkChance") / 100.0);
    let pierce_min = max_field("offensivePierceRatioMin");
    let pierce_max = max_field("offensivePierceRatioMax");
    let pierce_ratio = if pierce_max > 0.0 {
        (pierce_min + pierce_max) / 2.0
    } else {
        0.0
    };
    ClearMeta {
        radius,
        projectiles,
        chain_targets,
        pierce_ratio: pierce_ratio.clamp(0.0, 1.0),
        ground_targeted: max_field("skillProjectileTargetGroundOnly") > 0.0,
        melee_movement: has_class(&[
            "Skill_AttackRadiusLeap",
            "Skill_AttackRadiusSpin",
            "Skill_AttackWave",
        ]),
    }
}

/// For `Skill_SpawnPet`: resolve the pet-scaling pet's attack chain from the
/// per-level `spawnObjects` monster records (level 1's record is the
/// canonical chain): the monster's weapon-pool `Skill_AttackWeapon` is the
/// pet's basic attack and its `Skill_Passive` with `isPetDisplayable` is the
/// innate growth passive, both level-indexed by pet level. Player-scaling
/// pets (`PetPlayerScaling`, e.g. Thermite Mines) scale with the player's
/// own stats and resolve to `None` here.
fn pet_spawn_chain(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Option<PetSpawn> {
    if rec.type_name != "Skill_SpawnPet" {
        return None;
    }
    let monster_path = string_values(rec, "spawnObjects").into_iter().next()?;
    let monster = store.get(monster_path)?;
    let pet_type = monster.type_name.clone();
    if pet_type != "Pet" {
        return None;
    }
    let mut attack = None;
    let mut innate = None;
    let mut attack_rec_tag = None;
    for (_, path) in monster
        .fields
        .iter()
        .filter_map(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) if s.ends_with(".dbr") => Some((f.name.as_str(), s)),
                _ => None,
            })
        })
        .filter(|(field, _)| field.starts_with("skillName"))
    {
        let Some(skill_rec) = store.get(path) else {
            continue;
        };
        if skill_rec.type_name == "Skill_AttackWeapon" && attack.is_none() {
            attack_rec_tag = string_values(skill_rec, "characterBaseAttackSpeedTag")
                .into_iter()
                .next()
                .map(str::to_string);
            attack = Some(Box::new(parse_skill(skill_rec, store, vocab)));
        } else if skill_rec.type_name == "Skill_Passive"
            && innate.is_none()
            && float_of(skill_rec, "isPetDisplayable") != 0.0
        {
            innate = Some(Box::new(parse_skill(skill_rec, store, vocab)));
        }
    }
    let attack = attack?;
    let attack_speed_tag = attack_rec_tag;
    Some(PetSpawn {
        attack,
        innate,
        attack_speed_tag,
        pet_type,
    })
}

/// For Skill_TargetedSpawnPet: resolve the pet's attack debuff chain
/// (spawnObjects[0] -> Monster.buffSelfSkillName -> buffSkillName) and
/// extract its defensive*Resistance arrays, indexed by pet-skill level.
fn pet_debuff_stats(
    rec: &Record,
    store: &Store,
    vocab: &mut StatVocab,
) -> Option<Vec<Vec<SparseStat>>> {
    if rec.type_name != "Skill_TargetedSpawnPet" {
        return None;
    }
    let chain: [&[&str]; 2] = [
        &["spawnObjects"],
        &["initialSkillName", "buffSelfSkillName", "attackSkillName"],
    ];
    let mut cur = rec.path.clone();
    for fields in chain {
        let node = store.get(&cur)?;
        let mut found = None;
        for field in fields {
            if let Some(v) = node.fields.iter().find(|f| f.name == *field).and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            }) {
                found = Some(v);
                break;
            }
        }
        cur = found?;
    }
    // Walk buffSkillName links until the final buff/debuff record.
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(cur.clone()) {
            return None;
        }
        let node = store.get(&cur)?;
        let Some(next_path) = node
            .fields
            .iter()
            .find(|f| f.name == "buffSkillName")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
            })
        else {
            break;
        };
        cur = next_path;
    }
    let debuff = store.get(&cur)?;
    // Dedicated synthetic slots so the (positive) player resists on the same
    // fields never mask the (negative) enemy debuff in the shared base.
    let mut arrays: Vec<(u16, Vec<f32>)> = Vec::new();
    for (field, slot) in [
        ("defensiveElementalResistance", "__petRrElemental"),
        ("defensiveAllResistance", "__petRrAll"),
    ] {
        if let Some(f) = debuff.fields.iter().find(|f| f.name == field) {
            let vals: Vec<f32> = f
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    _ => None,
                })
                .collect();
            if !vals.is_empty() {
                arrays.push((vocab.intern(slot), vals));
            }
        }
    }
    if arrays.is_empty() {
        return None;
    }
    let buckets = arrays.iter().map(|(_, v)| v.len()).max().unwrap_or(1);
    let mut by_level: Vec<Vec<SparseStat>> = vec![Vec::new(); buckets];
    for (idx, values) in &arrays {
        let constant = values.len() == 1;
        for (i, v) in values.iter().enumerate() {
            if *v == 0.0 {
                continue;
            }
            if constant {
                for slot in by_level.iter_mut() {
                    slot.push((*idx, *v));
                }
            } else {
                by_level[i].push((*idx, *v));
            }
        }
    }
    Some(by_level)
}

/// Parse all 10 class trees.
pub fn class_trees(store: &Store, vocab: &mut StatVocab) -> Vec<ClassTree> {
    let mut trees = Vec::new();
    for id in 1..=10 {
        let tree_path = format!("records/skills/playerclass{id:02}/_classtree_class{id:02}.dbr");
        let training_path =
            format!("records/skills/playerclass{id:02}/_classtraining_class{id:02}.dbr");
        let Some(tree) = store.get(&tree_path) else {
            continue;
        };
        let name = store
            .display_name(&format!("tagSkillClassName{id:02}"))
            .map(|s| s.to_string())
            .or_else(|| {
                store.get(&training_path).and_then(|r| {
                    string_values(r, "FileDescription")
                        .first()
                        .map(|s| s.to_string())
                })
            })
            .unwrap_or_else(|| format!("class{id:02}"));

        let mut skills = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for f in &tree.fields {
            let Some(slot) = f.name.strip_prefix("skillName") else {
                continue;
            };
            if slot.parse::<u32>().is_err() {
                continue;
            }
            let Some(path) = f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            }) else {
                continue;
            };
            if path == tree_path || path == training_path {
                continue;
            }
            // The tree record can list the same record multiple times (the
            // shared passives); fold it once.
            if !seen.insert(path.to_string()) {
                continue;
            }
            let Some(rec) = store.get(path) else { continue };
            skills.push(parse_skill(rec, store, vocab));
        }
        // Modifier/transmuter skills attach to the main skill they share a
        // base name with (e.g. blastshield2 -> blastshield1, grenado2 ->
        // grenado1, blackwater1b -> blackwater1). The tree record's field
        // order is not stable, so the game's own naming convention is the
        // reliable parent link.
        let stem = |path: &str| {
            let file = path.rsplit('/').next().unwrap_or(path);
            let file = file.strip_suffix(".dbr").unwrap_or(file);
            let i = file.rfind(|c: char| c.is_ascii_digit());
            let base = match i {
                Some(i) => &file[..i],
                None => file,
            };
            base.to_string()
        };
        let mut mains: std::collections::HashMap<String, usize> = Default::default();
        for (i, skill) in skills.iter().enumerate() {
            let is_mod =
                skill.type_name.contains("Modifier") || skill.type_name.contains("Transmuter");
            if !is_mod {
                mains.entry(stem(&skill.path)).or_insert(i);
            }
        }
        for i in 0..skills.len() {
            let is_mod = skills[i].type_name.contains("Modifier")
                || skills[i].type_name.contains("Transmuter");
            if is_mod && let Some(&m) = mains.get(&stem(&skills[i].path)) {
                let path = skills[i].path.clone();
                skills[m].modifiers.push(path);
            }
        }
        // The mastery bar itself is a skill: it has per-8-level stats and is
        // gated by the class's training record.
        let mastery = store
            .get(&training_path)
            .map(|rec| parse_skill(rec, store, vocab))
            .unwrap_or_else(|| Skill {
                path: training_path,
                type_name: "Skill_Mastery".into(),
                name: name.to_string(),
                tier: 0,
                mastery_req: 0,
                max_level: 50,
                ultimate: 50,
                links: vec![],
                modifiers: vec![],
                conversions: vec![],
                level_stats: vec![vec![]],
                pet_debuff: None,
                exclusive: false,
                rr_freezebound: false,
                cast_time_seconds: 0.0,
                charge_level: 0,
                pet_spawn: None,
                granted_attack: None,
                sub_skill: None,
                name_tag: None,
                clear_meta: ClearMeta::default(),
            });
        trees.push(ClassTree {
            id,
            name,
            mastery,
            skills,
        });
    }
    trees
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::Field;

    fn field(name: &str, values: Vec<FieldValue>) -> Field {
        Field {
            name: name.to_string(),
            values,
        }
    }

    fn record(path: &str, type_name: &str, fields: Vec<Field>) -> Record {
        Record {
            path: path.to_string(),
            type_name: type_name.to_string(),
            fields,
        }
    }

    #[test]
    fn toggle_classifier_covers_toggled_buff_and_shapeshift_types() {
        for t in [
            "Skill_BuffSelfToggled",
            "Skill_BuffRadiusToggled",
            "Skill_BuffAttackRadiusToggled",
            "Skill_Shapeshift",
        ] {
            assert!(is_toggle_skill(t), "{t} must classify as a toggle");
        }
        for t in [
            "Skill_Attack",
            "Skill_AttackProjectile",
            "Skill_OnHitAttackRadius",
            "Skill_Passive",
            "Skill_PassiveOnLifeBuffSelf",
            "Skill_Modifier",
            "Skill_Transmuter",
            "SkillSecondary_PetModifier",
            "Skill_BuffAttackRadiusDrop",
            "Skill_BuffSelfDuration",
            "Skill_TargetedSpawnPet",
        ] {
            assert!(!is_toggle_skill(t), "{t} must not classify as a toggle");
        }
    }

    #[test]
    fn cast_time_resolves_from_charge_time_then_special_animation_then_default() {
        let anim_def = record(
            "records/creatures/pc/anm_malepc.dbr",
            "CharAnimationTable",
            vec![
                field(
                    "unarmedSpecialAnimRef4",
                    vec![FieldValue::Str("FastThrow".to_string())],
                ),
                field(
                    "unarmedSpecialAnim4",
                    vec![FieldValue::Str(
                        "creatures/pc/anm/hero01_unarmed_throwfast_a01.anm".to_string(),
                    )],
                ),
                field("unarmedSpecialAnimSpeed4", vec![FieldValue::Float(1.1)]),
                field(
                    "unarmedSpellAttackAnim",
                    vec![FieldValue::Str(
                        "creatures/pc/anm/hero01_cast_slow.anm".to_string(),
                    )],
                ),
                field("unarmedSpellAttackAnimSpeed", vec![FieldValue::Float(1.2)]),
            ],
        );
        let store = Store {
            records: HashMap::from([(anim_def.path.clone(), anim_def)]),
            tags: HashMap::new(),
            // 19 frames / 30 fps, pre-normalized by the play speed.
            anim_durations: HashMap::from([
                ("FastThrow".to_string(), 19.0 / 30.0 / 1.1),
                (
                    crate::animations::DEFAULT_CAST_ANIM.to_string(),
                    19.0 / 30.0 / 1.2,
                ),
            ]),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();

        let charge = parse_skill(
            &record(
                "records/skills/playerclass01/cadence1.dbr",
                "Skill_Attack",
                vec![field("skillChargeTime", vec![FieldValue::Float(0.35)])],
            ),
            &store,
            &mut vocab,
        );
        assert!((charge.cast_time_seconds - 0.35).abs() < 1e-6);

        let special = parse_skill(
            &record(
                "records/skills/playerclass02/grenado1.dbr",
                "Skill_AttackProjectile",
                vec![field(
                    "skillSpecialAnimationName",
                    vec![FieldValue::Str("FastThrow".to_string())],
                )],
            ),
            &store,
            &mut vocab,
        );
        assert!((special.cast_time_seconds - 19.0 / 30.0 / 1.1).abs() < 1e-6);

        let plain = parse_skill(
            &record(
                "records/skills/playerclass02/flashbang1.dbr",
                "Skill_AttackProjectile",
                vec![],
            ),
            &store,
            &mut vocab,
        );
        assert!((plain.cast_time_seconds - 19.0 / 30.0 / 1.2).abs() < 1e-6);

        let instant = parse_skill(
            &record(
                "records/skills/playerclass01/fieldcommand1.dbr",
                "Skill_BuffSelfToggled",
                vec![field("instantCast", vec![FieldValue::UInt(1)])],
            ),
            &store,
            &mut vocab,
        );
        assert_eq!(instant.cast_time_seconds, 0.0);

        // Unknown animation reference falls back to the default; no animation
        // data at all yields zero.
        let unknown = parse_skill(
            &record(
                "records/skills/playerclass03/pox1.dbr",
                "Skill_AttackProjectile",
                vec![field(
                    "skillSpecialAnimationName",
                    vec![FieldValue::Str("NoSuchAnimation".to_string())],
                )],
            ),
            &store,
            &mut vocab,
        );
        assert!((unknown.cast_time_seconds - 19.0 / 30.0 / 1.2).abs() < 1e-6);

        let bare_store = Store {
            records: HashMap::new(),
            tags: HashMap::new(),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let no_data = parse_skill(
            &record(
                "records/skills/playerclass02/grenado1.dbr",
                "Skill_AttackProjectile",
                vec![],
            ),
            &bare_store,
            &mut vocab,
        );
        assert_eq!(no_data.cast_time_seconds, 0.0);
    }

    #[test]
    fn buff_wrapper_keeps_tree_identity_and_uses_linked_metadata_and_stats_once() {
        let wrapper_path = "records/skills/playerclass05/elementalinfusion1.dbr";
        let buff_path = "records/skills/playerclass05/elementalinfusion1_buff.dbr";
        let wrapper = record(
            wrapper_path,
            "Skill_BuffRadiusToggled",
            vec![
                field(
                    "buffSkillName",
                    vec![FieldValue::Str(buff_path.to_string())],
                ),
                // Wrapper numerics are activation mechanics, not a second
                // copy of the granted buff stats.
                field("characterLife", vec![FieldValue::Float(999.0)]),
            ],
        );
        let buff = record(
            buff_path,
            "SkillBuff_BuffRadius",
            vec![
                field(
                    "skillDisplayName",
                    vec![FieldValue::Str("skill_name".into())],
                ),
                field("skillTier", vec![FieldValue::UInt(1)]),
                field("skillMasteryLevelRequired", vec![FieldValue::UInt(0)]),
                field("skillMaxLevel", vec![FieldValue::UInt(12)]),
                field("skillUltimateLevel", vec![FieldValue::UInt(22)]),
                field(
                    "characterLife",
                    vec![FieldValue::Float(100.0), FieldValue::Float(200.0)],
                ),
            ],
        );
        let store = Store {
            records: HashMap::from([
                (wrapper_path.to_string(), wrapper.clone()),
                (buff_path.to_string(), buff),
            ]),
            tags: HashMap::from([("skill_name".to_string(), "Elemental Exchange".to_string())]),
            anim_durations: HashMap::new(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = StatVocab::new();
        let skill = parse_skill(&wrapper, &store, &mut vocab);

        assert_eq!(skill.path, wrapper_path);
        assert_eq!(skill.type_name, "Skill_BuffRadiusToggled");
        assert_eq!(skill.name, "Elemental Exchange");
        assert_eq!(skill.tier, 1);
        assert_eq!(skill.max_level, 12);
        assert_eq!(skill.ultimate, 22);
        assert!(
            skill
                .links
                .iter()
                .all(|(field, _)| field != "buffSkillName"),
            "the consumed implementation link must not be folded again"
        );
        let life = vocab.get("characterLife").unwrap();
        assert_eq!(skill.level_stats.len(), 2);
        assert_eq!(skill.level_stats[0], vec![(life, 100.0)]);
        assert_eq!(skill.level_stats[1], vec![(life, 200.0)]);
    }
}
