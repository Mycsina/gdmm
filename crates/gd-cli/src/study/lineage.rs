//! Lineage fingerprints: the recorded search-environment identity a
//! checkpoint chain must reproduce before it may resume.
//!
//! A lineage is one warm-start chain (or one cold-start control run) of a
//! single (instance, seed). The fingerprint pins every semantically relevant
//! environment input: the repository state, the binary and lock file, the
//! game data, the instance definition (with its three sub-hashes), the
//! evaluator version, and the per-job seed and thread count. The runner
//! resumes only when the fingerprint it can reproduce today equals the one
//! recorded in the checkpoint; any mismatch moves the old lineage aside.

use std::collections::BTreeMap;
use std::path::Path;

use gd_data::provenance::DataProvenance;
use serde::{Deserialize, Serialize};

use crate::study::canonical::CanonicalHash;
use crate::study::instance::InstanceDefinition;

pub const LINEAGE_SCHEMA: &str = "gdmm-lineage-fingerprint-v1";

/// One loaded game-data archive and its declared hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDataFile {
    pub tag: String,
    pub kind: GameDataFileKind,
    pub sha256: CanonicalHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameDataFileKind {
    Arz,
    Arc,
}

/// Aggregate fingerprint of the declared ARZ/ARC file list: SHA-256 over the
/// sorted `kind:tag:sha256` lines, so file order never matters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameDataHash(CanonicalHash);

impl GameDataHash {
    pub fn of_files(files: &[GameDataFile]) -> Self {
        let mut lines: Vec<String> = files
            .iter()
            .map(|file| {
                let kind = match file.kind {
                    GameDataFileKind::Arz => "arz",
                    GameDataFileKind::Arc => "arc",
                };
                format!("{}:{}:{}", kind, file.tag, file.sha256)
            })
            .collect();
        lines.sort();
        Self(CanonicalHash::digest(lines.join("\n").as_bytes()))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Map a store provenance block onto the declared ARZ/ARC file list.
pub fn game_data_files(provenance: &DataProvenance) -> Vec<GameDataFile> {
    let parse = |sha256: &str| {
        CanonicalHash::parse(sha256.to_string()).expect("provenance hashes are sha256 hex")
    };
    let mut files = Vec::with_capacity(provenance.arz.len() + provenance.arcs.len());
    for file in &provenance.arz {
        files.push(GameDataFile {
            tag: file.tag.clone(),
            kind: GameDataFileKind::Arz,
            sha256: parse(&file.sha256),
        });
    }
    for file in &provenance.arcs {
        files.push(GameDataFile {
            tag: file.tag.clone(),
            kind: GameDataFileKind::Arc,
            sha256: parse(&file.sha256),
        });
    }
    files
}

/// The raw environment inputs, collected once per job, from which the
/// fingerprint is derived. The instance definition is carried live so the
/// three definition hashes can never drift from what was declared.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineageInputs {
    pub git_commit: String,
    pub dirty_tree: bool,
    pub binary_hash: CanonicalHash,
    pub cargo_lock_hash: CanonicalHash,
    pub game_data: Vec<GameDataFile>,
    pub instance: InstanceDefinition,
    pub evaluator_version: String,
}

impl LineageInputs {
    pub fn fingerprint(&self, seed: u64, threads: usize) -> Result<LineageFingerprint, String> {
        self.instance.validate()?;
        self.instance.verify_declared_hash()?;
        let fingerprint = LineageFingerprint {
            schema: LINEAGE_SCHEMA.to_string(),
            git_commit: self.git_commit.clone(),
            dirty_tree: self.dirty_tree,
            binary_hash: self.binary_hash.clone(),
            cargo_lock_hash: self.cargo_lock_hash.clone(),
            game_data_fingerprint: GameDataHash::of_files(&self.game_data),
            data_files: self.game_data.clone(),
            instance_hash: self.instance.recompute_definition_hash()?,
            target_hash: self.instance.target_hash()?,
            search_config_hash: self.instance.search_config_hash()?,
            objective: self.instance.search.objective.clone(),
            preset: self.instance.search.preset.clone(),
            seed,
            threads,
            evaluator_version: self.evaluator_version.clone(),
            archive_epsilons: self.instance.search.archive_epsilons.clone(),
        };
        fingerprint.validate()?;
        Ok(fingerprint)
    }
}

/// The recorded fingerprint embedded in every checkpoint and run report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineageFingerprint {
    pub schema: String,
    pub git_commit: String,
    pub dirty_tree: bool,
    pub binary_hash: CanonicalHash,
    pub cargo_lock_hash: CanonicalHash,
    pub game_data_fingerprint: GameDataHash,
    pub data_files: Vec<GameDataFile>,
    pub instance_hash: CanonicalHash,
    pub target_hash: CanonicalHash,
    pub search_config_hash: CanonicalHash,
    pub objective: String,
    pub preset: Option<String>,
    pub seed: u64,
    pub threads: usize,
    pub evaluator_version: String,
    pub archive_epsilons: BTreeMap<String, f64>,
}

impl LineageFingerprint {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != LINEAGE_SCHEMA {
            return Err(format!(
                "fingerprint schema must be {LINEAGE_SCHEMA}, got {}",
                self.schema
            ));
        }
        validate_git_commit(&self.git_commit)?;
        if self.threads == 0 {
            return Err("fingerprint thread count must be at least 1".to_string());
        }
        if self.game_data_fingerprint != GameDataHash::of_files(&self.data_files) {
            return Err("game-data fingerprint does not match the declared file list".to_string());
        }
        if !self
            .data_files
            .iter()
            .any(|file| file.kind == GameDataFileKind::Arz)
        {
            return Err("fingerprint must declare at least one ARZ archive".to_string());
        }
        if self.objective.is_empty() {
            return Err("fingerprint objective must not be empty".to_string());
        }
        if self.archive_epsilons.is_empty() {
            return Err("fingerprint archive epsilons must not be empty".to_string());
        }
        for (dimension, epsilon) in &self.archive_epsilons {
            if dimension.is_empty() {
                return Err("fingerprint archive epsilon dimension must not be empty".to_string());
            }
            if !epsilon.is_finite() || *epsilon <= 0.0 {
                return Err(format!(
                    "fingerprint archive epsilon {dimension} must be finite and positive"
                ));
            }
        }
        Ok(())
    }

    /// The field names whose values differ from `other`, in a stable order.
    pub fn changed_relative_to(&self, other: &Self) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if self.schema != other.schema {
            changed.push("schema");
        }
        if self.git_commit != other.git_commit {
            changed.push("git_commit");
        }
        if self.dirty_tree != other.dirty_tree {
            changed.push("dirty_tree");
        }
        if self.binary_hash != other.binary_hash {
            changed.push("binary_hash");
        }
        if self.cargo_lock_hash != other.cargo_lock_hash {
            changed.push("cargo_lock_hash");
        }
        if self.game_data_fingerprint != other.game_data_fingerprint {
            changed.push("game_data_fingerprint");
        }
        if self.data_files != other.data_files {
            changed.push("data_files");
        }
        if self.instance_hash != other.instance_hash {
            changed.push("instance_hash");
        }
        if self.target_hash != other.target_hash {
            changed.push("target_hash");
        }
        if self.search_config_hash != other.search_config_hash {
            changed.push("search_config_hash");
        }
        if self.objective != other.objective {
            changed.push("objective");
        }
        if self.preset != other.preset {
            changed.push("preset");
        }
        if self.seed != other.seed {
            changed.push("seed");
        }
        if self.threads != other.threads {
            changed.push("threads");
        }
        if self.evaluator_version != other.evaluator_version {
            changed.push("evaluator_version");
        }
        if self.archive_epsilons != other.archive_epsilons {
            changed.push("archive_epsilons");
        }
        changed
    }
}

/// A fresh lineage identifier for a (instance, seed, run-kind) starting now.
pub fn new_lineage_id(instance: &str, seed: u64, started_unix: u64) -> String {
    format!("{instance}-{seed}-{started_unix}")
}

/// The declared git revision collectors the CLI layer calls once per job.
///
/// `collect_git_revision` runs `git rev-parse HEAD` and
/// `git status --porcelain` against `repo_root`, returning the commit SHA
/// and whether the tree is dirty. Git is required: the study's stop/resume
/// contract fingerprints the exact revision.
pub fn collect_git_revision(repo_root: &Path) -> Result<(String, bool), String> {
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(args)
            .output()
            .map_err(|error| format!("running git {args:?} in {}: {error}", repo_root.display()))
    };
    let rev = run(&["rev-parse", "HEAD"])?;
    if !rev.status.success() {
        return Err(format!(
            "git rev-parse HEAD failed: {}",
            String::from_utf8_lossy(&rev.stderr).trim()
        ));
    }
    let commit = String::from_utf8_lossy(&rev.stdout).trim().to_string();
    validate_git_commit(&commit)?;
    let status = run(&["status", "--porcelain"])?;
    if !status.status.success() {
        return Err(format!(
            "git status --porcelain failed: {}",
            String::from_utf8_lossy(&status.stderr).trim()
        ));
    }
    let dirty = !status.stdout.is_empty();
    Ok((commit, dirty))
}

/// SHA-256 of the running binary.
pub fn collect_binary_hash() -> Result<CanonicalHash, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("locating the current executable: {error}"))?;
    let bytes =
        std::fs::read(&exe).map_err(|error| format!("reading {}: {error}", exe.display()))?;
    Ok(CanonicalHash::digest(&bytes))
}

/// SHA-256 of the workspace `Cargo.lock`.
pub fn collect_cargo_lock_hash(repo_root: &Path) -> Result<CanonicalHash, String> {
    let lock = repo_root.join("Cargo.lock");
    let bytes =
        std::fs::read(&lock).map_err(|error| format!("reading {}: {error}", lock.display()))?;
    Ok(CanonicalHash::digest(&bytes))
}

fn validate_git_commit(value: &str) -> Result<(), String> {
    if value.len() != 40
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!(
            "git commit must be exactly 40 lowercase hexadecimal characters, got {value:?}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::test_support::{sample_fingerprint, sample_inputs, sample_instance};
    use gd_data::provenance::sha256_hex;

    #[test]
    fn fingerprint_pins_every_input_field() {
        let instance = sample_instance();
        let base = sample_fingerprint(&sample_inputs(&instance));

        let mut inputs = sample_inputs(&instance);
        inputs.git_commit = "f".repeat(40);
        let mut changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["git_commit"]);

        inputs = sample_inputs(&instance);
        inputs.dirty_tree = true;
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["dirty_tree"]);

        inputs = sample_inputs(&instance);
        inputs.binary_hash = CanonicalHash::parse("e".repeat(64)).unwrap();
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["binary_hash"]);

        inputs = sample_inputs(&instance);
        inputs.cargo_lock_hash = CanonicalHash::parse("e".repeat(64)).unwrap();
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["cargo_lock_hash"]);

        inputs = sample_inputs(&instance);
        inputs.game_data.push(GameDataFile {
            tag: "gdx1".to_string(),
            kind: GameDataFileKind::Arz,
            sha256: CanonicalHash::parse("e".repeat(64)).unwrap(),
        });
        let fingerprint = inputs.fingerprint(7, 8).unwrap();
        changed = base.changed_relative_to(&fingerprint);
        assert!(changed.contains(&"game_data_fingerprint"));
        assert!(changed.contains(&"data_files"));

        inputs = sample_inputs(&instance);
        inputs.evaluator_version = "2.0.0".to_string();
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["evaluator_version"]);

        let mut instance = sample_instance();
        instance.main_skill = "Bruising".to_string();
        instance.definition_hash = instance.recompute_definition_hash().unwrap();
        inputs = sample_inputs(&instance);
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["instance_hash"]);

        let mut instance = sample_instance();
        instance.target.enemy_da = 3_000.0;
        instance.definition_hash = instance.recompute_definition_hash().unwrap();
        inputs = sample_inputs(&instance);
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["instance_hash", "target_hash"]);

        let mut instance = sample_instance();
        instance.search.search_mode = "alns".to_string();
        instance.definition_hash = instance.recompute_definition_hash().unwrap();
        inputs = sample_inputs(&instance);
        changed = base.changed_relative_to(&inputs.fingerprint(7, 8).unwrap());
        assert_eq!(changed, ["instance_hash", "search_config_hash"]);

        inputs = sample_inputs(&sample_instance());
        changed = base.changed_relative_to(&inputs.fingerprint(9, 8).unwrap());
        assert_eq!(changed, ["seed"]);

        changed = base.changed_relative_to(&inputs.fingerprint(7, 4).unwrap());
        assert_eq!(changed, ["threads"]);
    }

    #[test]
    fn fingerprint_rejects_malformed_inputs() {
        let instance = sample_instance();

        let mut inputs = sample_inputs(&instance);
        inputs.git_commit = "xyz".to_string();
        assert!(inputs.fingerprint(7, 8).is_err());

        let mut inputs = sample_inputs(&instance);
        inputs.game_data.clear();
        assert!(inputs.fingerprint(7, 8).is_err());

        let mut inputs = sample_inputs(&instance);
        inputs.instance.schema = "wrong".to_string();
        assert!(inputs.fingerprint(7, 8).is_err());

        assert!(sample_inputs(&instance).fingerprint(7, 0).is_err());
    }

    #[test]
    fn game_data_hash_is_order_independent() {
        let mut files = vec![
            GameDataFile {
                tag: "root".to_string(),
                kind: GameDataFileKind::Arz,
                sha256: CanonicalHash::parse("a".repeat(64)).unwrap(),
            },
            GameDataFile {
                tag: "gdx1".to_string(),
                kind: GameDataFileKind::Arc,
                sha256: CanonicalHash::parse("b".repeat(64)).unwrap(),
            },
        ];
        let left = GameDataHash::of_files(&files);
        files.reverse();
        assert_eq!(left, GameDataHash::of_files(&files));
        files[0].sha256 = CanonicalHash::parse("c".repeat(64)).unwrap();
        assert_ne!(left, GameDataHash::of_files(&files));
    }

    #[test]
    fn game_data_files_map_from_data_provenance() {
        let provenance = DataProvenance {
            arz: vec![gd_data::provenance::DataFile {
                tag: "root".to_string(),
                path: String::new(),
                sha256: sha256_hex(b"arz"),
            }],
            arcs: vec![gd_data::provenance::DataFile {
                tag: "root".to_string(),
                path: String::new(),
                sha256: sha256_hex(b"arc"),
            }],
            ..Default::default()
        };
        let files = game_data_files(&provenance);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].kind, GameDataFileKind::Arz);
        assert_eq!(files[1].kind, GameDataFileKind::Arc);
    }

    #[test]
    fn lineage_ids_are_scoped_and_distinct() {
        assert_eq!(
            new_lineage_id("grenado", 3, 1_700_000_000),
            "grenado-3-1700000000"
        );
        assert_ne!(
            new_lineage_id("grenado", 3, 1_700_000_000),
            new_lineage_id("grenado", 3, 1_700_000_001)
        );
        assert_ne!(
            new_lineage_id("grenado", 3, 1_700_000_000),
            new_lineage_id("grenado", 4, 1_700_000_000)
        );
    }

    #[test]
    fn git_commit_validation_matches_sha1_shape() {
        assert!(validate_git_commit(&"a".repeat(40)).is_ok());
        assert!(validate_git_commit(&"A".repeat(40)).is_err());
        assert!(validate_git_commit(&"a".repeat(39)).is_err());
        assert!(validate_git_commit("").is_err());
    }
}
