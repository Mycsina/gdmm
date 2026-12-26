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
    // Class ids: Grim Dawn's classInfo encodes 0, 1, or 2 masteries:
    // - ""                        -> [0, 0] (no mastery chosen yet)
    // - "tagSkillClassNameNN"     -> [NN, 0] (single mastery)
    // - "tagSkillClassNameNNMM"   -> [NN, MM] (two distinct masteries)
    let (class_a, class_b) = if character.class_info.is_empty() {
        (0u8, 0u8)
    } else if let Some(digits) = character.class_info.strip_prefix("tagSkillClassName") {
        match digits.len() {
            2 => {
                let a = digits
                    .parse::<u8>()
                    .with_context(|| format!("bad class id in {:?}", character.class_info))?;
                if a == 0 {
                    bail!(
                        "classInfo {:?} has invalid mastery id 0",
                        character.class_info
                    );
                }
                (a, 0u8)
            }
            4 => {
                let a = digits[0..2]
                    .parse::<u8>()
                    .with_context(|| format!("bad class id in {:?}", character.class_info))?;
                let b = digits[2..4]
                    .parse::<u8>()
                    .with_context(|| format!("bad class id in {:?}", character.class_info))?;
                if a == 0 || b == 0 || a == b {
                    bail!(
                        "classInfo {:?} does not name two distinct masteries",
                        character.class_info
                    );
                }
                (a, b)
            }
            _ => bail!(
                "cannot decode classInfo {:?} (expected empty, tagSkillClassNameNN, or tagSkillClassNameNNMM)",
                character.class_info
            ),
        }
    } else {
        bail!(
            "cannot decode classInfo {:?} (expected empty, tagSkillClassNameNN, or tagSkillClassNameNNMM)",
            character.class_info
        );
    };

    // The save also records the attacks granted by a learned shapeshift.
    // Their ranks come from the form and cost no separate hard points.
    let granted_skills: std::collections::HashSet<&str> = character
        .skills
        .iter()
        .filter(|skill| skill.level > 0 && !skill.locked)
        .filter_map(|skill| items.grants.shapeshift_attacks.get(&skill.name))
        .flatten()
        .map(String::as_str)
        .collect();
    let mut mastery = [0u16; 2];
    let mut mastery_seen = [false; 2];
    let mut skills = serde_json::Map::new();
    let mut devotion_stars: Vec<serde_json::Value> = Vec::new();
    for skill in &character.skills {
        if skill.level == 0 || granted_skills.contains(&skill.name.as_str()) {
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
            let index = if class_a != 0 && class_id == class_a {
                Some(0)
            } else if class_b != 0 && class_id == class_b {
                Some(1)
            } else {
                None
            };
            if let Some(index) = index {
                if mastery_seen[index] || skill.level > u32::from(gd_model::validation::MASTERY_CAP)
                {
                    bail!("invalid or duplicate mastery allocation {:?}", skill.name);
                }
                mastery_seen[index] = true;
                mastery[index] = skill.level as u16;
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
            if skills
                .insert(skill.name.clone(), serde_json::Value::from(skill.level))
                .is_some()
            {
                bail!("duplicate skill allocation {:?}", skill.name);
            }
        }
    }

    // Attributes: the save stores final values; allocated points are
    // (value - 50) / 8.
    const ATTRIBUTE_BASE: f32 = 50.0;
    const ATTRIBUTE_PER_POINT: f32 = 8.0;
    let attr = |v: f32| -> Result<u16> {
        let points = ((v - ATTRIBUTE_BASE) / ATTRIBUTE_PER_POINT).round();
        if !v.is_finite() || points < 0.0 || points > u16::MAX as f32 {
            bail!("invalid saved attribute value {v}");
        }
        let represented = ATTRIBUTE_BASE + ATTRIBUTE_PER_POINT * points;
        let tolerance = f32::EPSILON * v.abs().max(ATTRIBUTE_BASE) * 4.0;
        if (v - represented).abs() > tolerance {
            bail!("saved attribute value {v} does not represent a whole allocation");
        }
        Ok(points as u16)
    };
    let attributes = [
        attr(character.physique)?,
        attr(character.cunning)?,
        attr(character.spirit)?,
    ];
    let skill_spend = skills
        .values()
        .try_fold(
            mastery.iter().map(|&p| u32::from(p)).sum::<u32>(),
            |sum, value| sum.checked_add(value.as_u64().and_then(|n| u32::try_from(n).ok())?),
        )
        .ok_or_else(|| anyhow::anyhow!("saved skill allocation overflows"))?;
    let skill_budget = skill_spend
        .checked_add(character.skill_points_unspent)
        .ok_or_else(|| anyhow::anyhow!("saved skill budget overflows"))?;
    let attribute_spend = attributes.iter().map(|&p| u32::from(p)).sum::<u32>();
    let attribute_budget = attribute_spend
        .checked_add(character.attribute_points_unspent)
        .ok_or_else(|| anyhow::anyhow!("saved attribute budget overflows"))?;
    let devotion_spend = character
        .devotion_points_unlocked
        .checked_sub(character.devotion_points_unspent)
        .ok_or_else(|| anyhow::anyhow!("saved unspent devotion points exceed unlocked points"))?;
    let budgets = gd_model::build_spec::PointBudgets {
        skills: skill_budget,
        attributes: attribute_budget,
        devotions: character.devotion_points_unlocked,
    };
    budgets
        .validate_for_level(character.level)
        .map_err(anyhow::Error::msg)?;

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

    let classes_json: Vec<u8> = [class_a, class_b]
        .into_iter()
        .filter(|&id| id != 0)
        .collect();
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
        "classes": classes_json,
        "mastery": mastery,
        "attributes": attributes,
        "skills": skills,
        "devotion_stars": devotion_stars,
        "devotion_points_spent": devotion_spend,
        "point_budgets": {"skills": skill_budget, "attributes": attribute_budget, "devotions": character.devotion_points_unlocked},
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
    }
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
    .context("validating imported character")?;
    Ok(SaveImport {
        character,
        spec,
        data_fingerprint: fingerprint,
        game_version: model.store.provenance.game_version.clone(),
    })
}

#[cfg(test)]
mod point_budget_tests {
    use super::*;
    use gd_model::save::{SaveCharacter, SaveSkill};

    fn skill(name: &str, level: u32) -> SaveSkill {
        SaveSkill {
            name: name.into(),
            level,
            enabled: true,
            locked: false,
            devotion_level: 0,
            active: 0,
        }
    }

    fn character() -> SaveCharacter {
        SaveCharacter {
            class_info: "tagSkillClassName0205".into(),
            level: 42,
            physique: 130.0,
            cunning: 74.0,
            spirit: 50.0,
            attribute_points_unspent: 4,
            skill_points_unspent: 7,
            devotion_points_unlocked: 12,
            devotion_points_unspent: 3,
            skills: vec![
                skill(
                    "records/skills/playerclass02/_classtraining_class02.dbr",
                    20,
                ),
                skill("records/skills/playerclass02/example.dbr", 4),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn zero_masteries_imports_cleanly() {
        let mut c = character();
        c.name = "Avery".into();
        c.class_info.clear();
        c.skills.clear();
        let spec = character_spec(&c, &Default::default(), Path::new("save"), "", "").unwrap();
        assert_eq!(spec["classes"], serde_json::json!([]));
        assert_eq!(spec["mastery"], serde_json::json!([0, 0]));
    }

    #[test]
    fn one_mastery_imports_cleanly_and_invalid_class_zero_is_rejected() {
        let mut c = character();
        c.name = "Avery".into();
        c.class_info = "tagSkillClassName02".into();
        let spec = character_spec(&c, &Default::default(), Path::new("save"), "", "").unwrap();
        assert_eq!(spec["classes"], serde_json::json!([2]));
        assert_eq!(spec["mastery"], serde_json::json!([20, 0]));

        c.class_info = "tagSkillClassName00".into();
        let error = character_spec(&c, &Default::default(), Path::new("save"), "", "").unwrap_err();
        assert!(error.to_string().contains("invalid mastery id 0"));
    }

    #[test]
    fn save_resources_include_allocations_and_unspent_banks() {
        let spec =
            character_spec(&character(), &Default::default(), Path::new("save"), "", "").unwrap();
        assert_eq!(spec["point_budgets"]["skills"], 31);
        assert_eq!(spec["point_budgets"]["attributes"], 17);
        assert_eq!(spec["point_budgets"]["devotions"], 12);
        assert_eq!(spec["devotion_points_spent"], 9);
        let mut c = character();
        c.physique = f32::from_bits(130.0_f32.to_bits() + 1);
        assert!(character_spec(&c, &Default::default(), Path::new("save"), "", "").is_ok());
    }

    #[test]
    fn shapeshift_attacks_do_not_spend_points() {
        let mut c = character();
        let form = "records/skills/playerclass02/example.dbr";
        let claw = "records/skills/playerclass02/form_claw.dbr";
        let charge = "records/skills/playerclass02/form_charge.dbr";
        c.skills.extend([skill(claw, 4), skill(charge, 4)]);
        let mut db = gd_model::items::ItemDb::default();
        db.grants
            .shapeshift_attacks
            .insert(form.into(), vec![claw.into(), charge.into()]);

        let spec = character_spec(&c, &db, Path::new("save"), "", "").unwrap();
        assert_eq!(spec["point_budgets"]["skills"], 31);
        assert_eq!(spec["skills"], serde_json::json!({ (form): 4 }));
    }

    #[test]
    fn inconsistent_or_overflowing_save_counters_are_rejected() {
        let mut c = character();
        c.devotion_points_unspent = 13;
        assert!(character_spec(&c, &Default::default(), Path::new("save"), "", "").is_err());
        c = character();
        c.skill_points_unspent = u32::MAX;
        assert!(character_spec(&c, &Default::default(), Path::new("save"), "", "").is_err());
        c = character();
        c.skills[0].level = 51;
        assert!(character_spec(&c, &Default::default(), Path::new("save"), "", "").is_err());
        for value in [49.9, 58.1, 50.0 + 8.0 * 65536.0, f32::NAN, f32::INFINITY] {
            c = character();
            c.physique = value;
            assert!(character_spec(&c, &Default::default(), Path::new("save"), "", "").is_err());
        }
    }
}
