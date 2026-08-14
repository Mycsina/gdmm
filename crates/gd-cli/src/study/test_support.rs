use std::collections::BTreeMap;

use crate::study::canonical::CanonicalHash;
use crate::study::instance::{
    CONFIDENCE_SCHEMA, ConfidenceLevel, ConfidenceManifest, HypervolumeDefinition, INSTANCE_SCHEMA,
    InstanceDefinition, InstanceInitialization, MechanicConfidence, N_ENEMY_RESISTS,
    RotationDefinition, SearchDefinition, TargetDefinition,
};
use crate::study::lineage::{GameDataFile, GameDataFileKind, LineageFingerprint, LineageInputs};

pub(crate) fn sample_instance() -> InstanceDefinition {
    let mut instance = InstanceDefinition {
        schema: INSTANCE_SCHEMA.to_string(),
        name: "grenado".to_string(),
        title: "Grenado cooldown caster".to_string(),
        classes: vec!["Demolitionist".to_string(), "Arcanist".to_string()],
        main_skill: "Grenado".to_string(),
        definition_hash: CanonicalHash::parse("0".repeat(64)).unwrap(),
        initialization: InstanceInitialization::ArchetypeFixture {
            fixture: "grenado-caster".to_string(),
        },
        target: TargetDefinition {
            difficulty: "ascendant".to_string(),
            enemy_da: 2_500.0,
            enemy_armor: 1_500.0,
            enemy_absorption: 70.0,
            enemy_freeze_eligible: false,
            enemy_resists: vec![0.0; N_ENEMY_RESISTS],
            scenarios: vec!["celestial".to_string()],
        },
        search: SearchDefinition {
            objective: "dps".to_string(),
            preset: Some("celestial-killer".to_string()),
            search_mode: "coordinate".to_string(),
            archive_epsilons: BTreeMap::from([("dps".to_string(), 500.0)]),
            hypervolume: HypervolumeDefinition {
                dimensions: vec![
                    "dps".to_string(),
                    "survival".to_string(),
                    "clear".to_string(),
                ],
                reference: BTreeMap::from([
                    ("dps".to_string(), 0.0),
                    ("survival".to_string(), 0.0),
                    ("clear".to_string(), 0.0),
                ]),
            },
            rotation: Some(RotationDefinition {
                skills: vec!["Grenado".to_string(), "Canister Bomb".to_string()],
                seconds: 30.0,
                max_actions_per_minute: None,
                movement_uptime_loss: 0.0,
            }),
            locked_items: vec![],
        },
        confidence: ConfidenceManifest {
            schema: CONFIDENCE_SCHEMA.to_string(),
            mechanics: vec![
                MechanicConfidence {
                    mechanic: "cooldown-casting".to_string(),
                    level: ConfidenceLevel::CaptureCalibrated,
                    evidence: vec![],
                },
                MechanicConfidence {
                    mechanic: "conversion".to_string(),
                    level: ConfidenceLevel::EvaluatorOnly,
                    evidence: vec![],
                },
            ],
        },
    };
    instance.definition_hash = instance.recompute_definition_hash().unwrap();
    instance
}

pub(crate) fn sample_instance_json() -> Vec<u8> {
    serde_json::to_vec_pretty(&sample_instance()).unwrap()
}

pub(crate) fn sample_inputs(instance: &InstanceDefinition) -> LineageInputs {
    LineageInputs {
        git_commit: "a".repeat(40),
        dirty_tree: false,
        binary_hash: CanonicalHash::parse("b".repeat(64)).unwrap(),
        cargo_lock_hash: CanonicalHash::parse("c".repeat(64)).unwrap(),
        game_data: vec![GameDataFile {
            tag: "root".to_string(),
            kind: GameDataFileKind::Arz,
            sha256: CanonicalHash::parse("d".repeat(64)).unwrap(),
        }],
        instance: instance.clone(),
        evaluator_version: "1.0.0".to_string(),
    }
}

pub(crate) fn sample_fingerprint(inputs: &LineageInputs) -> LineageFingerprint {
    inputs.fingerprint(7, 8).unwrap()
}
