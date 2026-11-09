//! Capture campaign manifest: the `gdmm-capture-set-v1` schema that
//! binds a character's state saves, screenshots, and observed rolls to the
//! loaded-data fingerprint (docs/capture-protocol.md).
//!
//! Everything is fail-closed: required fields must be present (state
//! discipline is enforced, unknown schema versions are rejected), and a
//! field absent from the capture stays "pending" — nothing is ever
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
    /// The data fingerprint (64 hex chars) of the game data the capture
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
    /// Game values recorded for each term key (docs/capture-protocol.md).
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
                "manifest.game_fingerprint must be the 64-hex data fingerprint (got {:?})",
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
