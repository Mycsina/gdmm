//! Build registry: the pinned live-data fixtures keyed by game build.
//!
//! Every fixture that locks values against the installed game data (the
//! archetype regression rows, the ARZ census counts, the capture manifests'
//! fingerprint/version pins) is governed by one machine-readable registry
//! file (`fixtures/registry.json`). The registry maps a game build id
//! (e.g. `steam-build-24619876`, from the Steam appmanifest) to the values
//! that were pinned against that build:
//!
//! ```json
//! {
//!   "schema": "gdmm-build-registry-v1",
//!   "builds": {
//!     "steam-build-24619876": {
//!       "game_version": "steam-build-24619876",
//!       "data_fingerprint": "d53bac85...",
//!       "records_total": 82297,
//!       "census": {
//!         "database/database.arz": { "records": 34171, "strings": 82816 },
//!         "gdx1/database/GDX1.arz": { "records": 18453, "strings": 57248 },
//!         "gdx2/database/GDX2.arz": { "records": 16454, "strings": 56690 },
//!         "gdx3/database/GDX3.arz": { "records": 24307, "strings": 70589 }
//!       }
//!     }
//!   }
//! }
//! ```
//!
//! The rules enforced by every live-data test and by the `gdmm fixtures
//! repin` tool:
//!
//! - A live-data test against a build with NO registry entry (or with a
//!   fingerprint that does not match the entry) fails with the actionable
//!   message from [`unpinned_message`] — never with a confusing assertion
//!   diff, and never with a silent pass.
//! - Re-pinning is deliberate and reviewable: `gdmm fixtures repin --plan`
//!   regenerates every locked value against the installed game and writes
//!   the old-pinned vs new-value diff to `fixtures/repin-diff.md`; the human
//!   reviews it, then `gdmm fixtures repin --yes` applies the changes (and
//!   the commit of the diff is the review step). Rows marked unresolved in
//!   the fixtures (`"status": "unresolved-on-<build>"`) are refused and
//!   abort the repin loudly — they can never be silently re-pinned.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Registry schema version; bump on incompatible layout changes.
pub const REGISTRY_SCHEMA: &str = "gdmm-build-registry-v1";

/// The canonical command that re-pins all live-data fixtures.
pub const REPIN_COMMAND: &str = "gdmm fixtures repin";

/// The registry file name inside the fixtures directory.
pub const REGISTRY_FILE: &str = "registry.json";

/// The diff file `repin` writes for human review.
pub const REPIN_DIFF_FILE: &str = "repin-diff.md";

/// ARZ census counts of one database file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArzCounts {
    pub records: usize,
    pub strings: usize,
}

/// The pinned live-data values of one game build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildEntry {
    pub game_version: String,
    /// M1 data fingerprint of the pinned build (see
    /// `gd_data::provenance::DataProvenance::fingerprint`).
    pub data_fingerprint: String,
    /// Total records across all loaded databases, as reported by the
    /// provenance block (`records: 82297`).
    pub records_total: usize,
    /// Per-database census (records, strings), keyed by the archive's
    /// relative path under the game directory.
    pub census: BTreeMap<String, ArzCounts>,
}

/// The registry: game build id -> pinned values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub schema: String,
    pub builds: BTreeMap<String, BuildEntry>,
}

impl Registry {
    /// Load the registry file. A missing file is an error (the fixtures are
    /// not governed by any build without it).
    pub fn load(path: &Path) -> Result<Registry> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading build registry {}", path.display()))?;
        let registry: Registry = serde_json::from_str(&raw)
            .with_context(|| format!("bad build registry {}", path.display()))?;
        if registry.schema != REGISTRY_SCHEMA {
            bail!(
                "registry {} carries schema {}, expected {REGISTRY_SCHEMA}",
                path.display(),
                registry.schema
            );
        }
        Ok(registry)
    }

    /// Save the registry (pretty-printed, stable key order).
    pub fn save(&self, path: &Path) -> Result<()> {
        let raw = serde_json::to_string_pretty(self).context("serializing registry")?;
        std::fs::write(path, raw)
            .with_context(|| format!("writing build registry {}", path.display()))
    }

    /// The pinned entry for a game build id, if any.
    pub fn entry(&self, game_version: &str) -> Option<&BuildEntry> {
        self.builds.get(game_version)
    }
}

/// The pinned build ids known to the registry, for the actionable message.
pub fn pinned_builds(registry: &Registry) -> Vec<&str> {
    registry.builds.keys().map(String::as_str).collect()
}

/// The actionable failure message for an unpinned or fingerprint-mismatched
/// installed build. Every live-data test and the pin-checking commands must
/// fail with this text (or a superset of it) so a game update surfaces as
/// one clear instruction instead of confusing assertion diffs.
pub fn unpinned_message(
    installed_version: &str,
    installed_fingerprint: &str,
    registry_path: &Path,
    pinned: &[&str],
) -> String {
    format!(
        "installed game build {installed_version} (data fingerprint {installed_fingerprint}) is \
         not pinned in {}\n\
         \x20 pinned builds: {}\n\
         \x20 the live-data fixtures were locked against a different build and their values are not \
         comparable\n\
         \x20 run `{REPIN_COMMAND} --plan` to regenerate every locked row against the installed \
         build (writes {}),\n\
         \x20 review the diff, then `{REPIN_COMMAND} --yes` to apply and commit it",
        registry_path.display(),
        if pinned.is_empty() {
            "(none)".to_string()
        } else {
            pinned.join(", ")
        },
        REPIN_DIFF_FILE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_roundtrip_preserves_entries() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("gdmm-registry-test-{}.json", std::process::id()));
        let registry = Registry {
            schema: REGISTRY_SCHEMA.to_string(),
            builds: BTreeMap::from([(
                "steam-build-24619876".to_string(),
                BuildEntry {
                    game_version: "steam-build-24619876".to_string(),
                    data_fingerprint: "d53bac85".to_string(),
                    records_total: 82_297,
                    census: BTreeMap::from([(
                        "database/database.arz".to_string(),
                        ArzCounts {
                            records: 34_171,
                            strings: 82_816,
                        },
                    )]),
                },
            )]),
        };
        registry.save(&path).unwrap();
        let loaded = Registry::load(&path).unwrap();
        assert_eq!(loaded, registry);
        assert_eq!(
            loaded.entry("steam-build-24619876").unwrap().records_total,
            82_297
        );
        assert!(loaded.entry("steam-build-24512838").is_none());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn unpinned_message_names_the_repin_command() {
        let message = unpinned_message(
            "steam-build-24619876",
            "d53bac85",
            Path::new("fixtures/registry.json"),
            &["steam-build-24512838"],
        );
        assert!(message.contains("installed game build steam-build-24619876"));
        assert!(message.contains(REPIN_COMMAND));
        assert!(message.contains("steam-build-24512838"));
        assert!(message.contains("--plan"));
    }

    #[test]
    fn wrong_schema_is_rejected() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "gdmm-registry-schema-test-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"schema": "gdmm-build-registry-v0", "builds": {}}"#,
        )
        .unwrap();
        assert!(Registry::load(&path).is_err());
        std::fs::remove_file(&path).ok();
    }
}
