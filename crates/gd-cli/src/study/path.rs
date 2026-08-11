use serde::{Deserialize, Serialize};

use crate::study::checkpoint::RunKind;

/// A portable, slash-separated path stored relative to a study root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StudyRelativePath(String);

impl StudyRelativePath {
    pub fn parse(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        validate(&value)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn join(&self, child: &str) -> Result<Self, String> {
        let joined = format!("{}/{child}", self.0);
        Self::parse(joined)
    }

    /// The live heartbeat file at the study root.
    pub fn status_file() -> Self {
        Self("study-status.json".to_string())
    }

    /// The final summary file at the study root.
    pub fn summary_file() -> Self {
        Self("study-summary.json".to_string())
    }

    /// `<instance>/` — one directory per canonical instance name.
    pub fn instance_dir(instance: &str) -> Result<Self, String> {
        validate_component(instance).map_err(|error| format!("instance name: {error}"))?;
        Ok(Self(instance.to_string()))
    }

    /// `<instance>/instance.json` — the validated definition copy kept with
    /// the study's results for provenance.
    pub fn instance_file(instance: &str) -> Result<Self, String> {
        Self::instance_dir(instance)?.join("instance.json")
    }

    /// `<instance>/seed-<seed:09>/` for warm-start lineages and
    /// `<instance>/cold-seed-<seed:09>/` for cold-start controls, so warm
    /// and cold runs of the same seed never share files.
    pub fn seed_dir(instance: &str, run_kind: RunKind, seed: u64) -> Result<Self, String> {
        let dir = Self::instance_dir(instance)?;
        let prefix = match run_kind {
            RunKind::WarmStart => "seed-",
            RunKind::ColdStart => "cold-seed-",
        };
        dir.join(&format!("{prefix}{seed:09}"))
    }

    /// `<instance>/seed-<seed:09>/checkpoint-<budget:04>s.json` — one
    /// checkpoint per completed budget step of a lineage.
    pub fn checkpoint_path(
        instance: &str,
        run_kind: RunKind,
        seed: u64,
        budget_seconds: u64,
    ) -> Result<Self, String> {
        Self::seed_dir(instance, run_kind, seed)?
            .join(&format!("checkpoint-{budget_seconds:04}s.json"))
    }

    /// `<instance>/seed-<seed:09>/run-<budget:04>s.json` — the per-run
    /// report carrying the best build the next warm-start step resumes from.
    pub fn run_report_path(
        instance: &str,
        run_kind: RunKind,
        seed: u64,
        budget_seconds: u64,
    ) -> Result<Self, String> {
        Self::seed_dir(instance, run_kind, seed)?.join(&format!("run-{budget_seconds:04}s.json"))
    }

    /// `<instance>/superseded-<timestamp>/` — the destination the CLI moves
    /// invalidated lineages into before a new lineage starts.
    pub fn superseded_dir(instance: &str, timestamp: &str) -> Result<Self, String> {
        let dir = Self::instance_dir(instance)?;
        validate_component(timestamp)
            .map_err(|error| format!("supersession timestamp: {error}"))?;
        dir.join(&format!("superseded-{timestamp}"))
    }
}

/// Validate a single path component (an instance name, a timestamp).
pub(crate) fn validate_component(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("component must not be empty".to_string());
    }
    if value.contains('/') || value.contains('\\') || value.contains('\0') {
        return Err(format!(
            "component must be a single portable path segment, got {value:?}"
        ));
    }
    if value == "." || value == ".." {
        return Err(format!("component must not be '.' or '..', got {value:?}"));
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "component must not contain a drive prefix, got {value:?}"
        ));
    }
    Ok(())
}

impl std::fmt::Display for StudyRelativePath {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn validate(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("study path must not be empty".to_string());
    }
    if value.starts_with('/') || value.starts_with('\\') {
        return Err(format!("study path must be relative, got {value:?}"));
    }
    if value.contains('\\') {
        return Err(format!(
            "study path must use portable forward slashes, got {value:?}"
        ));
    }
    if value.contains('\0') {
        return Err("study path must not contain a NUL byte".to_string());
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "study path must not contain a drive prefix, got {value:?}"
        ));
    }
    for component in value.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(format!(
                "study path must not be empty or contain '.'/'..' components, got {value:?}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::checkpoint::RunKind;

    #[test]
    fn only_portable_relative_paths_are_accepted() {
        assert!(StudyRelativePath::parse("results/grenado/checkpoint.json").is_ok());
        for path in [
            "",
            "/tmp/checkpoint.json",
            "../checkpoint.json",
            "results/../checkpoint.json",
            "results//checkpoint.json",
            r"results\checkpoint.json",
            r"C:\checkpoint.json",
        ] {
            assert!(StudyRelativePath::parse(path).is_err(), "accepted {path:?}");
        }
    }

    #[test]
    fn checkpoint_layout_is_deterministic_and_separates_warm_and_cold() {
        let warm_checkpoint =
            StudyRelativePath::checkpoint_path("grenado-cooldown", RunKind::WarmStart, 42, 60)
                .unwrap();
        assert_eq!(
            warm_checkpoint.as_str(),
            "grenado-cooldown/seed-000000042/checkpoint-0060s.json"
        );
        let cold_checkpoint =
            StudyRelativePath::checkpoint_path("grenado-cooldown", RunKind::ColdStart, 42, 900)
                .unwrap();
        assert_eq!(
            cold_checkpoint.as_str(),
            "grenado-cooldown/cold-seed-000000042/checkpoint-0900s.json"
        );
        assert_ne!(warm_checkpoint, cold_checkpoint);

        assert_eq!(
            StudyRelativePath::run_report_path("pet", RunKind::WarmStart, 7, 300)
                .unwrap()
                .as_str(),
            "pet/seed-000000007/run-0300s.json"
        );
        assert_eq!(
            StudyRelativePath::instance_file("pet").unwrap().as_str(),
            "pet/instance.json"
        );
        assert_eq!(
            StudyRelativePath::superseded_dir("pet", "1723400000")
                .unwrap()
                .as_str(),
            "pet/superseded-1723400000"
        );
        assert_eq!(
            StudyRelativePath::status_file().as_str(),
            "study-status.json"
        );
        assert_eq!(
            StudyRelativePath::summary_file().as_str(),
            "study-summary.json"
        );
    }

    #[test]
    fn layout_rejects_unsafe_names_and_components() {
        for name in ["", ".", "..", "a/b", r"a\b", "C:x", "a\0b"] {
            assert!(
                StudyRelativePath::instance_dir(name).is_err(),
                "accepted {name:?}"
            );
            assert!(validate_component(name).is_err(), "accepted {name:?}");
        }
        assert!(StudyRelativePath::superseded_dir("pet", "ts/with/slash").is_err());
        assert!(validate_component("plain-name_2026").is_ok());
    }
}
