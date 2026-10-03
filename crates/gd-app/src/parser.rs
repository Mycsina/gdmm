use anyhow::{Context, Result, bail};

pub fn parse_class(store: &gd_model::store::Store, arg: &str) -> Result<u8> {
    if let Ok(id) = arg.parse::<u8>()
        && (1..=10).contains(&id)
    {
        return Ok(id);
    }
    let lower = arg.to_ascii_lowercase();
    for id in 1..=10u8 {
        let tag = format!("tagSkillClassName{id:02}");
        if let Some(name) = store.display_name(&tag)
            && (name.to_ascii_lowercase() == lower || name.to_ascii_lowercase().starts_with(&lower))
        {
            return Ok(id);
        }
    }
    bail!("unknown class {arg:?} (use 1-10 or a name like Soldier)")
}

/// Parse a build spec's `classes` field: exactly two entries, each a valid
/// class name or id. Fails instead of silently falling back to a default class
/// or panicking on a short/empty array.
pub fn parse_classes(spec: &serde_json::Value, store: &gd_model::store::Store) -> Result<[u8; 2]> {
    if spec.get("classes").is_none() {
        return Ok([2, 5]);
    }
    let arr = spec["classes"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"classes\" must be an array of exactly 2 class names or ids")
    })?;
    if arr.len() != 2 {
        bail!(
            "build spec \"classes\" must have exactly 2 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u8; 2];
    for (i, v) in arr.iter().enumerate() {
        let arg = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => bail!("classes[{i}] must be a class name or id, got {v}"),
        };
        out[i] =
            parse_class(store, &arg).with_context(|| format!("bad build spec classes[{i}]"))?;
    }
    if out[0] == out[1] {
        bail!("build spec classes must be two distinct masteries");
    }
    Ok(out)
}

pub fn parse_mastery(spec: &serde_json::Value) -> Result<[u16; 2]> {
    if spec.get("mastery").is_none() {
        return Ok([50, 50]);
    }
    let arr = spec["mastery"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"mastery\" must be an array of 2 mastery points")
    })?;
    if arr.len() != 2 {
        bail!(
            "build spec \"mastery\" must have exactly 2 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u16; 2];
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("mastery[{i}] must be a number, got {v}"))?;
        if n.fract() != 0.0 || !(0.0..=50.0).contains(&n) {
            bail!("mastery[{i}] = {n} must be an integer in 0-50");
        }
        out[i] = n as u16;
    }
    Ok(out)
}

fn parse_build_level(spec: &serde_json::Value) -> Result<u32> {
    let Some(value) = spec.get("level") else {
        if spec
            .get("source")
            .and_then(|source| source.get("level"))
            .is_some()
        {
            bail!(
                "build spec has only source.level; re-import the save or add an explicit top-level level"
            )
        }
        return Ok(100);
    };
    let level = value
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("build spec level must be an integer from 1 to 100"))?;
    if !(1..=100).contains(&level) {
        bail!("build spec level {level} must be in 1-100");
    }
    Ok(level as u32)
}

pub fn parse_attributes(spec: &serde_json::Value) -> Result<[u16; 3]> {
    let level = parse_build_level(spec)?;
    if spec.get("attributes").is_none() {
        return Ok([0, 0, 0]);
    }
    let arr = spec["attributes"].as_array().ok_or_else(|| {
        anyhow::anyhow!("build spec \"attributes\" must be an array of 3 attribute points")
    })?;
    if arr.len() != 3 {
        bail!(
            "build spec \"attributes\" must have exactly 3 entries, got {}",
            arr.len()
        );
    }
    let mut out = [0u16; 3];
    let mut total = 0u64;
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("attributes[{i}] must be a number, got {v}"))?;
        if n.fract() != 0.0 || n < 0.0 {
            bail!("attributes[{i}] = {n} must be a non-negative integer");
        }
        out[i] = n as u16;
        total += n as u64;
    }
    let budget = gd_model::charsheet::attribute_points_total(level) as u64;
    if total > budget {
        bail!(
            "build spec \"attributes\" sum {total} exceeds the {budget} attribute points available at level {}",
            level
        );
    }
    Ok(out)
}

pub fn optional_f32(spec: &serde_json::Value, key: &str) -> Result<f32> {
    match spec.get(key) {
        None => Ok(0.0),
        Some(value) => value
            .as_f64()
            .map(|number| number as f32)
            .ok_or_else(|| anyhow::anyhow!("build spec {key} must be a number")),
    }
}

pub(crate) fn make_target(
    resists: [f32; gd_model::damage::N_TYPES],
    da: f32,
    armor: f32,
    absorption: f32,
    freeze_eligible: bool,
) -> Result<gd_model::damage::TargetProfile> {
    if resists.iter().any(|value| !value.is_finite()) {
        bail!("enemy resists must all be finite numbers");
    }
    if !da.is_finite() || da < 0.0 {
        bail!("enemy DA must be >= 0 (got {da})");
    }
    if !armor.is_finite() || armor < 0.0 {
        bail!("enemy armor must be >= 0 (got {armor})");
    }
    if !absorption.is_finite() || !(0.0..=100.0).contains(&absorption) {
        bail!("enemy absorption must be in 0-100 (got {absorption})");
    }
    Ok(gd_model::damage::TargetProfile {
        resists,
        da,
        armor,
        absorption,
        freeze_eligible,
        ..Default::default()
    })
}

fn resolve_devotion_fragment<'a>(
    devotions: &'a gd_model::devotions::DevotionDb,
    frag: &str,
) -> Result<&'a str> {
    if let Some(p) = devotions.constellations.keys().find(|p| p.as_str() == frag) {
        return Ok(p);
    }
    let frag = frag.to_ascii_lowercase();
    let exact_suffix: Vec<&'a str> = devotions
        .names
        .iter()
        .filter(|(p, _)| p.ends_with(&format!("/{frag}.dbr")))
        .map(|(p, _)| p.as_str())
        .collect();
    if exact_suffix.len() == 1 {
        return Ok(exact_suffix[0]);
    }
    let mut by_name: Vec<&'a str> = devotions
        .names
        .iter()
        .filter(|(_, n)| n.to_ascii_lowercase().contains(&frag))
        .map(|(p, _)| p.as_str())
        .collect();
    by_name.sort_unstable();
    let mut by_path: Vec<&'a str> = devotions
        .constellations
        .keys()
        .filter(|p| p.to_ascii_lowercase().contains(&frag))
        .map(String::as_str)
        .collect();
    by_path.sort_unstable();
    let mut all: Vec<&'a str> = by_name
        .into_iter()
        .chain(by_path)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    match all.len() {
        0 => Err(anyhow::anyhow!("no devotion matches {frag:?}")),
        1 => Ok(all[0]),
        _ => {
            all.truncate(8);
            Err(anyhow::anyhow!(
                "devotion fragment {frag:?} is ambiguous; matches: {}",
                all.join(", ")
            ))
        }
    }
}

pub fn parse_build_spec(
    spec: &serde_json::Value,

    store: &gd_model::store::Store,
    vocab: &mut gd_model::vocab::StatVocab,
    trees: &mut [gd_model::skills::ClassTree],
    items: &gd_model::items::ItemDb,
    devotions: &gd_model::devotions::DevotionDb,
) -> Result<(
    gd_model::build_spec::Build,
    Option<String>,
    gd_model::damage::TargetProfile,
    gd_model::charsheet::CharConfig,
)> {
    use gd_model::build_spec::Build;
    use gd_model::charsheet::CharConfig;

    let [c1, c2] = parse_classes(spec, store)?;
    let mastery = parse_mastery(spec)?;
    let level = parse_build_level(spec)?;
    let attributes = parse_attributes(spec)?;

    let mut build = Build {
        level,
        classes: [c1, c2],
        mastery,
        attributes,
        ..Default::default()
    };

    let all_skills: Vec<&gd_model::skills::Skill> = trees
        .iter()
        .filter(|t| t.id == c1 || t.id == c2)
        .flat_map(|t| t.skills.iter())
        .collect();
    let resolve_skill = |frag: &str| {
        all_skills
            .iter()
            .find(|sk| {
                sk.path == frag
                    || sk.path.ends_with(&format!("/{frag}.dbr"))
                    || sk
                        .name
                        .to_ascii_lowercase()
                        .contains(&frag.to_ascii_lowercase())
            })
            .map(|sk| sk.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no skill matches {frag:?}"))
    };

    if let Some(skills_value) = spec.get("skills") {
        let skills = skills_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec skills must be an object"))?;
        for (name, lvl) in skills {
            let path = resolve_skill(name)?;
            let level = lvl
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("skill {name:?} points must be an integer"))?;
            let skill = all_skills
                .iter()
                .find(|skill| skill.path == path)
                .copied()
                .expect("resolved skill remains indexed");
            if level > u64::from(skill.max_level) {
                bail!(
                    "skill {:?} has {level} hard points, above its cap {}",
                    skill.name,
                    skill.max_level
                );
            }
            let skill_class = trees
                .iter()
                .filter(|tree| tree.id == c1 || tree.id == c2)
                .find(|tree| tree.skills.iter().any(|candidate| candidate.path == path))
                .map(|tree| tree.id)
                .expect("resolved skill belongs to a selected class");
            let class_index = usize::from(skill_class != c1);
            if mastery[class_index] < skill.mastery_req as u16 && level > 0 {
                bail!(
                    "skill {:?} requires mastery {}, but the build has {}",
                    skill.name,
                    skill.mastery_req,
                    mastery[class_index]
                );
            }
            build.skills.points.insert(path, level as u8);
        }
    }
    let skill_spend = build
        .mastery
        .iter()
        .map(|&points| u32::from(points))
        .sum::<u32>()
        + build
            .skills
            .points
            .values()
            .map(|&points| u32::from(points))
            .sum::<u32>();
    let skill_budget = gd_model::charsheet::skill_points_total(build.level);
    if skill_spend > skill_budget {
        bail!("build spends {skill_spend} skill points, above the {skill_budget}-point budget");
    }

    if let Some(devotions_value) = spec.get("devotions") {
        let list = devotions_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotions must be an array"))?;
        for name in list {
            let frag = name
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion names must be strings"))?
                .to_ascii_lowercase();
            let path = resolve_devotion_fragment(devotions, &frag)?.to_string();
            if build.devotions.constellations.contains(&path) {
                bail!("duplicate devotion {frag:?}");
            }
            build.devotions.constellations.push(path);
        }
        build.devotions.points_spent = 0;
        let devotion_spend: usize = build
            .devotions
            .constellations
            .iter()
            .filter_map(|path| devotions.constellations.get(path))
            .map(Vec::len)
            .sum();
        if devotion_spend > 55 {
            bail!("build spends {devotion_spend} devotion points, above the 55-point budget");
        }
    }

    if let Some(stars_value) = spec.get("devotion_stars") {
        let list = stars_value
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("build spec devotion_stars must be an array"))?;
        if !build.devotions.constellations.is_empty() && !list.is_empty() {
            bail!("build spec cannot contain both devotions and devotion_stars");
        }
        let known_stars: std::collections::HashSet<&str> = devotions
            .constellations
            .values()
            .flat_map(|stars| stars.iter().map(String::as_str))
            .collect();
        for value in list {
            let path = value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("devotion star paths must be strings"))?;
            if !known_stars.contains(path) {
                bail!("unknown devotion star path {path:?}");
            }
            if build
                .devotions
                .stars
                .iter()
                .any(|selected| selected == path)
            {
                bail!("duplicate devotion star {path:?}");
            }
            build.devotions.stars.push(path.to_string());
        }
    }
    if let Some(value) = spec.get("devotion_points_spent") {
        let points = value
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("devotion_points_spent must be an integer"))?;
        if points > u64::from(gd_model::validation::DEVOTION_POINT_BUDGET) {
            bail!(
                "build spends {points} devotion points, above the {}-point budget",
                gd_model::validation::DEVOTION_POINT_BUDGET
            );
        }
        build.devotions.points_spent = points as u32;
    } else if !build.devotions.stars.is_empty() {
        build.devotions.points_spent = build.devotions.stars.len() as u32;
    }

    if let Some(gear_value) = spec.get("gear") {
        let gear = gear_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec gear must be an object"))?;
        for (slot, val) in gear {
            let slot = gd_model::items::SLOTS
                .iter()
                .find(|s| s.name().eq_ignore_ascii_case(slot))
                .copied()
                .ok_or_else(|| anyhow::anyhow!("bad slot {slot}"))?;
            // Gear entries are either a plain item path or an object with
            // optional item/prefix/suffix/component/augment paths.
            let mut paths: Vec<(&str, String)> = Vec::new();
            match val {
                serde_json::Value::String(p) => paths.push(("item", p.clone())),
                serde_json::Value::Object(map) => {
                    for (k, v) in map {
                        let p = v.as_str().ok_or_else(|| {
                            anyhow::anyhow!("gear field {slot:?}.{k} must be a string")
                        })?;
                        paths.push((k.as_str(), p.to_string()));
                    }
                }
                _ => bail!("gear slot {slot:?} must be an item path or object"),
            }
            for (kind, p) in paths {
                if p.is_empty() {
                    continue;
                }
                let resolved = match kind {
                    "item" => items
                        .items
                        .iter()
                        .find(|it| it.path == p || it.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.items.iter().find(|it| {
                                it.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|it| it.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no item matches {p:?}"))?,
                    "prefix" => items
                        .prefixes
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.prefixes.iter().find(|a| {
                                a.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no prefix matches {p:?}"))?,
                    "suffix" => items
                        .suffixes
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.suffixes.iter().find(|a| {
                                a.name
                                    .to_ascii_lowercase()
                                    .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no suffix matches {p:?}"))?,
                    "ascended" => items
                        .prefixes
                        .iter()
                        .filter(|a| gd_model::items::affix_ascended_tier(items, &a.path).is_some())
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .or_else(|| {
                            items.prefixes.iter().find(|a| {
                                gd_model::items::affix_ascended_tier(items, &a.path).is_some()
                                    && a.name
                                        .to_ascii_lowercase()
                                        .contains(&p.to_ascii_lowercase())
                            })
                        })
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no Ascended bonus matches {p:?}"))?,
                    "component" => items
                        .components
                        .iter()
                        .find(|c| c.path == p || c.path.ends_with(&format!("/{p}.dbr")))
                        .map(|c| c.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no component matches {p:?}"))?,
                    "augment" => items
                        .augments
                        .iter()
                        .find(|a| a.path == p || a.path.ends_with(&format!("/{p}.dbr")))
                        .map(|a| a.path.clone())
                        .ok_or_else(|| anyhow::anyhow!("no augment matches {p:?}"))?,
                    "relic_bonus" if slot == gd_model::items::Slot::Relic => items
                        .relic_bonuses
                        .iter()
                        .find(|bonus| bonus.path == p || bonus.path.ends_with(&format!("/{p}.dbr")))
                        .map(|bonus| bonus.path.clone())
                        .ok_or_else(|| {
                            anyhow::anyhow!("no relic completion bonus matches {p:?}")
                        })?,
                    _ => bail!("unknown gear field {kind}"),
                };
                match kind {
                    "item" => {
                        let item = items
                            .by_path
                            .get(&resolved)
                            .and_then(|&id| items.items.get(id as usize))
                            .expect("resolved item remains indexed");
                        if !gd_model::items::item_fills_slot(item, slot) {
                            bail!("item {:?} cannot be equipped in {}", item.name, slot.name());
                        }
                        build.gear.items.insert(slot, resolved);
                    }
                    "prefix" => {
                        build.gear.prefix.insert(slot, resolved);
                    }
                    "suffix" => {
                        build.gear.suffix.insert(slot, resolved);
                    }
                    "ascended" => {
                        build.gear.ascended.insert(slot, resolved);
                    }
                    "component" => {
                        build.gear.component.insert(slot, resolved);
                    }
                    "augment" => {
                        build.gear.augment.insert(slot, resolved);
                    }
                    "relic_bonus" => {
                        build.gear.relic_bonus = Some(resolved);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(main_hand) = build.gear.items.get(&gd_model::items::Slot::MainHand)
        && items
            .by_path
            .get(main_hand)
            .and_then(|&id| items.items.get(id as usize))
            .is_some_and(|item| item.two_hand)
        && build
            .gear
            .items
            .contains_key(&gd_model::items::Slot::OffHand)
    {
        bail!("a two-handed main-hand item cannot be combined with an offhand");
    }

    let main_skill = match spec["main_skill"].as_str() {
        Some(s) => match all_skills.iter().find(|sk| {
            sk.path == s
                || sk.path.ends_with(&format!("/{s}.dbr"))
                || sk
                    .name
                    .to_ascii_lowercase()
                    .contains(&s.to_ascii_lowercase())
        }) {
            Some(sk) => {
                crate::validate_main_action(trees, items, vocab, devotions, &build, &sk.path)?;
                Some(sk.path.clone())
            }
            None => {
                let matches = |skill: &gd_model::skills::Skill| {
                    skill.path == s
                        || skill.path.ends_with(&format!("/{s}.dbr"))
                        || skill
                            .name
                            .to_ascii_lowercase()
                            .contains(&s.to_ascii_lowercase())
                };
                // The canonical default stream is loaded as a native action,
                // separately from mastery membership and item grants.
                let native_default = items
                    .native_default_attack
                    .as_ref()
                    .filter(|skill| matches(skill));
                let skill = native_default
                    .or_else(|| {
                        // Non-tree grants stay in their registry; never insert
                        // one into mastery membership as a parser convenience.
                        items.grants.skills.values().find(|skill| matches(skill))
                    })
                    .ok_or_else(|| anyhow::anyhow!("no skill matches {s:?}"))?;
                let path = skill.path.clone();
                crate::validate_main_action(trees, items, vocab, devotions, &build, &path)?;
                Some(path)
            }
        },
        None => None,
    };
    build.main_skill = main_skill.clone();
    let enemy_resists = if spec.get("enemy_resists").is_none() {
        [0.0; gd_model::damage::N_TYPES]
    } else {
        let values = spec["enemy_resists"].as_array().ok_or_else(|| {
            anyhow::anyhow!("build spec enemy_resists must be an array of 10 numbers")
        })?;
        if values.len() != gd_model::damage::N_TYPES {
            bail!(
                "build spec enemy_resists must have exactly {} entries, got {}",
                gd_model::damage::N_TYPES,
                values.len()
            );
        }
        let mut resists = [0.0; gd_model::damage::N_TYPES];
        for (index, value) in values.iter().enumerate() {
            resists[index] = value
                .as_f64()
                .ok_or_else(|| anyhow::anyhow!("enemy_resists[{index}] must be a number"))?
                as f32;
        }
        resists
    };
    let target = make_target(
        enemy_resists,
        optional_f32(spec, "enemy_da")?,
        optional_f32(spec, "enemy_armor")?,
        optional_f32(spec, "enemy_absorption")?,
        spec.get("enemy_freeze_eligible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    )?;

    // Character base attributes plus invested attribute points only.
    // The evaluator's `fold_skills` folds mastery attribute bonuses from the
    // training records' cumulative per-point arrays. A fold into CharConfig
    // here counts those bonuses twice.
    let char_cfg = CharConfig::from_allocations(level, attributes, mastery);
    if let Some(rolls_value) = spec.get("rolls") {
        let rolls = rolls_value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("build spec rolls must be an object"))?;
        for (slot, value) in rolls {
            let map = value
                .as_object()
                .ok_or_else(|| anyhow::anyhow!("rolls[{slot:?}] must be an object"))?;
            let mut seeds = gd_model::build_spec::SlotRollSeeds::default();
            for (field, dst) in [
                ("item_seed", &mut seeds.item_seed),
                ("component_seed", &mut seeds.component_seed),
                ("augment_seed", &mut seeds.augment_seed),
                ("seed_rerolls", &mut seeds.seed_rerolls),
                ("affix_rerolls", &mut seeds.affix_rerolls),
            ] {
                if let Some(raw) = map.get(field) {
                    *dst = raw.as_u64().ok_or_else(|| {
                        anyhow::anyhow!("rolls[{slot:?}].{field} must be an integer")
                    })? as u32;
                }
            }
            build.rolls.insert(slot.clone(), seeds);
        }
    }
    let main_skill = build.main_skill.clone();
    Ok((build, main_skill, target, char_cfg))
}

#[cfg(test)]
mod tests {
    use super::{parse_attributes, parse_build_level, parse_build_spec};

    #[test]
    fn level_defaults_only_for_source_neutral_specs_and_limits_attribute_budget() {
        assert_eq!(parse_build_level(&serde_json::json!({})).unwrap(), 100);
        assert!(
            parse_build_level(&serde_json::json!({
                "source": { "level": 33 }
            }))
            .is_err()
        );
        assert_eq!(
            parse_build_level(&serde_json::json!({
                "level": 47,
                "source": { "level": 33 }
            }))
            .unwrap(),
            47
        );
        for level in [
            serde_json::json!(0),
            serde_json::json!(101),
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!("33"),
            serde_json::Value::Null,
        ] {
            assert!(parse_build_level(&serde_json::json!({ "level": level })).is_err());
        }
        assert_eq!(
            parse_attributes(&serde_json::json!({ "level": 1, "attributes": [10, 0, 0] })).unwrap(),
            [10, 0, 0]
        );
        assert!(
            parse_attributes(&serde_json::json!({
                "level": 1,
                "attributes": [11, 0, 0]
            }))
            .is_err()
        );
        assert!(
            parse_attributes(&serde_json::json!({
                "level": 100,
                "attributes": [110, 0, 0]
            }))
            .is_err()
        );
    }

    #[test]
    fn parsed_build_and_character_config_share_the_canonical_level() {
        let store = gd_model::store::Store {
            records: Default::default(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let mut trees = Vec::new();
        let items = gd_model::items::ItemDb::default();
        let devotions = gd_model::devotions::DevotionDb {
            constellations: Default::default(),
            names: Default::default(),
            star_stats: Default::default(),
            affinity: Default::default(),
            procs: Default::default(),
        };

        for (spec, expected) in [
            (serde_json::json!({ "classes": [1, 2] }), 100),
            (
                serde_json::json!({ "classes": [1, 2], "level": 33, "source": { "level": 42 } }),
                33,
            ),
        ] {
            let (build, _, _, char_cfg) =
                parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions)
                    .unwrap();
            assert_eq!(build.level, expected);
            assert_eq!(char_cfg.level, expected);
        }

        let legacy_save = serde_json::json!({
            "classes": [1, 2],
            "source": { "level": 33 }
        });
        assert!(
            parse_build_spec(
                &legacy_save,
                &store,
                &mut vocab,
                &mut trees,
                &items,
                &devotions,
            )
            .is_err()
        );
    }

    #[test]
    fn parsed_fixed_level_item_grant_keeps_rank_and_enters_search_as_a_grant() {
        use gd_data::record::{Field, FieldValue, Record};

        let grant_path = "records/skills/items/active_grant.dbr";
        let item_path = "records/items/questrelic/grant_ring.dbr";
        let field = |name: &str, values: Vec<FieldValue>| Field {
            name: name.to_string(),
            values,
        };
        let floats = |name: &str, values: &[f32]| {
            field(
                name,
                values.iter().copied().map(FieldValue::Float).collect(),
            )
        };
        let string =
            |name: &str, value: &str| field(name, vec![FieldValue::Str(value.to_string())]);
        let records = [
            Record {
                path: item_path.to_string(),
                type_name: "ArmorJewelry_Ring".to_string(),
                fields: vec![
                    floats("itemLevel", &[1.0]),
                    string("itemClassification", "Magical"),
                    string("itemSkillName", grant_path),
                    string("itemSkillLevelEq", "2"),
                ],
            },
            Record {
                path: grant_path.to_string(),
                type_name: "Skill_AttackWeapon".to_string(),
                fields: vec![
                    floats("skillMaxLevel", &[2.0]),
                    floats("skillUltimateLevel", &[2.0]),
                    floats("offensivePhysicalMin", &[10.0, 40.0]),
                    floats("offensivePhysicalMax", &[20.0, 80.0]),
                ],
            },
        ];
        let store = gd_model::store::Store {
            records: records
                .into_iter()
                .map(|record| (record.path.clone(), record))
                .collect(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        };
        let mut vocab = gd_model::vocab::StatVocab::new();
        let mut trees = Vec::new();
        let items = gd_model::items::build_item_db(&store, &mut vocab);
        let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
        let spec = serde_json::json!({
            "classes": [1, 2],
            "mastery": [0, 0],
            "gear": { "Ring 1": "grant_ring" },
            "main_skill": grant_path,
        });

        let (build, selected, _, _) =
            parse_build_spec(&spec, &store, &mut vocab, &mut trees, &items, &devotions).unwrap();
        assert_eq!(selected.as_deref(), Some(grant_path));
        assert_eq!(build.skills.points.get(grant_path), None);
        assert!(
            trees
                .iter()
                .all(|tree| { tree.skills.iter().all(|skill| skill.path != grant_path) })
        );

        let model = crate::LoadedModel {
            store,
            vocab,
            trees,
            items,
            devotions,
        };
        let evaluator = model.evaluator();
        let skill = evaluator.find_action_skill(grant_path).unwrap();
        assert_eq!(evaluator.effective_skill_level(&build, grant_path), Some(2));
        let rank_two = evaluator.skill_at(skill, 2);
        let stat = |name: &str| {
            rank_two
                .iter()
                .find(|(id, _)| model.vocab.name(*id) == name)
                .map(|(_, value)| *value)
        };
        assert_eq!(stat("offensivePhysicalMin"), Some(40.0));
        assert_eq!(stat("offensivePhysicalMax"), Some(80.0));

        let cfg = gd_search::search::SearchConfig {
            classes: build.classes,
            main_skill: Some(grant_path.to_string()),
            initial_build: Some(build),
            ..Default::default()
        };
        assert!(gd_search::search::SearchEngine::try_new(evaluator, cfg).is_ok());
    }
}
