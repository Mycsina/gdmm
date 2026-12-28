//! Inputs for constrained improvement of one Grim Dawn build.

use super::OwnedSources;
use gd_model::build_policy::{Subsystem, UserPolicy};
use gd_model::build_spec::Build;
use gd_model::rolls::RollMode;
use gd_session::SessionContext;

/// Typed request for the product improve workflow. GUI callers never build a
/// raw SearchConfig or CompiledBuildPolicy.
#[derive(Debug, Clone)]
pub struct ProductImproveRequest {
    pub build: Build,
    pub roll_mode: RollMode,
    pub context: SessionContext,
    pub policy: UserPolicy,
    pub only: Option<String>,
    /// Subsystem selection carried through the product config.
    pub improve_subsystems: Option<Vec<Subsystem>>,
    pub survival: gd_survival::SurvivalConfig,
    /// Selected encounter used for the plot and primary survival score.
    pub selected_encounter: Option<String>,
    pub owned: Option<OwnedSources>,
    /// Soft target for complete-build candidate evaluations across portfolio chains.
    pub budget_evals: Option<u64>,
    pub timeout: std::time::Duration,
    /// When true, run continuously with no time or evaluation limit until
    /// stopped via `stop_and_keep_best()` or `cancel()`.
    pub unlimited: bool,
    pub top_n: usize,
    pub seed: u64,
    pub minimum_practical_dps_percent: Option<f32>,
    pub no_proc_credit: bool,
    /// Original import provenance, retained verbatim. For owned operations the
    /// worker nests this under `character`, separately from authoritative
    /// `owned_sources` metadata derived from the resolved inventory.
    pub source_metadata: Option<serde_json::Value>,
    pub policy_metadata: Option<serde_json::Value>,
}

impl Default for ProductImproveRequest {
    fn default() -> Self {
        Self {
            build: Build::default(),
            roll_mode: RollMode::Nominal,
            context: SessionContext::default(),
            policy: UserPolicy::default(),
            only: None,
            improve_subsystems: None,
            survival: gd_survival::SurvivalConfig {
                primary: Some("sustained-boss".to_string()),
                ..Default::default()
            },
            selected_encounter: None,
            owned: None,
            budget_evals: Some(2_000),
            timeout: std::time::Duration::from_secs(120),
            unlimited: false,
            top_n: 20,
            seed: 42,
            minimum_practical_dps_percent: None,
            no_proc_credit: false,
            source_metadata: None,
            policy_metadata: None,
        }
    }
}
