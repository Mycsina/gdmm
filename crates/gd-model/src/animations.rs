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

    fn record(path: &str, fields: Vec<Field>) -> Record {
        Record {
            path: path.to_string(),
            type_name: String::new(),
            fields,
        }
    }

    fn anm_bytes(frames: u32, fps: u32) -> Vec<u8> {
        let mut data = vec![0u8; 32];
        data[..4].copy_from_slice(b"ANM\x02");
        data[4..8].copy_from_slice(&56u32.to_le_bytes());
        data[8..12].copy_from_slice(&frames.to_le_bytes());
        data[12..16].copy_from_slice(&fps.to_le_bytes());
        data
    }

    /// Minimal ARC v3 with stored (uncompressed) files, mirroring the real
    /// archives' layout closely enough for the index reader.
    fn arc_with_files(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut names = Vec::new();
        for (name, _) in files {
            names.extend_from_slice(name.as_bytes());
            names.push(0);
        }
        let mut toc = Vec::new();
        for (i, (_, payload)) in files.iter().enumerate() {
            let mut e = [0u8; 44];
            e[0..4].copy_from_slice(&1u32.to_le_bytes());
            e[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            e[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            e[28..32].copy_from_slice(&1u32.to_le_bytes());
            e[32..36].copy_from_slice(&(i as u32).to_le_bytes());
            toc.extend_from_slice(&e);
        }
        let rec_offset = 28usize;
        let rec_size = files.len() * 12;
        let data_base = rec_offset + rec_size + names.len() + toc.len();
        let mut out = Vec::new();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        out.extend_from_slice(&(rec_size as u32).to_le_bytes());
        out.extend_from_slice(&(names.len() as u32).to_le_bytes());
        out.extend_from_slice(&(rec_offset as u32).to_le_bytes());
        let mut body_off = data_base;
        for (_, payload) in files {
            out.extend_from_slice(&(body_off as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            body_off += payload.len();
        }
        out.extend_from_slice(&names);
        out.extend_from_slice(&toc);
        for (_, payload) in files {
            out.extend_from_slice(payload);
        }
        assert_eq!(
            out.len(),
            data_base + files.iter().map(|(_, p)| p.len()).sum::<usize>()
        );
        out
    }

    fn temp_game_dir(tag: &str, arc: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("gdmm-anim-tests").join(tag);
        std::fs::create_dir_all(dir.join("resources")).unwrap();
        std::fs::write(dir.join("resources/Creatures.arc"), arc).unwrap();
        dir
    }

    #[test]
    fn table_resolves_special_animation_refs_and_speeds() {
        let throwfast = anm_bytes(19, 30);
        let cast_slow = anm_bytes(19, 30);
        let dir = temp_game_dir(
            "special",
            &arc_with_files(&[
                ("pc/anm/hero01_unarmed_throwfast_a01.anm", &throwfast),
                ("pc/anm/hero01_cast_slow.anm", &cast_slow),
            ]),
        );

        // The record stores virtual "creatures/pc/anm/..." paths; the
        // archives index them without the "creatures/" prefix.
        let anim_def = record(
            ANIM_DEF_RECORD,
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
        let records = HashMap::from([(ANIM_DEF_RECORD.to_string(), anim_def)]);
        let table = build_animation_table(&records, &dir);

        // FastThrow: 19 frames / 30 fps / speed 1.1.
        let fast_throw = table.get("FastThrow").expect("FastThrow duration present");
        assert!((fast_throw - 19.0 / 30.0 / 1.1).abs() < 1e-6);
        // Default spell cast: 19 frames / 30 fps / speed 1.2.
        let default_cast = table.get(DEFAULT_CAST_ANIM).expect("default cast present");
        assert!((default_cast - 19.0 / 30.0 / 1.2).abs() < 1e-6);
    }

    #[test]
    fn missing_animation_def_or_archive_yields_empty_table() {
        let records = HashMap::new();
        let table = build_animation_table(&records, Path::new("/nonexistent"));
        assert!(table.is_empty());

        let anim_def = record(
            ANIM_DEF_RECORD,
            vec![field(
                "unarmedSpecialAnimRef4",
                vec![FieldValue::Str("FastThrow".to_string())],
            )],
        );
        let records = HashMap::from([(ANIM_DEF_RECORD.to_string(), anim_def)]);
        let table = build_animation_table(&records, Path::new("/nonexistent"));
        assert!(table.is_empty());
    }
}
