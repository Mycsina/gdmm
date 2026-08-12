//! Capture campaign manifest (M21a): the `gdmm-capture-set-v1` schema that
//! binds a character's state saves, screenshots, and observed rolls to the
//! loaded-data fingerprint (docs/capture-protocol.md).
//!
//! Everything is fail-closed: required fields must be present (state
//! discipline is enforced, unknown schema versions are rejected), and a
//! field the owner has not supplied stays "pending" — nothing is ever
//! inferred or fabricated.

use serde::{Deserialize, Serialize};

use crate::rollcorpus::CorpusTriple;

/// The only manifest schema version this tooling accepts.
pub const CAPTURE_SCHEMA: &str = "gdmm-capture-set-v1";

/// A capture set: one character, one data fingerprint, one difficulty, the
/// controlled states, and the observed rolls transcribed from screenshots.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaptureManifest {
    /// Must be exactly [`CAPTURE_SCHEMA`]; anything else is rejected.
    pub schema: String,
    /// Character label, e.g. "sorcerer-lvl100".
    pub character: String,
    /// The M1 data fingerprint (64 hex chars) of the game data the capture
    /// was taken against; compare-capture verifies it against the loaded
    /// data before emitting any term.
    pub game_fingerprint: String,
    /// Game version string recorded at capture time.
    pub game_version: String,
    /// Difficulty the states were captured under.
    pub difficulty: String,
    /// Character level (1-100) all states share.
    pub level: u32,
    /// The main skill the tooltip comparison targets: a record path or a
    /// name fragment. compare-capture requires it to run the ledger.
    #[serde(default)]
    pub main_skill: Option<String>,
    /// The controlled states, one per save/tooltip capture.
    pub states: Vec<CaptureState>,
    /// Roll observations transcribed from item tooltips (may be empty).
    #[serde(default)]
    pub rolls_observed: Vec<RollObservation>,
}

/// One controlled state: the save plus the state-discipline record.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaptureState {
    /// State name (e.g. "naked", "equipped"); must be unique in the set.
    pub name: String,
    /// Save file path, absolute or relative to the manifest file.
    pub save_path: String,
    /// Screenshot paths (may be empty; the key must be present).
    pub screenshots: Vec<String>,
    /// State discipline: every toggle that is on/off during the capture.
    pub toggles: serde_json::Map<String, serde_json::Value>,
    /// State discipline: the shapeshift form state (null, or the form).
    pub form: FormState,
    /// One-line state note (may be empty; the key must be present).
    pub notes: String,
    /// Owner-recorded game values per term key (docs/capture-protocol.md).
    /// A missing key means "pending" — never inferred.
    #[serde(default)]
    pub game_derived: serde_json::Map<String, serde_json::Value>,
}

/// The `form` field: the protocol requires the key to be present and either
/// null or an object — a missing key must fail, not silently read as null.
#[derive(Debug, Clone, Serialize)]
pub enum FormState {
    /// Explicit `form: null` (no shapeshift active).
    Null,
    /// An explicit form record (path or description object).
    Value(serde_json::Value),
}

impl<'de> Deserialize<'de> for FormState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => Ok(FormState::Null),
            other => Ok(FormState::Value(other)),
        }
    }
}

/// One observed roll: the item, its slot, the stat, the tooltip range, and
/// the observed value. `observed` must lie inside `[min, max]`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RollObservation {
    /// Item display name as the tooltip shows it.
    pub item: String,
    /// Friendly slot name ("neck", "ring 1", "main hand", ...).
    pub slot: String,
    /// Friendly stat name ("fire_damage", "fire_percent") or the data field
    /// name ("offensiveFire", "offensiveFireModifier").
    pub stat: String,
    /// The stat's nominal value (tooltip center).
    pub nominal: f32,
    /// The stat's rolled range minimum (tooltip "12 [8-14]" -> 8).
    pub min: f32,
    /// The stat's rolled range maximum (14).
    pub max: f32,
    /// The observed value from the screenshot.
    pub observed: f32,
}

impl CaptureManifest {
    /// Parse and validate a manifest document. Every problem is reported;
    /// unknown schema versions are rejected with a clear error.
    pub fn from_json(json: &str) -> Result<Self, Vec<String>> {
        let manifest: CaptureManifest = serde_json::from_str(json)
            .map_err(|e| vec![format!("manifest is not valid {CAPTURE_SCHEMA} JSON: {e}")])?;
        let problems = manifest.validate();
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(problems)
        }
    }

    /// Validate the manifest under the protocol's fail-closed rules. Returns
    /// every problem found (empty = valid).
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema != CAPTURE_SCHEMA {
            problems.push(format!(
                "unknown manifest schema {:?} (this tooling accepts only {:?})",
                self.schema, CAPTURE_SCHEMA
            ));
        }
        if self.character.trim().is_empty() {
            problems.push("manifest.character must be a non-empty string".to_string());
        }
        if self.game_fingerprint.len() != 64
            || !self.game_fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        {
            problems.push(format!(
                "manifest.game_fingerprint must be the 64-hex M1 data fingerprint (got {:?})",
                self.game_fingerprint
            ));
        }
        if self.game_version.trim().is_empty() {
            problems.push("manifest.game_version must be a non-empty string".to_string());
        }
        if self.difficulty.trim().is_empty() {
            problems.push("manifest.difficulty must be a non-empty string".to_string());
        }
        if !(1..=100).contains(&self.level) {
            problems.push(format!(
                "manifest.level must be 1..=100 (got {})",
                self.level
            ));
        }
        if self.states.is_empty() {
            problems.push("manifest.states must list at least one state".to_string());
        }

        let mut names = std::collections::BTreeSet::new();
        for (i, state) in self.states.iter().enumerate() {
            let at = format!("states[{}] (name {:?})", i, state.name);
            if state.name.trim().is_empty() {
                problems.push(format!("{at}: state name must be non-empty"));
            } else if !names.insert(state.name.clone()) {
                problems.push(format!("{at}: duplicate state name {:?}", state.name));
            }
            if state.save_path.trim().is_empty() {
                problems.push(format!("{at}: save_path must be non-empty"));
            }
            if !state.notes.is_ascii() {
                // notes is a String; the discipline check is presence, which
                // serde enforces. Nothing further to do here.
            }
            for (key, value) in &state.game_derived {
                if !value.is_number() {
                    problems.push(format!(
                        "{at}: game_derived[{key:?}] must be a number (unsupplied fields are \"pending\", never text)"
                    ));
                }
            }
        }

        for (i, roll) in self.rolls_observed.iter().enumerate() {
            let at = format!("rolls_observed[{}]", i);
            if roll.item.trim().is_empty() {
                problems.push(format!("{at}: item must be non-empty"));
            }
            if canonical_slot(&roll.slot).is_none() {
                problems.push(format!(
                    "{at}: unknown slot {:?} (expected one of the gear slots, e.g. \"neck\" or \"main hand\")",
                    roll.slot
                ));
            }
            if canonical_stat(&roll.stat).is_none() {
                problems.push(format!(
                    "{at}: unknown stat {:?} (expected a friendly name like \"fire_damage\" or \"fire_percent\", or a data field name like \"offensiveFire\")",
                    roll.stat
                ));
            }
            if roll.min > roll.max {
                problems.push(format!(
                    "{at}: range [{}, {}] is inverted (min > max)",
                    roll.min, roll.max
                ));
            }
            if roll.min <= roll.max && !(roll.min..=roll.max).contains(&roll.observed) {
                problems.push(format!(
                    "{at}: observed {} lies outside the recorded range [{}, {}]",
                    roll.observed, roll.min, roll.max
                ));
            }
            if roll.min <= roll.max && !(roll.min..=roll.max).contains(&roll.nominal) {
                problems.push(format!(
                    "{at}: nominal {} lies outside the recorded range [{}, {}]",
                    roll.nominal, roll.min, roll.max
                ));
            }
        }
        problems
    }
}

/// Known stat bases: the ten damage types plus "elemental" (which splits
/// 1/3 each into fire/cold/lightning) and "life" (the data's spelling of
/// vitality).
fn is_known_stat_base(base: &str) -> bool {
    base.eq_ignore_ascii_case("elemental")
        || base.eq_ignore_ascii_case("life")
        || crate::damage::TYPE_NAMES
            .iter()
            .any(|name| name.eq_ignore_ascii_case(base))
}

/// Canonical stat keys used by the compare table and the roll corpus:
/// `{type}_damage` (flat) and `{type}_percent`. Accepts the manifest's
/// friendly names ("fire_damage", "fire_percent"), the offensive field
/// names ("offensiveFire", "offensiveFireMin", "offensiveFireMax",
/// "offensiveFireModifier", "offensiveElementalModifier", ...), and any
/// other data field name as written ("characterDefensiveAbility",
/// "defensiveAether", "augmentSkillLevel1") — the underscore is reserved
/// for the friendly scheme, and game field names never contain one.
/// Unknown names map to `None` — never a guess.
pub fn canonical_stat(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(rest) = name.strip_prefix("offensive") {
        let (base, kind) = rest
            .strip_suffix("Modifier")
            .map(|b| (b, "percent"))
            .or_else(|| rest.strip_suffix("Min").map(|b| (b, "damage")))
            .or_else(|| rest.strip_suffix("Max").map(|b| (b, "damage")))
            .unwrap_or((rest, "damage"));
        if is_known_stat_base(base) {
            return Some(format!("{}_{}", base.to_ascii_lowercase(), kind));
        }
        // Unknown offensive base: fall through to the generic field-name
        // reference so exact names (e.g. offensiveTotalResistance) stay
        // addressable.
    }
    if let Some((base, kind)) = name.rsplit_once('_')
        && (kind.eq_ignore_ascii_case("damage") || kind.eq_ignore_ascii_case("percent"))
        && is_known_stat_base(base)
    {
        return Some(format!(
            "{}_{}",
            base.to_ascii_lowercase(),
            kind.to_ascii_lowercase()
        ));
    }
    // Generic data-field reference: an identifier-like name without
    // underscores maps to its lowercased self, matching the corpus's vocab
    // names exactly. A bare damage-type name is rejected: "fire" alone is
    // ambiguous between fire_damage and fire_percent.
    if !name.contains('_')
        && !is_known_stat_base(name)
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Some(name.to_ascii_lowercase());
    }
    None
}

/// Canonical slot names: the save's slot labels ("Head", "Amulet", ...,
/// "Main Hand", "Off Hand"). Friendly manifest names map onto them; unknown
/// names map to `None`.
pub fn canonical_slot(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "head" => Some("Head"),
        "neck" | "amulet" => Some("Amulet"),
        "chest" => Some("Chest"),
        "legs" => Some("Legs"),
        "feet" => Some("Feet"),
        "hands" => Some("Hands"),
        "ring" | "ring1" | "ring_1" | "ring 1" => Some("Ring 1"),
        "ring2" | "ring_2" | "ring 2" => Some("Ring 2"),
        "waist" | "belt" => Some("Waist"),
        "shoulders" => Some("Shoulders"),
        "medal" => Some("Medal"),
        "relic" => Some("Relic"),
        "main" | "weapon" | "mainhand" | "main_hand" | "main hand" => Some("Main Hand"),
        "off" | "offhand" | "off_hand" | "off hand" => Some("Off Hand"),
        _ => None,
    }
}

/// Damage-type keys used in term keys: the display name lowercased
/// ("physical", "fire", "lightning", ...).
pub fn type_key(t: u8) -> String {
    crate::damage::type_name(t).to_ascii_lowercase()
}

/// The outcome of attaching one roll observation to the corpus.
#[derive(Debug, Clone, PartialEq)]
pub enum ObservedMatch<'a> {
    /// Exactly one corpus triple matches the observation.
    Matched { triple: &'a CorpusTriple },
    /// No triple matches; the reason states what was searched for.
    Unmatched { reason: String },
    /// Several triples match; the observation cannot be attached without
    /// guessing which one.
    Ambiguous { candidates: Vec<&'a CorpusTriple> },
}

/// Attach a roll observation to the corpus triple it describes: same
/// canonical slot and stat, and the recorded range/nominal within half a
/// unit of the data-derived range (tooltips display rounded ranges). Fail
/// closed: no heuristic loosening, and ambiguity is reported, not resolved
/// by picking.
pub fn match_observation<'a>(
    obs: &RollObservation,
    triples: &'a [CorpusTriple],
) -> ObservedMatch<'a> {
    let Some(slot) = canonical_slot(&obs.slot) else {
        return ObservedMatch::Unmatched {
            reason: format!("unknown slot {:?}", obs.slot),
        };
    };
    let Some(stat) = canonical_stat(&obs.stat) else {
        return ObservedMatch::Unmatched {
            reason: format!("unknown stat {:?}", obs.stat),
        };
    };
    let candidates: Vec<&CorpusTriple> = triples
        .iter()
        .filter(|t| {
            canonical_slot(&t.slot).is_some_and(|s| s == slot)
                && canonical_stat(&t.stat).as_deref() == Some(stat.as_str())
                && (t.min - obs.min).abs() <= 0.5
                && (t.max - obs.max).abs() <= 0.5
                && (t.nominal - obs.nominal).abs() <= 0.5
        })
        .collect();
    match candidates.len() {
        0 => ObservedMatch::Unmatched {
            reason: format!(
                "no corpus triple with slot {slot}, stat {stat}, range [{}, {}], nominal {}",
                obs.min, obs.max, obs.nominal
            ),
        },
        1 => ObservedMatch::Matched {
            triple: candidates[0],
        },
        _ => ObservedMatch::Ambiguous { candidates },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(json: &str) -> CaptureManifest {
        CaptureManifest::from_json(json).expect("manifest parses and validates")
    }

    fn base() -> &'static str {
        r#"{
            "schema": "gdmm-capture-set-v1",
            "character": "sorcerer-lvl100",
            "game_fingerprint": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "game_version": "steam-build-24619876",
            "difficulty": "ascendant",
            "level": 100,
            "states": [{
                "name": "naked",
                "save_path": "captures/sorcerer-lvl100/naked/player.gdc",
                "screenshots": [],
                "toggles": {"vindictive_flame": false},
                "form": null,
                "notes": "",
                "game_derived": {"final_tooltip_min.fire": 100.0}
            }],
            "rolls_observed": [{
                "item": "Amulet of X",
                "slot": "neck",
                "stat": "fire_damage",
                "nominal": 12.0,
                "min": 8.0,
                "max": 14.0,
                "observed": 11.0
            }]
        }"#
    }

    #[test]
    fn valid_manifest_passes() {
        let m = manifest(base());
        assert_eq!(m.states.len(), 1);
        assert_eq!(m.states[0].name, "naked");
        assert!(matches!(m.states[0].form, FormState::Null));
        assert_eq!(m.rolls_observed.len(), 1);
    }

    #[test]
    fn unknown_schema_version_is_rejected_with_a_clear_error() {
        let json = base().replace("\"gdmm-capture-set-v1\"", "\"gdmm-capture-set-v2\"");
        let problems = CaptureManifest::from_json(&json).expect_err("rejects v2");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("unknown manifest schema") && p.contains("v2")),
            "{problems:?}"
        );
    }

    #[test]
    fn missing_state_discipline_fields_fail() {
        for field in ["toggles", "form", "notes", "screenshots"] {
            let json = base().replace(&format!("\"{field}\": "), &format!("\"{field}2\": "));
            let err = serde_json::from_str::<CaptureManifest>(&json)
                .expect_err(&format!("missing {field} must fail serde"));
            assert!(
                err.to_string()
                    .contains(&format!("missing field `{field}`")),
                "{field}: {err}"
            );
        }
    }

    #[test]
    fn toggles_discipline_passes_when_empty_but_present() {
        let json = base().replace(
            "\"toggles\": {\"vindictive_flame\": false}",
            "\"toggles\": {}",
        );
        let m = manifest(&json);
        assert!(m.states[0].toggles.is_empty());
    }

    #[test]
    fn form_object_is_accepted_and_null_is_distinct_from_missing() {
        let json = base().replace("\"form\": null", "\"form\": {\"path\": \"x.dbr\"}");
        let m = manifest(&json);
        assert!(matches!(m.states[0].form, FormState::Value(_)));
        // Missing "form" fails deserialization (Option-less custom impl).
        let json = base().replace("\"form\": null,", "");
        let err = serde_json::from_str::<CaptureManifest>(&json).expect_err("missing form");
        assert!(err.to_string().contains("missing field `form`"));
    }

    #[test]
    fn game_derived_values_must_be_numbers() {
        let json = base().replace(
            "\"final_tooltip_min.fire\": 100.0",
            "\"final_tooltip_min.fire\": \"high\"",
        );
        let problems = CaptureManifest::from_json(&json).expect_err("string game value");
        assert!(problems.iter().any(|p| p.contains("game_derived")));
    }

    #[test]
    fn duplicate_state_names_are_rejected() {
        let state = |name: &str| {
            serde_json::json!({
                "name": name,
                "save_path": "captures/x/player.gdc",
                "screenshots": [],
                "toggles": {},
                "form": null,
                "notes": ""
            })
        };
        let json = serde_json::to_string(&serde_json::json!({
            "schema": "gdmm-capture-set-v1",
            "character": "c",
            "game_fingerprint": "a".repeat(64),
            "game_version": "v",
            "difficulty": "ascendant",
            "level": 100,
            "states": [state("naked"), state("naked")]
        }))
        .unwrap();
        let problems = CaptureManifest::from_json(&json).expect_err("duplicate");
        assert!(problems.iter().any(|p| p.contains("duplicate state name")));
    }

    #[test]
    fn roll_observation_integrity_is_enforced() {
        // observed outside the range fails.
        let json = base().replace("\"observed\": 11.0", "\"observed\": 20.0");
        let problems = CaptureManifest::from_json(&json).expect_err("observed out of range");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("outside the recorded range"))
        );

        // inverted range fails.
        let json = base().replace(
            "\"min\": 8.0,\n                \"max\": 14.0",
            "\"min\": 14.0,\n                \"max\": 8.0",
        );
        let problems = CaptureManifest::from_json(&json).expect_err("inverted range");
        assert!(problems.iter().any(|p| p.contains("inverted")));

        // unknown stat fails.
        let json = base().replace("\"stat\": \"fire_damage\"", "\"stat\": \"ice_damage\"");
        let problems = CaptureManifest::from_json(&json).expect_err("unknown stat");
        assert!(problems.iter().any(|p| p.contains("unknown stat")));

        // unknown slot fails.
        let json = base().replace("\"slot\": \"neck\"", "\"slot\": \"back\"");
        let problems = CaptureManifest::from_json(&json).expect_err("unknown slot");
        assert!(problems.iter().any(|p| p.contains("unknown slot")));
    }

    #[test]
    fn canonical_stat_accepts_friendly_and_field_names() {
        for (input, expected) in [
            ("fire_damage", "fire_damage"),
            ("fire_percent", "fire_percent"),
            ("lightning_damage", "lightning_damage"),
            ("offensiveFire", "fire_damage"),
            ("offensiveFireMin", "fire_damage"),
            ("offensiveFireMax", "fire_damage"),
            ("offensiveFireModifier", "fire_percent"),
            ("offensiveElemental", "elemental_damage"),
            ("offensiveElementalModifier", "elemental_percent"),
            ("offensiveLife", "life_damage"),
            ("offensiveLifeModifier", "life_percent"),
            ("FIRE_DAMAGE", "fire_damage"),
            // Exact data-field references (no underscores in game fields).
            ("characterDefensiveAbility", "characterdefensiveability"),
            ("defensiveAether", "defensiveaether"),
            ("augmentSkillLevel1", "augmentskilllevel1"),
            ("offensiveTotalResistance", "offensivetotalresistance"),
        ] {
            assert_eq!(canonical_stat(input).as_deref(), Some(expected), "{input}");
        }
        // Unknown friendly names (underscore scheme with an unknown base or
        // kind), bare type names (ambiguous between _damage and _percent),
        // and empty names are rejected.
        for bad in [
            "ice_damage",
            "fire",
            "lightning",
            "elemental",
            "life",
            "",
            "mana_damage",
            "fire_flat",
        ] {
            assert_eq!(canonical_stat(bad), None, "{bad}");
        }
    }

    #[test]
    fn canonical_slot_accepts_friendly_names() {
        for (input, expected) in [
            ("neck", "Amulet"),
            ("Amulet", "Amulet"),
            ("ring1", "Ring 1"),
            ("Ring 2", "Ring 2"),
            ("main hand", "Main Hand"),
            ("offhand", "Off Hand"),
            ("belt", "Waist"),
        ] {
            assert_eq!(canonical_slot(input), Some(expected), "{input}");
        }
        for bad in ["back", "torso", ""] {
            assert_eq!(canonical_slot(bad), None, "{bad}");
        }
    }

    fn triple(slot: &str, stat: &str, nominal: f32, min: f32, max: f32) -> CorpusTriple {
        CorpusTriple {
            save_label: "T /tmp/s.gdc".to_string(),
            slot: slot.to_string(),
            base: "records/items/gear/x.dbr".to_string(),
            prefix: String::new(),
            suffix: String::new(),
            seed: 1,
            component_seed: 0,
            augment_seed: 0,
            source: crate::rollcorpus::StatSource::Prefix,
            stat: stat.to_string(),
            family: crate::rollcorpus::StatFamily::Damage,
            nominal,
            min,
            max,
            jitter_pct: 20.0,
            scale_pct: 0.0,
            roll: None,
            predicted: None,
            data_fingerprint: "f".repeat(64),
            game_version: "test".to_string(),
        }
    }

    #[test]
    fn match_observation_attaches_only_an_exact_triple() {
        let obs = RollObservation {
            item: "Amulet of X".to_string(),
            slot: "neck".to_string(),
            stat: "fire_damage".to_string(),
            nominal: 12.0,
            min: 8.0,
            max: 14.0,
            observed: 11.0,
        };
        let fire = triple("Amulet", "offensiveFire", 12.0, 8.0, 14.0);
        let fire_max = triple("Amulet", "offensiveFireMax", 12.0, 8.0, 14.0);
        let life = triple("Amulet", "defensiveLife", 12.0, 8.0, 14.0);
        let cold = triple("Amulet", "offensiveCold", 12.0, 8.0, 14.0);
        let wrong_range = triple("Amulet", "offensiveFire", 12.0, 9.0, 15.0);
        let wrong_slot = triple("Head", "offensiveFire", 12.0, 8.0, 14.0);

        // With exactly one fire triple, the observation attaches to it:
        // other stats in the same range do not match.
        let triples = vec![
            fire_max.clone(),
            life.clone(),
            cold.clone(),
            wrong_range.clone(),
            wrong_slot.clone(),
        ];
        match match_observation(&obs, &triples) {
            ObservedMatch::Matched { triple } => {
                assert_eq!(triple.stat, "offensiveFireMax");
                assert_eq!(triple.slot, "Amulet");
            }
            other => panic!("expected a single match, got {other:?}"),
        }

        // Two fire triples in the same range (single and Min/Max spellings
        // canonicalize to the same key) are ambiguous, never picked.
        let triples = vec![fire.clone(), fire_max];
        assert!(matches!(
            match_observation(&obs, &triples),
            ObservedMatch::Ambiguous { .. }
        ));

        // Nothing matches: unmatched with a reason.
        let triples = vec![life, cold, wrong_range, wrong_slot];
        assert!(matches!(
            match_observation(&obs, &triples),
            ObservedMatch::Unmatched { reason } if reason.contains("fire_damage")
        ));
    }
}
