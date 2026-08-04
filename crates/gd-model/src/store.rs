use std::collections::HashMap;
use std::path::Path;

use gd_data::arc;
use gd_data::arz;
use gd_data::record::{Field, FieldValue, Record};
use gd_data::tags;

pub struct Store {
    /// Records keyed by their path (later expansion databases override base
    /// records; duplicates are counted).
    pub records: HashMap<String, Record>,
    /// Localization: tag key -> English text.
    pub tags: HashMap<String, String>,
    /// Cast-animation reference name -> base duration in seconds (see
    /// `crate::animations`). Empty when the player animation definition
    /// record or the animation archives are unavailable.
    pub anim_durations: HashMap<String, f32>,
    /// Number of duplicate record paths across databases.
    pub duplicate_paths: usize,
    /// Parse errors reported by the low-level parsers.
    pub parse_errors: usize,
}

pub fn load_store(game_dir: &Path) -> anyhow::Result<Store> {
    load_store_impl(game_dir, false)
}

/// Load a store for typed-model construction.
///
/// ARZ records contain a very large number of inherited numeric fields whose
/// scalar value is zero. Model extraction treats a missing scalar numeric field
/// exactly like zero, so dropping those fields after parsing substantially
/// reduces retained memory without changing model semantics. Multi-value arrays
/// are retained even when all-zero because their length can encode a level axis.
pub fn load_model_store(game_dir: &Path) -> anyhow::Result<Store> {
    load_store_impl(game_dir, true)
}

fn load_store_impl(game_dir: &Path, compact: bool) -> anyhow::Result<Store> {
    let arz_files = [
        game_dir.join("database/database.arz"),
        game_dir.join("gdx1/database/GDX1.arz"),
        game_dir.join("gdx2/database/GDX2.arz"),
        game_dir.join("gdx3/database/GDX3.arz"),
    ];
    let text_arcs = [
        game_dir.join("resources/Text_EN.arc"),
        game_dir.join("gdx1/resources/Text_EN.arc"),
        game_dir.join("gdx2/resources/Text_EN.arc"),
        game_dir.join("gdx3/resources/Text_EN.arc"),
    ];

    let mut store = Store {
        records: HashMap::new(),
        tags: HashMap::new(),
        anim_durations: HashMap::new(),
        duplicate_paths: 0,
        parse_errors: 0,
    };

    for (index, path) in arz_files.iter().enumerate() {
        if !path.is_file() {
            if index == 0 {
                return Err(anyhow::anyhow!(
                    "required base database is missing: {}",
                    path.display()
                ));
            }
            continue;
        }
        let raw =
            std::fs::read(path).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
        let mut db =
            arz::parse_arz(&raw).map_err(|e| anyhow::anyhow!("parsing {}: {e}", path.display()))?;
        store.parse_errors += db.stats.errors.len();
        for mut r in db.records.drain(..) {
            if compact {
                r.fields.retain(field_has_model_value);
            }
            if store.records.insert(r.path.clone(), r).is_some() {
                store.duplicate_paths += 1;
            }
        }
    }

    for (index, path) in text_arcs.iter().enumerate() {
        if !path.is_file() {
            if index == 0 {
                return Err(anyhow::anyhow!(
                    "required base localization archive is missing: {}",
                    path.display()
                ));
            }
            continue;
        }
        let raw =
            std::fs::read(path).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
        let archive =
            arc::parse_arc(&raw).map_err(|e| anyhow::anyhow!("parsing {}: {e}", path.display()))?;
        for entry in &archive.entries {
            if entry.name.to_ascii_lowercase().ends_with(".txt") {
                let content = String::from_utf8_lossy(&entry.data);
                for (key, value) in tags::parse_tags(&content) {
                    store.tags.insert(key, value);
                }
            }
        }
    }

    // Cast-animation durations for skill records that name one (see
    // `crate::animations`); missing data degrades to an empty table.
    store.anim_durations = crate::animations::build_animation_table(&store.records, game_dir);

    Ok(store)
}

fn field_has_model_value(field: &Field) -> bool {
    matches!(
        field.name.as_str(),
        "characterLife"
            | "characterMana"
            | "characterOffensiveAbility"
            | "characterDefensiveAbility"
            | "characterStrength"
            | "characterDexterity"
            | "characterIntelligence"
            | "defensiveAbsorption"
            | "characterLifeRegen"
            | "characterManaRegen"
    ) || field.values.len() > 1
        || field.values.iter().any(|value| match value {
            FieldValue::Float(value) => *value != 0.0,
            FieldValue::UInt(value) => *value != 0,
            FieldValue::Str(_) => true,
        })
}

impl Store {
    pub fn get(&self, path: &str) -> Option<&Record> {
        self.records.get(path)
    }

    /// Numeric values of a named field on a record (floats and ints).
    pub fn floats(&self, path: &str, name: &str) -> Option<Vec<f32>> {
        let rec = self.records.get(path)?;
        Some(
            rec.fields
                .iter()
                .find(|f| f.name == name)?
                .values
                .iter()
                .filter_map(|v| match v {
                    FieldValue::Float(f) => Some(*f),
                    FieldValue::UInt(u) => Some(*u as f32),
                    FieldValue::Str(_) => None,
                })
                .collect(),
        )
    }

    /// First numeric value of a field.
    pub fn float(&self, path: &str, name: &str) -> Option<f32> {
        self.floats(path, name)?.into_iter().next()
    }

    /// String value of a named field.
    pub fn string(&self, path: &str, name: &str) -> Option<&str> {
        let rec = self.records.get(path)?;
        rec.fields
            .iter()
            .find(|f| f.name == name)?
            .values
            .iter()
            .find_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            })
    }

    /// All fields of a record, as (name, numeric values) pairs, in order.
    pub fn numeric_fields<'a>(&'a self, path: &'a str) -> Option<Vec<(&'a str, Vec<f32>)>> {
        let rec = self.records.get(path)?;
        Some(
            rec.fields
                .iter()
                .map(|f| {
                    let values: Vec<f32> = f
                        .values
                        .iter()
                        .filter_map(|v| match v {
                            FieldValue::Float(x) => Some(*x),
                            FieldValue::UInt(u) => Some(*u as f32),
                            FieldValue::Str(_) => None,
                        })
                        .collect();
                    (f.name.as_str(), values)
                })
                .collect(),
        )
    }

    /// Resolve a name tag (`tagXxx`) through the localization map.
    pub fn display_name(&self, tag: &str) -> Option<&str> {
        self.tags.get(tag).map(|s| s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, values: Vec<FieldValue>) -> Field {
        Field {
            name: name.to_string(),
            values,
        }
    }

    #[test]
    fn model_compaction_preserves_array_shape_and_base_stats() {
        assert!(!field_has_model_value(&field(
            "unusedScalar",
            vec![FieldValue::Float(0.0)]
        )));
        assert!(field_has_model_value(&field(
            "levelAxis",
            vec![FieldValue::Float(0.0), FieldValue::Float(0.0)]
        )));
        assert!(field_has_model_value(&field(
            "defensiveAbsorption",
            vec![FieldValue::Float(0.0)]
        )));
        assert!(field_has_model_value(&field(
            "recordLink",
            vec![FieldValue::Str(String::new())]
        )));
    }
}
