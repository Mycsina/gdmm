use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

fn main() -> Result<()> {
    let spec_path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("usage: dumpbuild <spec.json>")?,
    );
    let game_dir =
        default_game_dir().context("could not auto-discover Grim Dawn; set GD_GAME_DIR")?;
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&spec_path)?)
        .with_context(|| format!("bad spec {}", spec_path.display()))?;

    let store = gd_model::store::load_store(&game_dir)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);

    let clean = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '^' && chars.peek().is_some() {
                chars.next();
            } else {
                out.push(c);
            }
        }
        out
    };
    let name_of = |path: &str| -> String {
        if let Some(&i) = items.by_path.get(path) {
            return clean(&items.items[i as usize].name);
        }
        if let Some(it) = items.components.iter().find(|c| c.path == path) {
            return clean(&it.name);
        }
        if let Some(it) = items.augments.iter().find(|c| c.path == path) {
            return clean(&it.name);
        }
        let suffix = path.rsplit('/').next().unwrap_or(path);
        if let Some(it) = items
            .items
            .iter()
            .chain(items.components.iter())
            .chain(items.augments.iter())
            .find(|c| c.path.ends_with(&format!("/{suffix}")) || c.path == suffix)
        {
            return format!("{} ({} {})", clean(&it.name), it.type_name, it.path);
        }
        path.to_string()
    };
    let stat_label = |name: &str| -> Option<&'static str> {
        match name {
            "characterConstitutionModifier" | "characterStrengthModifier" => Some("Physique"),
            "characterDexterityModifier" => Some("Cunning"),
            "characterIntelligenceModifier" => Some("Spirit"),
            "characterLife" => Some("Life"),
            "characterLifeModifier" => Some("%Life"),
            "characterMana" => Some("Energy"),
            "characterOffensiveAbility" => Some("OA"),
            "characterDefensiveAbility" => Some("DA"),
            "characterLifeRegen" => Some("HP Regen"),
            "characterManaRegen" => Some("Energy Regen"),
            "defensiveAbsorption" => Some("Absorption"),
            "defensiveProtection" => Some("Armor"),
            "defensiveBonusProtection" => Some("Armor"),
            "offensivePhysicalModifier" => Some("%Phys"),
            "offensiveFireModifier" => Some("%Fire"),
            "offensiveColdModifier" => Some("%Cold"),
            "offensiveLightningModifier" => Some("%Lightning"),
            "offensiveElementalModifier" => Some("%Elemental"),
            "offensiveAetherModifier" => Some("%Aether"),
            "offensiveChaosModifier" => Some("%Chaos"),
            "offensiveVitalityModifier" => Some("%Vitality"),
            "offensivePoisonModifier" => Some("%Poison"),
            "offensiveBleedModifier" => Some("%Bleed"),
            "offensivePierceModifier" => Some("%Pierce"),
            "defensiveFireResistance" => Some("Fire Res"),
            "defensiveColdResistance" => Some("Cold Res"),
            "defensiveLightningResistance" => Some("Lightning Res"),
            "defensiveElementalResistance" => Some("Elemental Res"),
            "defensiveAetherResistance" => Some("Aether Res"),
            "defensiveChaosResistance" => Some("Chaos Res"),
            "defensiveVitalityResistance" => Some("Vit Res"),
            "defensivePoisonResistance" => Some("Poison Res"),
            "defensiveBleedResistance" => Some("Bleed Res"),
            "defensivePierceResistance" => Some("Pierce Res"),
            "defensivePhysicalResistance" => Some("Phys Res"),
            "characterAttackSpeedModifier" => Some("AS"),
            "characterSpellCastSpeedModifier" => Some("Cast Speed"),
            "characterTotalSpeedModifier" => Some("Total Speed"),
            "skillCooldownReduction" => Some("CDR"),
            "skillCooldownTime" => Some("Cooldown"),
            "skillManaCost" => Some("Energy Cost"),
            "skillManaCostReduction" => Some("Energy Cost Red"),
            _ => None,
        }
    };
    let stat_summary = |item: Option<&gd_model::items::Item>, max: usize| -> String {
        let Some(item) = item else {
            return String::new();
        };
        let mut parts: Vec<String> = Vec::new();
        for (idx, v) in &item.stats {
            if *v == 0.0 {
                continue;
            }
            let raw = vocab.name(*idx);
            // Slot-applicability flags ("chest 1", "amulet 1", ...) are
            // not stats.
            if gd_model::items::SLOT_FLAGS.contains(&raw)
                || raw == "craftingMaterial"
                || raw == "completedRelicLevel"
            {
                continue;
            }
            let label = stat_label(vocab.name(*idx)).unwrap_or(vocab.name(*idx));
            let val = if v.fract().abs() < 0.01 {
                format!("{v:.0}")
            } else {
                format!("{v:.1}")
            };
            parts.push(format!("{label} {val}"));
            if parts.len() >= max {
                parts.push("…".to_string());
                break;
            }
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" [{}]", parts.join(", "))
        }
    };
    let addon = |path: &str| -> Option<gd_model::items::Item> {
        items
            .components
            .iter()
            .chain(items.augments.iter())
            .find(|c| c.path == path)
            .cloned()
    };

    let classes = spec
        .get("classes")
        .and_then(|c| c.as_array())
        .context("no classes")?;
    let mut class_names: Vec<String> = vec![];
    for id in classes {
        let id = id.as_u64().context("class id")? as u8;
        class_names.push(
            trees
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| format!("class{id:02}")),
        );
    }
    println!("CLASSES: {}", class_names.join(" + "));
    println!(
        "MASTERY: {} / {}",
        spec["mastery"][0].as_u64().unwrap_or(0),
        spec["mastery"][1].as_u64().unwrap_or(0)
    );
    let attrs = ["physique", "cunning", "spirit"];
    let a = spec
        .get("attributes")
        .and_then(|v| v.as_array())
        .context("no attributes")?;
    for (i, v) in a.iter().enumerate() {
        println!("  {}: {}", attrs[i], v.as_u64().unwrap_or(0));
    }

    println!("\nSKILLS:");
    let skills = spec.get("skills").and_then(|s| s.as_object());
    if let Some(skills) = skills {
        let mut non_zero: BTreeMap<String, u64> = BTreeMap::new();
        for (path, lvl) in skills {
            let lvl = lvl.as_u64().unwrap_or(0);
            if lvl > 0 {
                non_zero.insert(path.clone(), lvl);
            }
        }
        for (path, lvl) in non_zero {
            let name = trees
                .iter()
                .flat_map(|t| t.skills.iter())
                .find(|s| s.path == path)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| path.clone());
            println!("  {name}: {lvl}");
        }
    }

    println!("\nDEVOTIONS:");
    for d in spec
        .get("devotions")
        .and_then(|v| v.as_array())
        .context("no devotions")?
    {
        let path = d.as_str().context("devotion path")?;
        let name = devotions
            .names
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_string());
        println!("  {name}");
    }
    println!(
        "  (constellations: {}, points spent: {} + stars {})",
        spec["devotions"].as_array().map(|v| v.len()).unwrap_or(0),
        spec["devotion_points_spent"].as_u64().unwrap_or(0),
        spec["devotion_stars"]
            .as_array()
            .map(|v| v.len())
            .unwrap_or(0)
    );

    println!("\nGEAR:");
    let gear = spec
        .get("gear")
        .and_then(|g| g.as_object())
        .context("no gear")?;
    for (slot, entry) in gear {
        let item = entry["item"].as_str().unwrap_or("");
        let component = entry["component"].as_str().unwrap_or("");
        let augment = entry["augment"].as_str().unwrap_or("");
        let mut line = format!("  {slot}: {}", name_of(item));
        if !component.is_empty() {
            line.push_str(&format!(
                "  + {}{}",
                name_of(component),
                stat_summary(addon(component).as_ref(), 6)
            ));
        }
        if !augment.is_empty() {
            line.push_str(&format!(
                "  + {}{}",
                name_of(augment),
                stat_summary(addon(augment).as_ref(), 6)
            ));
        }
        println!("{line}");
    }

    println!(
        "\nMAIN SKILL: {}",
        spec["main_skill"]
            .as_str()
            .and_then(|p| {
                trees
                    .iter()
                    .flat_map(|t| t.skills.iter())
                    .find(|s| s.path == p)
                    .map(|s| s.name.clone())
            })
            .unwrap_or_else(|| spec["main_skill"].to_string())
    );
    Ok(())
}

fn default_game_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("GD_GAME_DIR") {
        let p = PathBuf::from(dir);
        return p
            .join("database")
            .join("database.arz")
            .is_file()
            .then_some(p);
    }
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join(
        "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    p.join("database")
        .join("database.arz")
        .is_file()
        .then_some(p)
}

#[allow(dead_code)]
fn bail_never() -> Result<()> {
    bail!("unreachable")
}
