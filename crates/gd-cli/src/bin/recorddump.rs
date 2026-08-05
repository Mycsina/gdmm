use std::path::PathBuf;

use anyhow::{Context, Result};

/// Dump the raw fields of one or more records (dev exploration tool).
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let game_dir = if let Ok(dir) = std::env::var("GD_GAME_DIR") {
        PathBuf::from(dir)
    } else {
        let home = std::env::var_os("HOME").context("HOME unset")?;
        PathBuf::from(home).join(
            "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
        )
    };
    let store = gd_model::store::load_store(&game_dir)?;
    if args.iter().any(|a| a == "--anims") {
        let mut keys: Vec<&String> = store.anim_durations.keys().collect();
        keys.sort();
        for k in keys {
            println!("{k}: {:.4}s", store.anim_durations[k]);
        }
        return Ok(());
    }
    for q in &args {
        let mut hits: Vec<&gd_data::record::Record> = if let Some(prefix) = q.strip_prefix("dir:") {
            let mut v: Vec<&gd_data::record::Record> = store
                .records
                .values()
                .filter(|r| r.path.starts_with(prefix))
                .collect();
            v.sort_by(|a, b| a.path.cmp(&b.path));
            v
        } else {
            store
                .records
                .values()
                .filter(|r| {
                    if let Some(rest) = q.strip_prefix("type:") {
                        r.type_name == rest
                    } else {
                        r.path == *q || r.path.ends_with(&format!("/{q}.dbr"))
                    }
                })
                .collect()
        };
        if hits.is_empty() {
            hits = store
                .records
                .values()
                .filter(|r| r.path.contains(q))
                .take(10)
                .collect();
        }
        if hits.is_empty() {
            println!("== {q}: no match ==");
            continue;
        }
        for rec in hits {
            println!("== {}  [{}] ==", rec.path, rec.type_name);
            let mut fields: Vec<&gd_data::record::Field> = rec.fields.iter().collect();
            fields.sort_by(|a, b| a.name.cmp(&b.name));
            for f in fields {
                let vals: Vec<String> = f
                    .values
                    .iter()
                    .map(|v| match v {
                        gd_data::record::FieldValue::Str(s) => format!("\"{s}\""),
                        gd_data::record::FieldValue::Float(x) => format!("{x}"),
                        gd_data::record::FieldValue::UInt(u) => format!("{u}"),
                    })
                    .collect();
                println!("  {} = [{}]", f.name, vals.join(", "));
            }
        }
    }
    Ok(())
}
