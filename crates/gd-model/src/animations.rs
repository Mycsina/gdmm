use std::collections::HashMap;
use std::path::Path;

use gd_data::anm;
use gd_data::arc::ArcIndex;
use gd_data::record::{FieldValue, Record};

/// Key in [`crate::store::Store::anim_durations`] for the default spell-cast
/// animation, used when a skill names no special cast animation.
pub const DEFAULT_CAST_ANIM: &str = "__default_spell_attack";

/// The player character's animation definition record (male variant).
const ANIM_DEF_RECORD: &str = "records/creatures/pc/anm_malepc.dbr";

/// Animation archives in load order (later databases override earlier ones).
const CREATURES_ARCS: &[&str] = &[
    "resources/Creatures.arc",
    "gdx1/resources/Creatures.arc",
    "gdx2/resources/Creatures.arc",
    "gdx3/resources/Creatures.arc",
];

/// Build the map of cast-animation reference name -> base duration in
/// seconds for the player character's cast animations.
///
/// Skill records name their cast animation via `skillSpecialAnimationName`
/// (e.g. "FastThrow" for Grenado); the player animation definition record
/// resolves that reference to an `.anm` file and a play speed; the `.anm`
/// header supplies frames and frame rate. The unarmed animation set is used
/// as the canonical player set — the engine's fallback for any skill without
/// a weapon-specific entry, and the set whose durations differ least across
/// weapon types.
///
/// Returns an empty map when the animation definition record or the archives
/// are missing; callers then fall back to a zero cast time.
pub fn build_animation_table(
    records: &HashMap<String, Record>,
    game_dir: &Path,
) -> HashMap<String, f32> {
    let mut table = HashMap::new();
    let Some(anim_def) = records.get(ANIM_DEF_RECORD) else {
        return table;
    };

    let fields = |name: &str| -> Option<&[FieldValue]> {
        anim_def
            .fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.values.as_slice())
    };
    let string = |name: &str| -> Option<&str> {
        fields(name).and_then(|values| {
            values.iter().find_map(|v| match v {
                FieldValue::Str(s) if !s.is_empty() => Some(s.as_str()),
                _ => None,
            })
        })
    };
    let float = |name: &str| -> f32 {
        fields(name)
            .and_then(|values| {
                values.iter().find_map(|v| match v {
                    FieldValue::Float(x) => Some(*x),
                    FieldValue::UInt(u) => Some(*u as f32),
                    _ => None,
                })
            })
            .unwrap_or(0.0)
    };

    let mut anim_files: HashMap<String, (String, f32)> = HashMap::new();
    for i in 1..=64 {
        let Some(reference) = string(&format!("unarmedSpecialAnimRef{i}")) else {
            continue;
        };
        if let Some(file) = string(&format!("unarmedSpecialAnim{i}")) {
            let speed = float(&format!("unarmedSpecialAnimSpeed{i}"));
            if speed > 0.0 {
                anim_files.insert(reference.to_string(), (file.to_string(), speed));
            }
        }
    }
    if let Some(file) = string("unarmedSpellAttackAnim") {
        let speed = float("unarmedSpellAttackAnimSpeed");
        if speed > 0.0 {
            anim_files.insert(DEFAULT_CAST_ANIM.to_string(), (file.to_string(), speed));
        }
    }
    if anim_files.is_empty() {
        return table;
    }

    let archives: Vec<ArcIndex> = CREATURES_ARCS
        .iter()
        .filter_map(|rel| ArcIndex::open(&game_dir.join(rel)).ok())
        .collect();
    if archives.is_empty() {
        return table;
    }

    // The animation definition record stores virtual paths
    // ("creatures/pc/anm/..."), while the archives index them without the
    // "creatures/" prefix ("pc/anm/...").
    let archive_name = |file: &str| file.strip_prefix("creatures/").unwrap_or(file).to_string();

    for (reference, (file, speed)) in &anim_files {
        let key = archive_name(file);
        let duration = archives
            .iter()
            .find(|a| a.contains(&key))
            .and_then(|a| a.get(&key).ok())
            .and_then(|data| anm::parse_anm_header(&data).ok())
            .map(|header| header.duration_seconds() / speed);
        if let Some(duration) = duration {
            table.insert(reference.clone(), duration);
        }
    }
    table
}
