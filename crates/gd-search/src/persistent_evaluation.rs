//! Fast binary LZ4 persistent cache (`eval-cache-v2.bin`) shared across search
//! runs and process restarts.
//!
//! Uses a 128-bit binary hash key `(u64, u64)` (zero JSON serialization on the
//! hot path) and stores two bounded 131,072-entry tables:
//! 1. `exec_scores`: `(execution_aggregate, floor_deficit)` pairs.
//! 2. `build_evals`: compact `BuildResult` summaries used on the ALNS search
//!    hot path so warm searches reuse full build evaluations without rerunning
//!    stat folding or rotation simulation.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use gd_evaluator::build::{BuildResult, Evaluator};
use gd_evaluator::ensemble::EvaluationMatrixConfig;
use gd_model::build_spec::Build;
use gd_model::charsheet::Sheet;
use gd_model::clear::ClearScore;
use gd_model::damage::{N_TYPES, TargetProfile};
use gd_model::leech::LeechReport;
use gd_model::skills::ButtonMetrics;
use gd_rotation::{EnergyModel, RotationConfig};

const MAGIC: &[u8] = b"GDMMEVAL\x02";
const MAX_EXEC_ENTRIES: usize = 500_000;
const MAX_BUILD_ENTRIES: usize = 1_000_000;
const MAX_PAYLOAD: usize = 256 * 1024 * 1024;
const MAX_DISK_BYTES: usize = 100 * 1024 * 1024;
type Key = (u64, u64);
type Scores = (f32, f32);

/// Fixed-layout binary summary of a search-path `BuildResult` (zero heap
/// allocations per entry).
#[derive(Clone, Copy, Debug, PartialEq)]
struct CompactBuildEval {
    dps: f32,
    dot_dps: f32,
    rate: f32,
    energy_cost_per_use: f32,
    energy_cost_per_sec: f32,
    energy_reserved: f32,
    leech_hps: f32,
    clear_score: f32,
    estimated_apm: f32,
    rotation_buttons: u16,
    skill_points: u32,
    devotion_points: u32,
    resists_ok: u8,
    physique: f32,
    cunning: f32,
    spirit: f32,
    life: f32,
    life_regen: f32,
    energy: f32,
    energy_regen: f32,
    oa: f32,
    da: f32,
    armor: f32,
    absorption: f32,
    damage_absorbed: f32,
    damage_absorbed_pct: f32,
    life_leech_pct: f32,
    crit_mult: f32,
    attack_speed_pct: f32,
    cast_speed_pct: f32,
    resists: [f32; N_TYPES],
    max_resists: [f32; N_TYPES],
}

const BUILD_EVAL_BYTES: usize = 16 + 4 * 26 + 2 + 4 * 2 + 1 + 4 * N_TYPES * 2;

impl CompactBuildEval {
    fn from_result(r: &BuildResult) -> Self {
        let s = &r.sheet;
        Self {
            dps: r.dps_total(),
            dot_dps: r.dot_dps,
            rate: r.rate,
            energy_cost_per_use: r.energy_cost_per_use,
            energy_cost_per_sec: r.energy_cost_per_sec,
            energy_reserved: r.energy_reserved,
            leech_hps: r.leech.health_per_second,
            clear_score: r.clear.score,
            estimated_apm: r.metrics.estimated_apm,
            rotation_buttons: r.metrics.rotation_buttons,
            skill_points: r.skill_points,
            devotion_points: r.devotion_points,
            resists_ok: u8::from(r.resists_ok),
            physique: s.physique,
            cunning: s.cunning,
            spirit: s.spirit,
            life: s.life,
            life_regen: s.life_regen,
            energy: s.energy,
            energy_regen: s.energy_regen,
            oa: s.oa,
            da: s.da,
            armor: s.armor,
            absorption: s.absorption,
            damage_absorbed: s.damage_absorbed,
            damage_absorbed_pct: s.damage_absorbed_pct,
            life_leech_pct: s.life_leech_pct,
            crit_mult: s.crit_mult,
            attack_speed_pct: s.attack_speed_pct,
            cast_speed_pct: s.cast_speed_pct,
            resists: s.resists,
            max_resists: s.max_resists,
        }
    }

    fn to_build_result(self) -> BuildResult {
        BuildResult {
            sheet: Sheet {
                physique: self.physique,
                cunning: self.cunning,
                spirit: self.spirit,
                life: self.life,
                life_regen: self.life_regen,
                energy: self.energy,
                energy_regen: self.energy_regen,
                oa: self.oa,
                da: self.da,
                armor: self.armor,
                absorption: self.absorption,
                resists: self.resists,
                max_resists: self.max_resists,
                attack_speed_pct: self.attack_speed_pct,
                cast_speed_pct: self.cast_speed_pct,
                crit_mult: self.crit_mult,
                life_leech_pct: self.life_leech_pct,
                damage_absorbed: self.damage_absorbed,
                damage_absorbed_pct: self.damage_absorbed_pct,
                ..Default::default()
            },
            dps: self.dps,
            dot_dps: self.dot_dps,
            rate: self.rate,
            skill_points: self.skill_points,
            devotion_points: self.devotion_points,
            energy_cost_per_use: self.energy_cost_per_use,
            energy_cost_per_sec: self.energy_cost_per_sec,
            energy_reserved: self.energy_reserved,
            metrics: ButtonMetrics {
                rotation_buttons: self.rotation_buttons,
                estimated_apm: self.estimated_apm,
                ..Default::default()
            },
            resists_ok: self.resists_ok != 0,
            clear: ClearScore {
                score: self.clear_score,
                ..Default::default()
            },
            leech: LeechReport {
                health_per_second: self.leech_hps,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn write_to(&self, key: Key, out: &mut Vec<u8>) {
        out.extend_from_slice(&key.0.to_le_bytes());
        out.extend_from_slice(&key.1.to_le_bytes());
        for f in [
            self.dps,
            self.dot_dps,
            self.rate,
            self.energy_cost_per_use,
            self.energy_cost_per_sec,
            self.energy_reserved,
            self.leech_hps,
            self.clear_score,
            self.estimated_apm,
            self.physique,
            self.cunning,
            self.spirit,
            self.life,
            self.life_regen,
            self.energy,
            self.energy_regen,
            self.oa,
            self.da,
            self.armor,
            self.absorption,
            self.damage_absorbed,
            self.damage_absorbed_pct,
            self.life_leech_pct,
            self.crit_mult,
            self.attack_speed_pct,
            self.cast_speed_pct,
        ] {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&self.rotation_buttons.to_le_bytes());
        out.extend_from_slice(&self.skill_points.to_le_bytes());
        out.extend_from_slice(&self.devotion_points.to_le_bytes());
        out.push(self.resists_ok);
        for f in self.resists {
            out.extend_from_slice(&f.to_le_bytes());
        }
        for f in self.max_resists {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }

    fn read_from(slice: &[u8]) -> Option<(Key, Self)> {
        if slice.len() < BUILD_EVAL_BYTES {
            return None;
        }
        let mut off = 0usize;
        let read_u64 = |off: &mut usize| -> u64 {
            let v = u64::from_le_bytes(slice[*off..*off + 8].try_into().unwrap());
            *off += 8;
            v
        };
        let read_f32 = |off: &mut usize| -> f32 {
            let v = f32::from_le_bytes(slice[*off..*off + 4].try_into().unwrap());
            *off += 4;
            v
        };
        let key = (read_u64(&mut off), read_u64(&mut off));
        let dps = read_f32(&mut off);
        let dot_dps = read_f32(&mut off);
        let rate = read_f32(&mut off);
        let energy_cost_per_use = read_f32(&mut off);
        let energy_cost_per_sec = read_f32(&mut off);
        let energy_reserved = read_f32(&mut off);
        let leech_hps = read_f32(&mut off);
        let clear_score = read_f32(&mut off);
        let estimated_apm = read_f32(&mut off);
        let physique = read_f32(&mut off);
        let cunning = read_f32(&mut off);
        let spirit = read_f32(&mut off);
        let life = read_f32(&mut off);
        let life_regen = read_f32(&mut off);
        let energy = read_f32(&mut off);
        let energy_regen = read_f32(&mut off);
        let oa = read_f32(&mut off);
        let da = read_f32(&mut off);
        let armor = read_f32(&mut off);
        let absorption = read_f32(&mut off);
        let damage_absorbed = read_f32(&mut off);
        let damage_absorbed_pct = read_f32(&mut off);
        let life_leech_pct = read_f32(&mut off);
        let crit_mult = read_f32(&mut off);
        let attack_speed_pct = read_f32(&mut off);
        let cast_speed_pct = read_f32(&mut off);
        let rotation_buttons = u16::from_le_bytes(slice[off..off + 2].try_into().unwrap());
        off += 2;
        let skill_points = u32::from_le_bytes(slice[off..off + 4].try_into().unwrap());
        off += 4;
        let devotion_points = u32::from_le_bytes(slice[off..off + 4].try_into().unwrap());
        off += 4;
        let resists_ok = slice[off];
        off += 1;
        let mut resists = [0.0f32; N_TYPES];
        for r in &mut resists {
            *r = read_f32(&mut off);
        }
        let mut max_resists = [0.0f32; N_TYPES];
        for r in &mut max_resists {
            *r = read_f32(&mut off);
        }
        Some((
            key,
            Self {
                dps,
                dot_dps,
                rate,
                energy_cost_per_use,
                energy_cost_per_sec,
                energy_reserved,
                leech_hps,
                clear_score,
                estimated_apm,
                rotation_buttons,
                skill_points,
                devotion_points,
                resists_ok,
                physique,
                cunning,
                spirit,
                life,
                life_regen,
                energy,
                energy_regen,
                oa,
                da,
                armor,
                absorption,
                damage_absorbed,
                damage_absorbed_pct,
                life_leech_pct,
                crit_mult,
                attack_speed_pct,
                cast_speed_pct,
                resists,
                max_resists,
            },
        ))
    }
}

/// Fast 128-bit binary hasher (two independent 64-bit FNV-1a lanes).
struct Hasher128(u64, u64);

impl Hasher128 {
    fn new(domain: u64) -> Self {
        let mut h = Self(0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15);
        h.u64(domain);
        h
    }

    #[inline]
    fn u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(0x0000_0100_0000_01b3);
        let m = v.rotate_left(29) ^ 0x517c_c1b7_2722_0a95;
        self.1 = (self.1 ^ m).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }

    #[inline]
    fn u32(&mut self, v: u32) {
        self.u64(u64::from(v));
    }

    #[inline]
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    #[inline]
    fn str(&mut self, s: &str) {
        self.u64(s.len() as u64);
        for chunk in s.as_bytes().chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            self.u64(u64::from_le_bytes(buf));
        }
    }

    fn target(&mut self, t: &TargetProfile) {
        for r in t.resists {
            self.f32(r);
        }
        self.f32(t.da);
        self.f32(t.armor);
        self.f32(t.absorption);
        self.u32(u32::from(t.freeze_eligible));
        self.f32(t.pack_size);
        self.f32(t.pack_radius);
    }

    fn rotation(&mut self, r: Option<&RotationConfig>) {
        match r {
            None => self.u32(0),
            Some(rot) => {
                self.u32(1);
                self.u64(rot.duration_seconds.to_bits());
                self.u32(rot.max_actions_per_minute.map_or(u32::MAX, f32::to_bits));
                self.f32(rot.movement_uptime_loss);
                self.f32(rot.movement_pause_seconds);
                self.u64(rot.priority.len() as u64);
                for p in &rot.priority {
                    self.str(p);
                }
                if let Some(ep) = &rot.execution_profile {
                    self.u32(1);
                    self.u64(ep.duration_seconds.to_bits());
                    self.f32(ep.movement_loss);
                    self.u32(ep.max_apm.map_or(u32::MAX, f32::to_bits));
                    self.f32(ep.ready_delay_seconds);
                    self.f32(ep.cooldown_utilization);
                } else {
                    self.u32(0);
                }
                self.u32(match rot.energy_model {
                    EnergyModel::PerCast => 0,
                    EnergyModel::AverageRate => 1,
                });
                self.u64(rot.rng_seed);
                self.u32(u32::from(rot.use_filler));
            }
        }
    }

    fn eval_prefix(
        &mut self,
        ev: &Evaluator<'_>,
        build: &Build,
        level: u32,
        main_skill: Option<&str>,
    ) {
        let identity = ev.eval_identity();
        self.u64(ev.build_hash(build));
        self.u64(identity.semantics_key());
        self.u64(identity.roll_key());
        self.u64(identity.data_fingerprint);
        self.u32(u32::from(ev.cache.proc_credit_enabled()));
        self.u32(level);
        if let Some(m) = main_skill {
            self.str(m);
        } else {
            self.u32(0);
        }
    }

    #[inline]
    fn finish(self) -> Key {
        (self.0, self.1)
    }
}

#[derive(Clone)]
struct DiskCache {
    file: PathBuf,
    exec_scores: HashMap<Key, Scores>,
    exec_order: VecDeque<Key>,
    build_evals: HashMap<Key, CompactBuildEval>,
    build_order: VecDeque<Key>,
    dirty: bool,
}

impl DiskCache {
    fn open(file: PathBuf) -> Self {
        let mut cache = Self {
            file,
            exec_scores: HashMap::new(),
            exec_order: VecDeque::new(),
            build_evals: HashMap::new(),
            build_order: VecDeque::new(),
            dirty: false,
        };
        cache.read();
        cache.dirty = false;
        cache
    }

    fn read(&mut self) {
        let mut bytes = Vec::new();
        let Ok(file) = File::open(&self.file) else {
            return;
        };
        if file
            .take((MAX_PAYLOAD + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > MAX_PAYLOAD
        {
            return;
        }
        let Some(compressed) = bytes.strip_prefix(MAGIC) else {
            return;
        };
        let Some(len_bytes) = compressed.get(..4) else {
            return;
        };
        let len = u32::from_le_bytes(len_bytes.try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return;
        }
        let Ok(payload) = lz4_flex::decompress_size_prepended(compressed) else {
            return;
        };
        if payload.len() < 8 {
            return;
        }
        let exec_count = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
        let build_count = u32::from_le_bytes(payload[4..8].try_into().unwrap()) as usize;
        let expected = 8usize
            .saturating_add(exec_count.saturating_mul(24))
            .saturating_add(build_count.saturating_mul(BUILD_EVAL_BYTES));
        if expected != payload.len()
            || exec_count > MAX_EXEC_ENTRIES
            || build_count > MAX_BUILD_ENTRIES
        {
            return;
        }
        let mut off = 8usize;
        for _ in 0..exec_count {
            let k0 = u64::from_le_bytes(payload[off..off + 8].try_into().unwrap());
            let k1 = u64::from_le_bytes(payload[off + 8..off + 16].try_into().unwrap());
            let s0 = f32::from_le_bytes(payload[off + 16..off + 20].try_into().unwrap());
            let s1 = f32::from_le_bytes(payload[off + 20..off + 24].try_into().unwrap());
            off += 24;
            self.insert_exec((k0, k1), (s0, s1));
        }
        for _ in 0..build_count {
            if let Some((key, val)) = CompactBuildEval::read_from(&payload[off..]) {
                self.insert_build(key, val);
            }
            off += BUILD_EVAL_BYTES;
        }
    }

    fn insert_exec(&mut self, key: Key, scores: Scores) {
        if !scores.0.is_finite() || !scores.1.is_finite() || self.exec_scores.contains_key(&key) {
            return;
        }
        self.exec_order.push_back(key);
        self.exec_scores.insert(key, scores);
        if self.exec_scores.len() > MAX_EXEC_ENTRIES {
            if let Some(old) = self.exec_order.pop_front() {
                self.exec_scores.remove(&old);
            }
        }
        self.dirty = true;
    }

    fn insert_build(&mut self, key: Key, val: CompactBuildEval) {
        if !val.dps.is_finite() || !val.life.is_finite() || self.build_evals.contains_key(&key) {
            return;
        }
        self.build_order.push_back(key);
        self.build_evals.insert(key, val);
        if self.build_evals.len() > MAX_BUILD_ENTRIES {
            if let Some(old) = self.build_order.pop_front() {
                self.build_evals.remove(&old);
            }
        }
        self.dirty = true;
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let mut exec_keys: Vec<Key> = self
            .exec_order
            .iter()
            .copied()
            .filter(|k| self.exec_scores.contains_key(k))
            .collect();
        let mut build_keys: Vec<Key> = self
            .build_order
            .iter()
            .copied()
            .filter(|k| self.build_evals.contains_key(k))
            .collect();
        let binary = loop {
            let mut payload =
                Vec::with_capacity(8 + exec_keys.len() * 24 + build_keys.len() * BUILD_EVAL_BYTES);
            payload.extend_from_slice(&(exec_keys.len() as u32).to_le_bytes());
            payload.extend_from_slice(&(build_keys.len() as u32).to_le_bytes());
            for &key in &exec_keys {
                let (s0, s1) = self.exec_scores[&key];
                payload.extend_from_slice(&key.0.to_le_bytes());
                payload.extend_from_slice(&key.1.to_le_bytes());
                payload.extend_from_slice(&s0.to_le_bytes());
                payload.extend_from_slice(&s1.to_le_bytes());
            }
            for &key in &build_keys {
                self.build_evals[&key].write_to(key, &mut payload);
            }
            let mut out = MAGIC.to_vec();
            out.extend(lz4_flex::compress_prepend_size(&payload));
            if out.len() <= MAX_DISK_BYTES || (build_keys.len() <= 1 && exec_keys.len() <= 1) {
                break out;
            }
            // Trim oldest 15% of entries to stay within the ~100 MB disk budget.
            let drop_builds = (build_keys.len() / 7).max(1).min(build_keys.len());
            build_keys.drain(..drop_builds);
            let drop_execs = (exec_keys.len() / 7).min(exec_keys.len());
            exec_keys.drain(..drop_execs);
        };
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::durable_io::durable_atomic_write(&self.file, &binary)?;
        self.dirty = false;
        Ok(())
    }
}

static CACHE: OnceLock<Option<Mutex<DiskCache>>> = OnceLock::new();

fn global_cache() -> Option<&'static Mutex<DiskCache>> {
    CACHE
        .get_or_init(|| {
            let config = gd_model::store_cache::CacheConfig::from_env();
            let dir = config.dir.filter(|_| config.enabled)?;
            Some(Mutex::new(DiskCache::open(dir.join("eval-cache-v2.bin"))))
        })
        .as_ref()
}

/// Preload `eval-cache-v2.bin` into the process-wide RAM cache and return the
/// `(exec_entries, build_entries)` currently warm in memory.
pub fn warm() -> (usize, usize) {
    let Some(cache) = global_cache() else {
        return (0, 0);
    };
    let guard = cache.lock().unwrap();
    (guard.exec_scores.len(), guard.build_evals.len())
}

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
    let Some(cache) = global_cache() else {
        return (compute(), false);
    };
    let mut h = Hasher128::new(0x4558_4543_5F56_3032);
    h.eval_prefix(ev, build, level, main_skill);
    h.u32(u32::from(clear));
    h.str(matrix.aggregation.name());
    if let Some(t) = &matrix.primary_target {
        h.str(t);
    }
    if let Some(e) = &matrix.primary_execution {
        h.str(e);
    }
    h.u32(matrix.floor.map_or(u32::MAX, f32::to_bits));
    h.u64(matrix.targets.len() as u64);
    for spec in &matrix.targets {
        h.str(spec.name);
        h.target(&spec.target);
        h.f32(spec.weight);
    }
    h.u64(matrix.executions.len() as u64);
    for spec in &matrix.executions {
        h.str(&spec.name);
        h.f32(spec.weight);
        h.u64(spec.profile.duration_seconds.to_bits());
        h.f32(spec.profile.movement_loss);
        h.u32(spec.profile.max_apm.map_or(u32::MAX, f32::to_bits));
        h.f32(spec.profile.ready_delay_seconds);
        h.f32(spec.profile.cooldown_utilization);
    }
    h.rotation(Some(rotation));
    let key = h.finish();
    if let Some(scores) = cache.lock().unwrap().exec_scores.get(&key).copied() {
        return (scores, true);
    }
    let scores = compute();
    cache.lock().unwrap().insert_exec(key, scores);
    (scores, false)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cached_build_result(
    ev: &Evaluator<'_>,
    build: &Build,
    level: u32,
    main_skill: Option<&str>,
    target: &TargetProfile,
    rotation: Option<&RotationConfig>,
    compute: impl FnOnce() -> BuildResult,
) -> (BuildResult, bool) {
    let Some(cache) = global_cache() else {
        return (compute(), false);
    };
    let mut h = Hasher128::new(0x4255_494C_445F_5632);
    h.eval_prefix(ev, build, level, main_skill);
    h.target(target);
    h.rotation(rotation);
    let key = h.finish();
    if let Some(compact) = cache.lock().unwrap().build_evals.get(&key).copied() {
        return (compact.to_build_result(), true);
    }
    let result = compute();
    let compact = CompactBuildEval::from_result(&result);
    cache.lock().unwrap().insert_build(key, compact);
    (result, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_eval_cache_round_trips_exec_and_build_entries() {
        let workspace = std::env::temp_dir().join(format!(
            "gdmm-eval-cache-v2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = workspace.join("eval-cache-v2.bin");
        let mut cache = DiskCache::open(file.clone());
        let key = (0x1234_5678_9abc_def0, 0xfedc_ba98_7654_3210);
        let scores = (1311.0984, 0.00021347138);
        cache.insert_exec(key, scores);
        let mut sample = BuildResult::default();
        sample.dps = 123_456.5;
        sample.sheet.life = 14_200.0;
        sample.sheet.oa = 3100.0;
        sample.sheet.resists[2] = 112.0;
        sample.sheet.max_resists[2] = 85.0;
        sample.leech.health_per_second = 640.0;
        sample.resists_ok = true;
        cache.insert_build(key, CompactBuildEval::from_result(&sample));
        cache.flush().unwrap();

        let reloaded = DiskCache::open(file.clone());
        assert_eq!(reloaded.exec_scores.get(&key), Some(&scores));
        let restored = reloaded.build_evals[&key].to_build_result();
        assert_eq!(restored.dps, 123_456.5);
        assert_eq!(restored.sheet.life, 14_200.0);
        assert_eq!(restored.sheet.resists[2], 112.0);
        assert_eq!(restored.leech.health_per_second, 640.0);
        assert!(restored.resists_ok);

        std::fs::write(&file, MAGIC).unwrap();
        let corrupt = DiskCache::open(file);
        assert!(corrupt.exec_scores.is_empty());
        assert!(corrupt.build_evals.is_empty());
        let _ = std::fs::remove_dir_all(workspace);
    }
}
