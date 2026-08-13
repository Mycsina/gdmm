//! Declared instance definitions (`data/instances/*.json`): the predeclared
//! contract a study instance is executed under.
//!
//! Everything search-affecting about an instance lives in this one file —
//! the classes and skill, the target/scenario profile, the search
//! configuration (objective, preset, mode, archive epsilons, hypervolume
//! reference, rotation), and the confidence manifest of the mechanics the
//! instance exercises. The declared `definition_hash` is verified at load
//! time (and again at fingerprint time); the runner refuses to run a file
//! whose declared hash no longer matches, so instances can never change
//! silently after a lineage started.
//!
//! The file is the single source of truth for the search: the CLI layer
//! must fold any search-affecting option into the declared `search` block
//! instead of passing it ad hoc, otherwise the search-configuration hash
//! would not cover it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::study::canonical::{CanonicalHash, canonical_json_hash};
use crate::study::path::validate_component;

pub const INSTANCE_SCHEMA: &str = "gdmm-instance-v1";
pub const CONFIDENCE_SCHEMA: &str = "gdmm-confidence-manifest-v1";
/// Length of the enemy resistance vector (the ten damage types).
pub const N_ENEMY_RESISTS: usize = 10;
pub const SEARCH_MODES: [&str; 2] = ["coordinate", "alns"];

/// How much trust the study currently has in a mechanic's evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfidenceLevel {
    /// The mechanic's model terms are verified against in-game captures.
    Verified,
    /// The mechanic is calibrated against captures but not fully verified.
    CaptureCalibrated,
    /// The mechanic is implemented and unit-tested but has no capture
    /// evidence yet (for example pet stats until pet captures land).
    EvaluatorOnly,
}

/// The kind of evidence backing a mechanic's confidence level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceKind {
    /// A data-rule audit (M1 coverage).
    DataRule,
    /// A repository unit test.
    UnitTest,
    /// An in-game capture (M21a campaign).
    GameCapture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfidenceEvidence {
    pub kind: EvidenceKind,
    /// Test name, capture path, or rule id.
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MechanicConfidence {
    pub mechanic: String,
    pub level: ConfidenceLevel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<ConfidenceEvidence>,
}

/// The per-instance trust manifest: every mechanic the instance exercises
/// with its current trust level. An instance with no capture-backed
/// mechanics declares so explicitly rather than implying verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfidenceManifest {
    pub schema: String,
    pub mechanics: Vec<MechanicConfidence>,
}

/// How the instance's initial build comes to exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InstanceInitialization {
    /// Reuse an M5 archetype fixture's class/gear seed.
    ArchetypeFixture { fixture: String },
    /// Resolve a GrimTools build link into a spec via the resolve
    /// subcommand before running.
    Grimtools { link: String },
    /// Search from scratch.
    Scratch,
}

/// The declared hypervolume definition: the fixed reference point and the
/// dimension subset. The reference is declared before the study and never
/// derived from the best observed front, or hypervolume becomes
/// incomparable across budget rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HypervolumeDefinition {
    pub dimensions: Vec<String>,
    pub reference: BTreeMap<String, f64>,
}

/// Rotation-mode parameters for rotation instances; `skills` is the
/// priority list (the instance's optional rotation skills).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RotationDefinition {
    pub skills: Vec<String>,
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_actions_per_minute: Option<f64>,
    pub movement_uptime_loss: f64,
}

/// The declared search configuration. Its canonical JSON is the
/// search-configuration hash recorded in every checkpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchDefinition {
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub search_mode: String,
    pub archive_epsilons: BTreeMap<String, f64>,
    pub hypervolume: HypervolumeDefinition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<RotationDefinition>,
    /// M21g gear locks: hard requirements on equipped base items (see the
    /// search's --lock-item). Empty (the default) keeps the search free.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_items: Vec<LockItemDefinition>,
}

/// M21g: one declared gear lock ("fragment[:count]" under --lock-item).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockItemDefinition {
    pub fragment: String,
    #[serde(default = "default_lock_count")]
    pub count: u32,
}

fn default_lock_count() -> u32 {
    1
}

/// The declared target/scenario profile. Its canonical JSON is the
/// target hash recorded in every checkpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetDefinition {
    pub difficulty: String,
    pub enemy_da: f64,
    pub enemy_armor: f64,
    pub enemy_absorption: f64,
    pub enemy_freeze_eligible: bool,
    /// One value per damage type; see [`N_ENEMY_RESISTS`].
    pub enemy_resists: Vec<f64>,
    pub scenarios: Vec<String>,
}

/// The full instance definition. The `definition_hash` field carries the
/// declared hash of the canonical JSON of everything except that field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceDefinition {
    pub schema: String,
    pub name: String,
    pub title: String,
    pub classes: Vec<String>,
    pub main_skill: String,
    pub definition_hash: CanonicalHash,
    pub initialization: InstanceInitialization,
    pub target: TargetDefinition,
    pub search: SearchDefinition,
    pub confidence: ConfidenceManifest,
}

impl InstanceDefinition {
    /// Parse and validate an instance file's bytes. The declared definition
    /// hash is verified here; a mismatch refuses the instance.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let definition: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("parse instance definition JSON: {error}"))?;
        definition.validate()?;
        definition.verify_declared_hash()?;
        Ok(definition)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != INSTANCE_SCHEMA {
            return Err(format!(
                "instance schema must be {INSTANCE_SCHEMA}, got {}",
                self.schema
            ));
        }
        validate_component(&self.name).map_err(|error| format!("instance name: {error}"))?;
        if self.title.trim().is_empty() {
            return Err("instance title must not be empty".to_string());
        }
        if self.classes.is_empty() || self.classes.len() > 2 {
            return Err(format!(
                "instance classes must contain one or two masteries, got {}",
                self.classes.len()
            ));
        }
        for class in &self.classes {
            if class.trim().is_empty() {
                return Err("instance class names must not be empty".to_string());
            }
        }
        let mut unique_classes = self.classes.clone();
        unique_classes.sort();
        unique_classes.dedup();
        if unique_classes.len() != self.classes.len() {
            return Err("instance classes must be distinct".to_string());
        }
        if self.main_skill.trim().is_empty() {
            return Err("instance main_skill must not be empty".to_string());
        }
        if let Some(rotation) = &self.search.rotation {
            validate_unique_nonempty(Some(&rotation.skills), "rotation skills")?;
        }
        self.initialization.validate()?;
        self.target.validate()?;
        self.search.validate()?;
        self.confidence.validate()?;
        Ok(())
    }

    /// Recompute the definition hash over the canonical JSON of everything
    /// except the declared `definition_hash` field.
    pub fn recompute_definition_hash(&self) -> Result<CanonicalHash, String> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| format!("serialize instance for hashing: {error}"))?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| "instance serialized to a non-object".to_string())?;
        object.remove("definition_hash");
        canonical_json_hash(&value)
    }

    /// The target/scenario hash: canonical JSON of the `target` block.
    pub fn target_hash(&self) -> Result<CanonicalHash, String> {
        canonical_json_hash(&self.target)
    }

    /// The search-configuration hash: canonical JSON of the `search` block.
    pub fn search_config_hash(&self) -> Result<CanonicalHash, String> {
        canonical_json_hash(&self.search)
    }

    /// Refuse the instance unless the declared hash matches the recomputed
    /// one. Prevents silent post-hoc instance changes.
    pub fn verify_declared_hash(&self) -> Result<(), String> {
        let recomputed = self.recompute_definition_hash()?;
        if self.definition_hash != recomputed {
            return Err(format!(
                "instance {} declared definition hash {} does not match the recomputed {}; \
                 the definition changed after declaration",
                self.name, self.definition_hash, recomputed
            ));
        }
        Ok(())
    }
}

/// An instance file as loaded from `data/instances/<name>.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceFile {
    name: String,
    definition: InstanceDefinition,
}

impl InstanceFile {
    /// Parse the file and require the definition's `name` to equal the file
    /// stem, so the on-disk identity and the declared identity agree.
    pub fn parse(bytes: &[u8], source_stem: &str) -> Result<Self, String> {
        let definition = InstanceDefinition::parse(bytes)?;
        if definition.name != source_stem {
            return Err(format!(
                "instance file {source_stem}.json declares name {}",
                definition.name
            ));
        }
        Ok(Self {
            name: source_stem.to_string(),
            definition,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn definition(&self) -> &InstanceDefinition {
        &self.definition
    }

    pub fn recompute_definition_hash(&self) -> Result<CanonicalHash, String> {
        self.definition.recompute_definition_hash()
    }

    pub fn verify_declared_hash(&self) -> Result<(), String> {
        self.definition.verify_declared_hash()
    }
}

impl InstanceInitialization {
    fn validate(&self) -> Result<(), String> {
        match self {
            Self::ArchetypeFixture { fixture } if fixture.trim().is_empty() => {
                Err("archetype-fixture initialization must name a fixture".to_string())
            }
            Self::Grimtools { link } if link.trim().is_empty() => {
                Err("grimtools initialization must carry a link".to_string())
            }
            Self::ArchetypeFixture { .. } | Self::Grimtools { .. } | Self::Scratch => Ok(()),
        }
    }
}

impl HypervolumeDefinition {
    fn validate(&self) -> Result<(), String> {
        validate_unique_nonempty(Some(&self.dimensions), "hypervolume dimensions")?;
        if self.reference.is_empty() {
            return Err("hypervolume reference must not be empty".to_string());
        }
        for (dimension, value) in &self.reference {
            if !self.dimensions.contains(dimension) {
                return Err(format!(
                    "hypervolume reference dimension {dimension} is not in dimensions"
                ));
            }
            if !value.is_finite() {
                return Err(format!("hypervolume reference {dimension} must be finite"));
            }
        }
        for dimension in &self.dimensions {
            if !self.reference.contains_key(dimension) {
                return Err(format!(
                    "hypervolume reference is missing dimension {dimension}"
                ));
            }
        }
        Ok(())
    }
}

impl RotationDefinition {
    fn validate(&self) -> Result<(), String> {
        validate_unique_nonempty(Some(&self.skills), "rotation skills")?;
        if !self.seconds.is_finite() || self.seconds <= 0.0 {
            return Err("rotation seconds must be finite and positive".to_string());
        }
        if let Some(mapm) = self.max_actions_per_minute
            && (!mapm.is_finite() || mapm <= 0.0)
        {
            return Err("rotation max_actions_per_minute must be finite and positive".to_string());
        }
        if !self.movement_uptime_loss.is_finite()
            || !(0.0..=1.0).contains(&self.movement_uptime_loss)
        {
            return Err(
                "rotation movement_uptime_loss must be a fraction between 0 and 1".to_string(),
            );
        }
        Ok(())
    }
}

impl SearchDefinition {
    fn validate(&self) -> Result<(), String> {
        if self.objective.trim().is_empty() {
            return Err("search objective must not be empty".to_string());
        }
        if !SEARCH_MODES.contains(&self.search_mode.as_str()) {
            return Err(format!(
                "search mode must be one of {}, got {}",
                SEARCH_MODES.join(", "),
                self.search_mode
            ));
        }
        if self.archive_epsilons.is_empty() {
            return Err("search archive_epsilons must not be empty".to_string());
        }
        for (dimension, epsilon) in &self.archive_epsilons {
            if dimension.trim().is_empty() {
                return Err("search archive epsilon dimensions must not be empty".to_string());
            }
            if !epsilon.is_finite() || *epsilon <= 0.0 {
                return Err(format!(
                    "search archive epsilon {dimension} must be finite and positive"
                ));
            }
        }
        self.hypervolume.validate()?;
        if let Some(rotation) = &self.rotation {
            rotation.validate()?;
        }
        for lock in &self.locked_items {
            if lock.fragment.trim().is_empty() {
                return Err("search locked_items fragments must not be empty".to_string());
            }
            if lock.count == 0 {
                return Err("search locked_items counts must be at least 1".to_string());
            }
        }
        Ok(())
    }
}

impl TargetDefinition {
    fn validate(&self) -> Result<(), String> {
        if self.difficulty.trim().is_empty() {
            return Err("target difficulty must not be empty".to_string());
        }
        for (name, value) in [
            ("enemy_da", self.enemy_da),
            ("enemy_armor", self.enemy_armor),
            ("enemy_absorption", self.enemy_absorption),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("target {name} must be finite and non-negative"));
            }
        }
        if !(0.0..=100.0).contains(&self.enemy_absorption) {
            return Err("target enemy_absorption must be between 0 and 100".to_string());
        }
        if self.enemy_resists.len() != N_ENEMY_RESISTS {
            return Err(format!(
                "target enemy_resists must have exactly {N_ENEMY_RESISTS} values, got {}",
                self.enemy_resists.len()
            ));
        }
        for (index, resist) in self.enemy_resists.iter().enumerate() {
            if !resist.is_finite() {
                return Err(format!("target enemy_resists[{index}] must be finite"));
            }
        }
        validate_unique_nonempty(Some(&self.scenarios), "target scenarios")?;
        Ok(())
    }
}

impl ConfidenceManifest {
    fn validate(&self) -> Result<(), String> {
        if self.schema != CONFIDENCE_SCHEMA {
            return Err(format!(
                "confidence manifest schema must be {CONFIDENCE_SCHEMA}, got {}",
                self.schema
            ));
        }
        if self.mechanics.is_empty() {
            return Err("confidence manifest must declare at least one mechanic".to_string());
        }
        let mut names = Vec::with_capacity(self.mechanics.len());
        for entry in &self.mechanics {
            if entry.mechanic.trim().is_empty() {
                return Err("confidence mechanic names must not be empty".to_string());
            }
            if names.contains(&entry.mechanic) {
                return Err(format!(
                    "confidence manifest declares mechanic {} twice",
                    entry.mechanic
                ));
            }
            names.push(entry.mechanic.clone());
            for evidence in &entry.evidence {
                if evidence.reference.trim().is_empty() {
                    return Err("confidence evidence references must not be empty".to_string());
                }
            }
        }
        Ok(())
    }
}

fn validate_unique_nonempty(values: Option<&Vec<String>>, what: &str) -> Result<(), String> {
    let Some(values) = values else {
        return Ok(());
    };
    if values.is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    let mut seen = Vec::with_capacity(values.len());
    for value in values {
        if value.trim().is_empty() {
            return Err(format!("{what} entries must not be empty"));
        }
        if seen.contains(value) {
            return Err(format!("{what} must be distinct"));
        }
        seen.push(value.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::test_support::{sample_instance, sample_instance_json};

    #[test]
    fn declared_hash_verifies_and_catches_tampering() {
        let mut instance = sample_instance();
        assert!(instance.verify_declared_hash().is_ok());
        instance.main_skill = "Bruising".to_string();
        assert!(instance.verify_declared_hash().is_err());
        instance.definition_hash = instance.recompute_definition_hash().unwrap();
        assert!(instance.verify_declared_hash().is_ok());
    }

    #[test]
    fn parse_round_trips_and_pins_file_stem() {
        let definition = sample_instance();
        let bytes = serde_json::to_vec_pretty(&definition).unwrap();
        let parsed = InstanceFile::parse(&bytes, &definition.name).unwrap();
        assert_eq!(parsed.name(), definition.name.as_str());
        assert_eq!(parsed.definition(), &definition);
        assert!(InstanceFile::parse(&bytes, "other-name").is_err());
    }

    #[test]
    fn wrong_schema_is_rejected() {
        let mut definition = sample_instance();
        definition.schema = "gdmm-instance-v0".to_string();
        assert!(definition.validate().is_err());
    }

    #[test]
    fn invalid_fields_are_rejected() {
        let mut base = sample_instance();

        let mut instance = base.clone();
        instance.name = "../escape".to_string();
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.title = "   ".to_string();
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.classes = vec![];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.classes = vec!["Demo".to_string(), "Demo".to_string()];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.classes = vec!["Demo".to_string(), "Arc".to_string(), "Sol".to_string()];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.main_skill = "".to_string();
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.initialization = InstanceInitialization::ArchetypeFixture {
            fixture: String::new(),
        };
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.target.scenarios = vec![];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.target.scenarios = vec!["celestial".to_string(), "celestial".to_string()];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.target.enemy_resists = vec![0.0; 9];
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.target.enemy_absorption = 120.0;
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.search.archive_epsilons.clear();
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance
            .search
            .archive_epsilons
            .insert("dps".to_string(), 0.0);
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.search.search_mode = "annealing".to_string();
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance.search.hypervolume.reference.remove("clear");
        assert!(instance.validate().is_err());

        let mut instance = base.clone();
        instance
            .search
            .hypervolume
            .reference
            .insert("nope".to_string(), 0.0);
        assert!(instance.validate().is_err());

        let rotation = base.search.rotation.as_mut().unwrap();
        rotation.skills = vec!["Grenado".to_string(), "Grenado".to_string()];
        assert!(base.validate().is_err());

        let mut base = sample_instance();
        base.search.rotation.as_mut().unwrap().seconds = -1.0;
        assert!(base.validate().is_err());

        let mut instance = sample_instance();
        instance.confidence.mechanics = vec![];
        assert!(instance.validate().is_err());

        let mut instance = sample_instance();
        instance
            .confidence
            .mechanics
            .push(instance.confidence.mechanics[0].clone());
        assert!(instance.validate().is_err());

        let mut instance = sample_instance();
        instance.confidence.schema = "wrong".to_string();
        assert!(instance.validate().is_err());
    }

    #[test]
    fn sub_hashes_are_domain_separated() {
        let base = sample_instance();

        let mut target_changed = base.clone();
        target_changed.target.enemy_da += 100.0;
        target_changed.definition_hash = target_changed.recompute_definition_hash().unwrap();
        assert_eq!(
            target_changed.search_config_hash().unwrap(),
            base.search_config_hash().unwrap()
        );
        assert_ne!(
            target_changed.target_hash().unwrap(),
            base.target_hash().unwrap()
        );
        assert_ne!(
            target_changed.recompute_definition_hash().unwrap(),
            base.recompute_definition_hash().unwrap()
        );

        let mut search_changed = base.clone();
        search_changed.search.objective = "balanced".to_string();
        search_changed.definition_hash = search_changed.recompute_definition_hash().unwrap();
        assert_eq!(
            search_changed.target_hash().unwrap(),
            base.target_hash().unwrap()
        );
        assert_ne!(
            search_changed.search_config_hash().unwrap(),
            base.search_config_hash().unwrap()
        );
    }

    #[test]
    fn confidence_levels_round_trip_with_declared_names() {
        let json = serde_json::json!([
            { "mechanic": "cooldown-casting", "level": "verified", "evidence": [] },
            { "mechanic": "conversion", "level": "capture-calibrated", "evidence": [] },
            { "mechanic": "pet-stats", "level": "evaluator-only", "evidence": [] }
        ]);
        let entries: Vec<MechanicConfidence> = serde_json::from_value(json).unwrap();
        assert_eq!(entries[0].level, ConfidenceLevel::Verified);
        assert_eq!(entries[1].level, ConfidenceLevel::CaptureCalibrated);
        assert_eq!(entries[2].level, ConfidenceLevel::EvaluatorOnly);
        let round_trip: serde_json::Value = serde_json::to_value(&entries).unwrap();
        assert_eq!(round_trip[0]["level"], "verified");
        assert_eq!(round_trip[1]["level"], "capture-calibrated");
        assert_eq!(round_trip[2]["level"], "evaluator-only");
        let bad: Result<Vec<MechanicConfidence>, _> =
            serde_json::from_value(serde_json::json!([{ "mechanic": "x", "level": "proven" }]));
        assert!(bad.is_err());
    }

    #[test]
    fn initialization_kinds_round_trip() {
        for (kind, expected) in [
            (
                InstanceInitialization::ArchetypeFixture {
                    fixture: "grenado-caster".to_string(),
                },
                "archetype-fixture",
            ),
            (
                InstanceInitialization::Grimtools {
                    link: "https://www.grimtools.com/calc/x".to_string(),
                },
                "grimtools",
            ),
            (InstanceInitialization::Scratch, "scratch"),
        ] {
            let value = serde_json::to_value(kind.clone()).unwrap();
            assert_eq!(value["kind"], expected);
            let parsed: InstanceInitialization = serde_json::from_value(value).unwrap();
            assert_eq!(parsed, kind);
        }
    }

    #[test]
    fn parse_rejects_a_modified_declared_hash() {
        let bytes = sample_instance_json();
        let parsed = InstanceDefinition::parse(&bytes).unwrap();
        let mut tampered: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        tampered["definition_hash"] = serde_json::Value::String("0".repeat(64));
        assert!(
            InstanceDefinition::parse(serde_json::to_vec(&tampered).unwrap().as_slice()).is_err()
        );
        assert_eq!(
            parsed.recompute_definition_hash().unwrap(),
            parsed.definition_hash
        );
    }

    #[test]
    fn search_locked_items_round_trip_and_are_hashed() {
        let base = sample_instance();
        let mut locked = base.clone();
        locked.search.locked_items = vec![
            LockItemDefinition {
                fragment: "barrelsmith".to_string(),
                count: 2,
            },
            LockItemDefinition {
                fragment: "salvo".to_string(),
                count: 1,
            },
        ];
        locked.definition_hash = locked.recompute_definition_hash().unwrap();
        assert!(locked.validate().is_ok());

        // The search-config hash covers the locks (fail-closed lineage).
        assert_ne!(
            locked.search_config_hash().unwrap(),
            base.search_config_hash().unwrap()
        );

        let json = serde_json::to_value(&locked.search).unwrap();
        let reparsed: SearchDefinition = serde_json::from_value(json).unwrap();
        assert_eq!(reparsed.locked_items, locked.search.locked_items);
        assert_eq!(reparsed.locked_items[0].count, 2);
        assert_eq!(reparsed.locked_items[1].count, 1);

        // The declared count defaults to 1 and an absent list is empty.
        let defaulted: SearchDefinition = serde_json::from_value(serde_json::json!({
            "objective": "dps",
            "search_mode": "alns",
            "archive_epsilons": {"dps": 500.0},
            "hypervolume": {"dimensions": ["dps"], "reference": {"dps": 0.0}},
            "locked_items": [{"fragment": "barrelsmith"}]
        }))
        .unwrap();
        assert_eq!(defaulted.locked_items[0].count, 1);

        // Invalid locks are rejected.
        let mut bad = base.clone();
        bad.search.locked_items = vec![LockItemDefinition {
            fragment: "".to_string(),
            count: 1,
        }];
        assert!(bad.validate().is_err());
        let mut bad = base.clone();
        bad.search.locked_items = vec![LockItemDefinition {
            fragment: "x".to_string(),
            count: 0,
        }];
        assert!(bad.validate().is_err());
    }
}
