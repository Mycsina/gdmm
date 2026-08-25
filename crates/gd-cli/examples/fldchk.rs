//! TEMPORARY exploration tool (deleted before commit): check field presence.
use anyhow::Result;
use gd_data::record::FieldValue;

fn main() -> Result<()> {
    let game_dir = std::path::Path::new(
        "/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
    );
    let store = gd_model::store::load_store(game_dir)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let _ = gd_model::skills::class_trees(&store, &mut vocab);
    let _ = gd_model::items::build_item_db(&store, &mut vocab);
    let _ = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    // Every interned field containing "Reduction" or "reduction".
    let mut names: Vec<String> = Vec::new();
    for n in vocab.names() {
        if n.contains("eduction") {
            names.push(n.to_string());
        }
    }
    names.sort();
    for n in &names {
        println!("{n}");
    }
    println!("---- total {}", names.len());
    // Raw fields of the Assassin's Blade debuff record.
    if let Some(rec) = store.get("records/skills/devotion/tier1_08e_skill.dbr") {
        for f in &rec.fields {
            let vals: Vec<String> = f
                .values
                .iter()
                .map(|v| match v {
                    FieldValue::Str(s) => s.clone(),
                    FieldValue::Float(x) => format!("{x}"),
                    FieldValue::UInt(u) => format!("{u}"),
                })
                .collect();
            println!("  {} = [{}]", f.name, vals.join(", "));
        }
    }
    Ok(())
}
