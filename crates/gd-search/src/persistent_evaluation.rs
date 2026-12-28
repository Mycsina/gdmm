//! Persistent disk tier for execution matrix aggregates. Full evaluator
//! reports stay in the in-memory cache and are rebuilt on disk-tier hits.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use gd_evaluator::build::Evaluator;
use gd_evaluator::ensemble::EvaluationMatrixConfig;
use gd_model::build_spec::Build;
use gd_model::damage::TargetProfile;
use gd_rotation::{EnergyModel, RotationConfig};
use serde_json::json;

const MAGIC: &[u8] = b"GDMMEVAL\x01";
const MAX_ENTRIES: usize = 4096;
const MAX_PAYLOAD: usize = 16 * 1024 * 1024;
type Scores = (f32, f32);

#[derive(Clone)]
struct DiskCache {
    file: PathBuf,
    values: BTreeMap<String, Scores>,
    order: VecDeque<String>,
    dirty: bool,
}

impl DiskCache {
    fn open(file: PathBuf) -> Self {
        let mut cache = Self {
            file,
            values: BTreeMap::new(),
            order: VecDeque::new(),
            dirty: false,
        };
        if let Some(rows) = cache.read() {
            for (key, scores) in rows {
                cache.insert(key, scores);
            }
            cache.dirty = false;
        }
        cache
    }

    fn read(&self) -> Option<Vec<(String, Scores)>> {
        let mut bytes = Vec::new();
        File::open(&self.file)
            .ok()?
            .take((MAX_PAYLOAD + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_PAYLOAD {
            return None;
        }
        let compressed = bytes.strip_prefix(MAGIC)?;
        let len = u32::from_le_bytes(compressed.get(..4)?.try_into().ok()?) as usize;
        if len > MAX_PAYLOAD {
            return None;
        }
        let payload = lz4_flex::decompress_size_prepended(compressed).ok()?;
        serde_json::from_slice(&payload).ok()
    }

    fn insert(&mut self, key: String, scores: Scores) {
        if !scores.0.is_finite() || !scores.1.is_finite() || key.len() > MAX_PAYLOAD / 4 {
            return;
        }
        if self.values.contains_key(&key) {
            return;
        }
        self.order.push_back(key.clone());
        self.values.insert(key, scores);
        if self.values.len() > MAX_ENTRIES {
            self.values.remove(&self.order.pop_front().unwrap());
        }
        self.dirty = true;
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let mut payload = vec![b'['];
        let mut rows = VecDeque::new();
        let mut bytes = 2;
        for key in self.order.iter().rev() {
            let row = serde_json::to_vec(&(key, self.values[key]))?;
            bytes += row.len() + 1;
            if bytes > MAX_PAYLOAD / 2 {
                break;
            }
            rows.push_front(row);
        }
        for (index, row) in rows.into_iter().enumerate() {
            if index > 0 {
                payload.push(b',');
            }
            payload.extend(row);
        }
        payload.push(b']');
        let mut binary = MAGIC.to_vec();
        binary.extend(lz4_flex::compress_prepend_size(&payload));
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::durable_io::durable_atomic_write(&self.file, &binary)?;
        self.dirty = false;
        Ok(())
    }
}

static CACHE: OnceLock<Option<Mutex<DiskCache>>> = OnceLock::new();

pub fn flush() {
    static FLUSH: Mutex<()> = Mutex::new(());
    let Some(Some(cache)) = CACHE.get() else {
        return;
    };
    let _flush = FLUSH.lock().unwrap();
    let mut snapshot = {
        let mut cache = cache.lock().unwrap();
        if !cache.dirty {
            return;
        }
        let snapshot = cache.clone();
        cache.dirty = false;
        snapshot
    };
    if snapshot.flush().is_err() {
        cache.lock().unwrap().dirty = true;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execution_scores(
    ev: &Evaluator<'_>,
    build: &Build,
    level: u32,
    main_skill: Option<&str>,
    matrix: &EvaluationMatrixConfig,
    rotation: &RotationConfig,
    clear: bool,
    compute: impl FnOnce() -> Scores,
) -> (Scores, bool) {
    let Some(cache) = CACHE.get_or_init(|| {
        let config = gd_model::store_cache::CacheConfig::from_env();
        let dir = config.dir.filter(|_| config.enabled)?;
        Some(Mutex::new(DiskCache::open(dir.join("eval-cache-v1.bin"))))
    }) else {
        return (compute(), false);
    };

    let identity = ev.eval_identity();
    let roll_values: BTreeMap<_, BTreeMap<_, _>> = identity
        .imported_rolls
        .iter()
        .map(|(slot, stats)| {
            (
                slot.name(),
                stats
                    .iter()
                    .map(|(stat, value)| (*stat, value.to_bits()))
                    .collect(),
            )
        })
        .collect();
    let target_key = |target: &TargetProfile| {
        json!([
            target.resists.map(f32::to_bits),
            target.da.to_bits(),
            target.armor.to_bits(),
            target.absorption.to_bits(),
            target.freeze_eligible,
            target.pack_size.to_bits(),
            target.pack_radius.to_bits()
        ])
    };
    let targets: Vec<_> = matrix
        .targets
        .iter()
        .map(|spec| json!([spec.name, target_key(&spec.target), spec.weight.to_bits()]))
        .collect();
    let executions: Vec<_> = matrix
        .executions
        .iter()
        .map(|spec| json!([spec.name, spec.profile, spec.weight.to_bits()]))
        .collect();
    let gear_layers: Vec<BTreeMap<_, _>> = [
        &build.gear.items,
        &build.gear.prefix,
        &build.gear.suffix,
        &build.gear.component,
        &build.gear.augment,
        &build.gear.ascended,
    ]
    .into_iter()
    .map(|layer| {
        layer
            .iter()
            .map(|(slot, path)| (slot.name(), path))
            .collect()
    })
    .collect();
    let key = json!({
        "build": crate::archive::build_spec_json(build, &TargetProfile::default()),
        "build_hash": ev.build_hash(build),
        "gear_layers": gear_layers,
        "relic_bonus": build.gear.relic_bonus,
        "main": main_skill,
        "character_level": level,
        "roll_seeds": build.rolls,
        "roll_values": roll_values,
        "roll_mode": match identity.roll_mode {
            gd_model::rolls::RollMode::Nominal => (0, 0),
            gd_model::rolls::RollMode::Min => (1, 0),
            gd_model::rolls::RollMode::Max => (2, 0),
            gd_model::rolls::RollMode::ConservativePercentile(p) => (3, p.to_bits()),
            gd_model::rolls::RollMode::Imported => (4, 0),
        },
        "semantics": identity.semantics_key(),
        "data": identity.data_fingerprint,
        "proc_credit": ev.cache.proc_credit_enabled(),
        "targets": targets,
        "executions": executions,
        "aggregation": matrix.aggregation.name(),
        "primary_target": matrix.primary_target,
        "primary_execution": matrix.primary_execution,
        "floor": matrix.floor.map(f32::to_bits),
        "clear": clear,
        "rotation": [
            json!(rotation.duration_seconds.to_bits()),
            json!(rotation.max_actions_per_minute.map(f32::to_bits)),
            json!(rotation.movement_uptime_loss.to_bits()),
            json!(rotation.movement_pause_seconds.to_bits()),
            json!(rotation.priority),
            json!(rotation.execution_profile),
            json!(match rotation.energy_model { EnergyModel::PerCast => 0, EnergyModel::AverageRate => 1 }),
            json!(rotation.rng_seed),
            json!(rotation.use_filler)
        ]
    }).to_string();
    if let Some(scores) = cache.lock().unwrap().values.get(&key).copied() {
        return (scores, true);
    }
    let scores = compute();
    cache.lock().unwrap().insert(key, scores);
    (scores, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_cache_reloads_exact_scores_and_rejects_bad_payloads() {
        let workspace = std::env::temp_dir().join(format!(
            "gdmm-eval-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = workspace.join("eval-cache-v1.bin");
        let mut cache = DiskCache::open(file.clone());
        let scores = (1311.0984, 0.00021347138);
        cache.insert("exact context".into(), scores);
        cache.flush().unwrap();

        let reloaded = DiskCache::open(file.clone());
        assert_eq!(reloaded.values.get("exact context"), Some(&scores));
        assert_eq!(reloaded.values.get("other context"), None);
        std::fs::write(&file, MAGIC).unwrap();
        assert!(DiskCache::open(file).values.is_empty());
        std::fs::remove_file(workspace.join("eval-cache-v1.bin")).unwrap();
        std::fs::remove_dir(workspace).unwrap();
    }
}
