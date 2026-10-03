use anyhow::{Context, Result, bail};
use std::path::Path;

use crate::{LoadedModel, SaveImport};

pub fn character_spec(
    character: &gd_model::save::SaveCharacter,
    items: &gd_model::items::ItemDb,
    save_path: &std::path::Path,
    fingerprint: &str,
    game_version: &str,
) -> Result<serde_json::Value> {
    // Class ids: the classInfo string encodes the two masteries as decimal
    // digits, e.g. "tagSkillClassName0205" = classes 02 and 05.
    let class_info = character.class_info.trim_start_matches("tagSkillClassName");
    if class_info.len() != 4 {
        bail!(
            "cannot decode classInfo {:?} (expected tagSkillClassNameNNMM)",
            character.class_info
        );
    }
    let class_a = class_info[0..2]
        .parse::<u8>()
        .with_context(|| format!("bad class id in {:?}", character.class_info))?;
    let class_b = class_info[2..4]
        .parse::<u8>()
        .with_context(|| format!("bad class id in {:?}", character.class_info))?;
    if class_a == 0 || class_b == 0 || class_a == class_b {
        bail!(
            "classInfo {:?} does not name two distinct masteries",
            character.class_info
        );
    }

    let mut mastery = [0u16; 2];
    let mut skills = serde_json::Map::new();
    let mut devotion_stars: Vec<serde_json::Value> = Vec::new();
    for skill in &character.skills {
        if skill.level == 0 {
            continue;
        }
        // Locked skills (skills block v8, e.g. potion modifiers) are not
        // shown to the player and have no place in the build spec.
        if skill.locked {
            continue;
        }
        // Mastery points live on the class training records
        // (`records/skills/playerclassNN/_classtraining_classNN.dbr`); the
        // positional slot is the position of that class in the build.
        if let Some(rest) = skill.name.strip_prefix("records/skills/playerclass")
            && let Some(digits) = rest.split('/').next()
            && let Ok(class_id) = digits.parse::<u8>()
            && skill.name.contains("_classtraining_")
        {
            if class_id == class_a {
                mastery[0] = skill
                    .level
                    .min(u32::from(gd_model::validation::MASTERY_CAP))
                    as u16;
            } else if class_id == class_b {
                mastery[1] = skill
                    .level
                    .min(u32::from(gd_model::validation::MASTERY_CAP))
                    as u16;
            }
            continue;
        }
        if skill.name.contains("/devotion/") {
            devotion_stars.push(serde_json::Value::from(skill.name.clone()));
        } else if !skill.name.is_empty()
            && !skill.name.starts_with("records/skills/default/")
            // Item-granted skills (v8 potion modifiers and the like) are
            // never player-allocated; the evaluator sources item skills
            // from the gear.
            && !skill.name.starts_with("records/skills/itemskills")
        {
            skills.insert(skill.name.clone(), serde_json::Value::from(skill.level));
        }
    }

    // Attributes: the save stores final values; allocated points are
    // (value - 50) / 8.
    let attr = |v: f32| -> u16 { ((v - 50.0) / 8.0).round().max(0.0) as u16 };
    let attributes = [
        attr(character.physique),
        attr(character.cunning),
        attr(character.spirit),
    ];

    let mut gear = serde_json::Map::new();
    for (slot, entry) in gd_model::save::SAVE_SLOT_ORDER
        .iter()
        .zip(character.equipment.iter())
    {
        if !entry.used || entry.item.base_name.is_empty() {
            continue;
        }
        let choice = gear_choice(entry, items, slot)?;
        gear.insert((*slot).to_string(), choice);
    }
    for (index, entry) in character.weapons1.iter().enumerate() {
        if !entry.used || entry.item.base_name.is_empty() {
            continue;
        }
        let slot = if index == 0 { "Main Hand" } else { "Off Hand" };
        let choice = gear_choice(entry, items, slot)?;
        gear.insert(slot.to_string(), choice);
    }

    // The save does not record which skill is the main attack, so the
    // imported spec leaves `main_skill` unset unless `--main-skill`
    // resolves one; the user pins it (or the sheet comparison runs without
    // a DPS number).
    Ok(serde_json::json!({
        "level": character.level,
        "source": {
            "import_save": save_path.display().to_string(),
            "character": character.name,
            "level": character.level,
            "hardcore": character.hardcore,
            "data_fingerprint": fingerprint,
            "game_version": game_version,
        },
        "classes": [class_a, class_b],
        "mastery": mastery,
        "attributes": attributes,
        "skills": skills,
        "devotion_stars": devotion_stars,
        "devotion_points_spent": character.devotion_points_unlocked.min(55),
        "gear": gear,
        "rolls": gear_rolls(character),
    }))
}

fn gear_choice(
    entry: &gd_model::save::SaveEquipmentSlot,
    items: &gd_model::items::ItemDb,
    _slot: &str,
) -> Result<serde_json::Value> {
    let item = &entry.item;
    let mut choice = serde_json::Map::new();
    macro_rules! put {
        ($key:expr, $path:expr, $dbs:expr) => {{
            let path: &str = $path;
            if !path.is_empty() {
                if $dbs.iter().any(|db| db.iter().any(|it| it.path == path)) {
                    choice.insert($key.to_string(), serde_json::Value::from(path));
                } else {
                    choice.insert(
                        $key.to_string(),
                        serde_json::Value::from(format!("UNRESOLVED:{path}")),
                    );
                }
            }
        }};
    }
    put!("item", item.base_name.as_str(), &[&items.items]);
    put!("prefix", item.prefix_name.as_str(), &[&items.prefixes]);
    put!("suffix", item.suffix_name.as_str(), &[&items.suffixes]);
    if !item.ascended_name.is_empty() {
        let value = if gd_model::items::affix_ascended_tier(items, &item.ascended_name).is_some() {
            item.ascended_name.clone()
        } else {
            format!("UNRESOLVED:{}", item.ascended_name)
        };
        choice.insert("ascended".to_string(), serde_json::Value::from(value));
    }
    put!(
        "component",
        item.component_name.as_str(),
        &[&items.components]
    );
    put!("augment", item.augment_name.as_str(), &[&items.augments]);
    if !item.relic_bonus.is_empty() {
        put!(
            "relic_bonus",
            item.relic_bonus.as_str(),
            &[&items.relic_bonuses]
        );
    }
    if !item.unknown2.is_empty() {
        choice.insert(
            "unknown2".to_string(),
            serde_json::Value::from(item.unknown2.clone()),
        );
    }
    Ok(serde_json::Value::Object(choice))
}

/// Per-slot roll seeds: the save stores the item, component, and augment
/// seeds of every equipped piece. These identify the exact roll instances for
/// the seed reconstruction; until then the spec evaluates at nominal.
fn gear_rolls(character: &gd_model::save::SaveCharacter) -> serde_json::Value {
    let mut rolls = serde_json::Map::new();
    let mut add = |slot: &str, entry: &gd_model::save::SaveEquipmentSlot| {
        if !entry.used || entry.item.base_name.is_empty() {
            return;
        }
        rolls.insert(
            slot.to_string(),
            serde_json::json!({
                "item_seed": entry.item.seed,
                "component_seed": entry.item.component_seed,
                "augment_seed": entry.item.augment_seed,
                "seed_rerolls": entry.item.seed_rerolls,
                "affix_rerolls": entry.item.affix_rerolls,
            }),
        );
    };
    for (slot, entry) in gd_model::save::SAVE_SLOT_ORDER
        .iter()
        .zip(character.equipment.iter())
    {
        add(slot, entry);
    }
    for (index, entry) in character.weapons1.iter().enumerate() {
        add(if index == 0 { "Main Hand" } else { "Off Hand" }, entry);
    }
    serde_json::Value::Object(rolls)
}

/// Parse a save and convert it to the CLI-compatible build-spec contract.
pub fn import_save_spec(
    model: &LoadedModel,
    data: &[u8],
    source_path: &Path,
    main_skill: Option<&str>,
) -> Result<SaveImport> {
    let character = crate::parse_save(data)?;
    let fingerprint = model.store.provenance.fingerprint();
    let resolved_main = main_skill
        .map(|fragment| {
            model
                .trees
                .iter()
                .flat_map(|tree| tree.skills.iter())
                .chain(model.items.grants.skills.values())
                .chain(model.items.native_default_attack.iter())
                .find(|skill| {
                    skill.path == fragment
                        || skill
                            .name
                            .to_ascii_lowercase()
                            .contains(&fragment.to_ascii_lowercase())
                })
                .map(|skill| skill.path.clone())
                .ok_or_else(|| anyhow::anyhow!("--main-skill: no skill matches {fragment:?}"))
        })
        .transpose()?;
    let mut spec = character_spec(
        &character,
        &model.items,
        source_path,
        &fingerprint,
        &model.store.provenance.game_version,
    )?;
    if let Some(path) = resolved_main {
        spec.as_object_mut()
            .expect("character_spec returns an object")
            .insert("main_skill".into(), serde_json::Value::from(path));
        let mut vocab = model.vocab.clone();
        let mut trees = model.trees.clone();
        crate::parse_build_spec(
            &spec,
            &model.store,
            &mut vocab,
            &mut trees,
            &model.items,
            &model.devotions,
        )
        .context("validating imported main action")?;
    }
    Ok(SaveImport {
        character,
        spec,
        data_fingerprint: fingerprint,
        game_version: model.store.provenance.game_version.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::character_spec;

    #[test]
    fn canonical_level_matches_decoded_save_metadata() {
        let character = gd_model::save::SaveCharacter {
            class_info: "tagSkillClassName0205".into(),
            level: 33,
            ..Default::default()
        };
        let spec = character_spec(
            &character,
            &gd_model::items::ItemDb::default(),
            std::path::Path::new("read-only.player.gdc"),
            "fingerprint",
            "game-version",
        )
        .unwrap();
        assert_eq!(spec["level"], 33);
        assert_eq!(spec["source"]["level"], 33);
    }
}
