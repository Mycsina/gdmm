use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use gd_evaluator::cache::EvalIdentity;
use gd_evaluator::ensemble::{Aggregation, ExecutionSpec, ProfileSpec};
use gd_evaluator::quality::Difficulty;
use gd_model::build_spec::Build;
use gd_model::damage::TargetProfile;
use gd_rotation::RotationConfig;
use gd_survival::SurvivalConfig;

use crate::search::EvalOutcome;

#[derive(Clone, PartialEq)]
pub(crate) struct SurvivalContext {
    scenarios: Vec<(&'static str, f32)>,
    aggregation: Aggregation,
    primary: Option<String>,
    floors: Vec<(String, f32)>,
    difficulty: Difficulty,
}

impl From<&SurvivalConfig> for SurvivalContext {
    fn from(config: &SurvivalConfig) -> Self {
        Self {
            scenarios: config
                .scenarios
                .iter()
                .map(|s| (s.name, s.weight))
                .collect(),
            aggregation: config.aggregation,
            primary: config.primary.clone(),
            floors: config.floors.clone(),
            difficulty: config.difficulty,
        }
    }
}

#[derive(PartialEq)]
pub(crate) enum EvaluationMode {
    Standard,
    Diverse {
        clear: bool,
        survival: Option<SurvivalContext>,
    },
    Survival(SurvivalContext),
    Ensemble {
        clear: bool,
        profiles: Vec<ProfileSpec>,
        aggregation: Aggregation,
        primary: Option<String>,
        floor: Option<f32>,
        min_profile_dps: Vec<(String, f32)>,
        min_clear: Option<f32>,
    },
}

#[derive(PartialEq)]
pub(crate) struct EvaluationContext {
    pub level: u32,
    pub main_skill: Option<String>,
    pub target: TargetProfile,
    pub difficulty: Difficulty,
    pub rotation: Option<RotationConfig>,
    pub execution_profiles: Vec<ExecutionSpec>,
    pub execution_aggregation: Option<Aggregation>,
    pub execution_primary_target: Option<String>,
    pub execution_primary: Option<String>,
    pub execution_floor: Option<f32>,
    pub static_dps: bool,
    pub proc_credit: bool,
    pub mode: EvaluationMode,
}

#[derive(PartialEq)]
pub(crate) struct EvaluationKey<'a> {
    pub hash: u64,
    pub identity: EvalIdentity,
    pub build: &'a Build,
    pub context: EvaluationContext,
}

struct Entry {
    identity: EvalIdentity,
    build: Build,
    context: EvaluationContext,
    result: Arc<OnceLock<EvalOutcome>>,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<u64, Entry>,
    fifo: VecDeque<u64>,
}

static SHARED: Mutex<Option<Cache>> = Mutex::new(None);
// Full results can contain rotation timelines and reports; keep enough
// headroom for large hypothetical searches and cross-search GUI reuse.
const CAPACITY: usize = 131_072;

pub(crate) fn has_data_identity(fingerprint: u64) -> bool {
    static EMPTY_PROVENANCE: OnceLock<u64> = OnceLock::new();
    fingerprint != 0
        && fingerprint
            != *EMPTY_PROVENANCE.get_or_init(|| {
                let empty = gd_model::store_cache::key_from_lines(&["exe:".to_string()]);
                gd_evaluator::hashes::hash_str(0, &empty)
            })
}

pub(crate) fn evaluate(
    key: EvaluationKey<'_>,
    compute: impl FnOnce() -> EvalOutcome,
) -> (EvalOutcome, bool) {
    let entry = {
        let mut guard = SHARED.lock().unwrap();
        let cache = guard.get_or_insert_with(Cache::default);
        use gd_evaluator::hashes::{combine, hash_target};
        let hash = combine(
            combine(
                combine(key.hash, key.identity.semantics_key()),
                key.identity.roll_key(),
            ),
            hash_target(&key.context.target),
        );
        match cache.entries.get(&hash) {
            Some(entry)
                if entry.identity.matches(&key.identity)
                    && entry.build == *key.build
                    && entry.context == key.context =>
            {
                entry.result.clone()
            }
            _ => {
                let result = Arc::new(OnceLock::new());
                if !cache.entries.contains_key(&hash) {
                    if cache.entries.len() == CAPACITY {
                        let oldest = cache.fifo.pop_front().unwrap();
                        cache.entries.remove(&oldest);
                    }
                    cache.fifo.push_back(hash);
                }
                cache.entries.insert(
                    hash,
                    Entry {
                        identity: key.identity,
                        build: key.build.clone(),
                        context: key.context,
                        result: result.clone(),
                    },
                );
                result
            }
        }
    };
    let mut hit = true;
    let outcome = entry.get_or_init(|| {
        hit = false;
        compute()
    });
    (outcome.clone(), hit)
}
