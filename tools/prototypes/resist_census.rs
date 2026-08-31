use anyhow::{Context, Result};
use gd_model::{items, store, vocab::StatVocab};
use serde_json::json;
use std::{collections::{BTreeMap, BTreeSet}, env, path::Path};
use gd_data::record::FieldValue;

fn val(v: &FieldValue) -> Option<f32> { match v { FieldValue::Float(x) => Some(*x), FieldValue::UInt(x) => Some(*x as f32), _ => None } }
fn main() -> Result<()> {
  let game_dir=env::args().nth(1).context("game dir")?; let out=env::args().nth(2).context("out")?;
  let st=store::load_model_store(Path::new(&game_dir))?; let mut v=StatVocab::new(); let db=items::build_item_db(&st,&mut v);
  let names=["defensiveFireResistance","defensiveColdResistance","defensiveLightningResistance","defensivePoisonResistance","defensivePierceResistance","defensiveAetherResistance","defensiveChaosResistance","defensiveVitalityResistance","defensiveBleedingResistance","defensiveElementalResistance","defensiveAllResistance"];
  let mut field_names=BTreeSet::new(); let mut recs=Vec::new();
  for r in st.records.values() {
    let fs:Vec<_>=r.fields.iter().filter(|f| { let n=f.name.to_ascii_lowercase(); n.contains("resist") || n.contains("resistance") || ["defensivefire","defensivecold","defensivelightning","defensivepoison","defensivepierce","defensiveaether","defensivechaos","defensivevitality","defensivelife","defensivebleeding","defensiveelemental"].iter().any(|p| n.starts_with(p)) }).collect();
    if !fs.is_empty() || r.path.contains("ad009b_res_piercepoison_05") || r.path.contains("ad018b_res_aether_04") {
      for f in &fs {field_names.insert(f.name.clone());}
      recs.push(json!({"path":r.path,"type":r.type_name,"all_fields":r.fields.iter().map(|f| json!({"name":f.name,"values":f.values.iter().filter_map(val).collect::<Vec<_>>() })).collect::<Vec<_>>(),"fields":fs.iter().map(|f| json!({"name":f.name,"values":f.values.iter().filter_map(val).collect::<Vec<_>>() })).collect::<Vec<_>>() }));
    }
  }
  let mut list=Vec::new();
  for (kind, xs) in [("item",&db.items),("prefix",&db.prefixes),("suffix",&db.suffixes),("component",&db.components),("augment",&db.augments)] {
    for x in xs { let mut ss=BTreeMap::new(); for &(i,n) in &x.stats { let name=v.name(i); let low=name.to_ascii_lowercase(); if names.contains(&name) || low.contains("resistance") || ["defensivefire","defensivecold","defensivelightning","defensivepoison","defensivepierce","defensiveaether","defensivechaos","defensivevitality","defensivelife","defensivebleeding"].iter().any(|p| low.starts_with(p)) {ss.insert(name.to_string(),n);} } if !ss.is_empty() { list.push(json!({"kind":kind,"path":x.path,"name":x.name,"slot":x.slot.name(),"classification":format!("{:?}",x.classification),"stats":ss,"flags":x.augment_slots})); } }
  }
  std::fs::write(out,serde_json::to_vec_pretty(&json!({"provenance":st.provenance,"field_names":field_names,"records":recs,"parsed":list}))? )?; println!("records={} parsed={} fields={}",recs.len(),list.len(),field_names.len()); Ok(())
}
