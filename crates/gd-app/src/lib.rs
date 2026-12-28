//! Typed application boundary for native and command-line front ends.
//!
//! This crate owns filesystem/model orchestration only. Evaluation, policy,
//! legality, confidence, and search remain in their existing crates.

use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};

use anyhow::{Context, Result, bail};

pub mod import;
pub mod parser;
pub mod product;
pub mod workbench;
pub use import::{character_spec, import_save_spec};
pub use parser::parse_build_spec;
pub use product::{
    CompletedImprovement, OwnedSources, ProductAlternative, ProductAssumptions, ProductError,
    ProductImproveRequest, ProductImproveResult, ProductInspection, ProductOperationHandle,
    ProductOutcome, ProductPlotMetrics, ProductTelemetry, ProductWork, ResolvedOwnedSources,
    UnsupportedBaselineEffect, resolve_owned_sources_with_vault, verify_owned_sources_with_vault,
};

/// One loaded typed game model. The owner retains the store because its
/// provenance is the source of the evaluator data identity.
pub struct LoadedModel {
    pub store: gd_model::store::Store,
    pub vocab: gd_model::vocab::StatVocab,
    pub trees: Vec<gd_model::skills::ClassTree>,
    pub items: gd_model::items::ItemDb,
    pub devotions: gd_model::devotions::DevotionDb,
}

impl LoadedModel {
    pub fn data_fingerprint(&self) -> u64 {
        gd_evaluator::hashes::hash_str(0, &self.store.provenance.fingerprint())
    }

    pub fn evaluator(&self) -> gd_evaluator::build::Evaluator<'_> {
        evaluator_from_parts(
            &self.trees,
            &self.items,
            &self.vocab,
            &self.devotions,
            self.data_fingerprint(),
        )
    }

    /// Validate the selected action against the parsed role and the exact
    /// equipped item-grant view. Class-tree membership is restricted to the
    /// build's two selected masteries.
    pub fn validate_main_action(
        &self,
        build: &gd_model::build_spec::Build,
        path: &str,
    ) -> anyhow::Result<gd_model::skills::MainActionRole> {
        validate_main_action(
            &self.trees,
            &self.items,
            &self.vocab,
            &self.devotions,
            build,
            path,
        )
    }
}

pub fn validate_main_action(
    trees: &[gd_model::skills::ClassTree],
    items: &gd_model::items::ItemDb,
    vocab: &gd_model::vocab::StatVocab,
    devotions: &gd_model::devotions::DevotionDb,
    build: &gd_model::build_spec::Build,
    path: &str,
) -> anyhow::Result<gd_model::skills::MainActionRole> {
    let evaluator = evaluator_from_parts(trees, items, vocab, devotions, 0);
    evaluator
        .main_action_role(Some(build), build.classes, path, true)
        .map_err(anyhow::Error::msg)
}

fn evaluator_from_parts<'a>(
    trees: &'a [gd_model::skills::ClassTree],
    items: &'a gd_model::items::ItemDb,
    vocab: &'a gd_model::vocab::StatVocab,
    devotions: &'a gd_model::devotions::DevotionDb,
    data_fingerprint: u64,
) -> gd_evaluator::build::Evaluator<'a> {
    let mut evaluator = gd_evaluator::build::Evaluator {
        trees,
        items,
        vocab,
        constellations: &devotions.constellations,
        star_stats: &devotions.star_stats,
        affinity: &devotions.affinity,
        devotion_names: &devotions.names,
        procs: &devotions.procs,
        sets: &items.sets,
        skill_index: Default::default(),
        item_sets: Default::default(),
        refs: Default::default(),
        sheet_refs: gd_model::charsheet::sheet_refs(vocab),
        roll_mode: gd_model::rolls::RollMode::Nominal,
        imported_slot_rolls: Default::default(),
        data_fingerprint,
        hash_values: std::collections::HashMap::new(),
        cache: Default::default(),
        bonus_cache: Default::default(),
    };
    evaluator.build_index();
    evaluator
}

/// Load the typed model without writing to stdout. Presentation layers decide
/// how to render provenance and timing.
pub fn load_model(game_dir: &Path) -> Result<LoadedModel> {
    load_model_with_cache(game_dir, &gd_model::store_cache::CacheConfig::from_env())
}

pub fn load_model_with_cache(
    game_dir: &Path,
    cache: &gd_model::store_cache::CacheConfig,
) -> Result<LoadedModel> {
    let store = gd_model::store::load_store_cfg(game_dir, true, cache)?;
    let mut vocab = gd_model::vocab::StatVocab::new();
    let trees = gd_model::skills::class_trees(&store, &mut vocab);
    let items = gd_model::items::build_item_db(&store, &mut vocab);
    let devotions = gd_model::devotions::build_devotion_db(&store, &mut vocab);
    #[cfg(debug_assertions)]
    gd_model::audit::reject_unknown(&store).map_err(anyhow::Error::msg)?;
    #[cfg(not(debug_assertions))]
    if std::env::var("GDMM_AUDIT_FIELDS").is_ok() {
        warn_unknown_fields(&store);
    }
    Ok(LoadedModel {
        store,
        vocab,
        trees,
        items,
        devotions,
    })
}

#[cfg(not(debug_assertions))]
fn warn_unknown_fields(store: &gd_model::store::Store) {
    let audit = gd_model::audit::audit_fields(store);
    let mut warned = 0usize;
    for (field, (support, records, _)) in &audit.fields {
        if !matches!(
            support,
            gd_data::coverage::FieldSupport::Unsupported
                | gd_data::coverage::FieldSupport::Unclassified
        ) {
            continue;
        }
        warned += 1;
        if warned > 100 {
            continue;
        }
        let pairs = if *support == gd_data::coverage::FieldSupport::Unsupported {
            &audit.debt_records
        } else {
            &audit.unknown_records
        };
        eprintln!(
            "warning: unknown field {field} on {records} records, e.g. [{}]",
            pairs
                .iter()
                .filter(|(_, candidate)| candidate == field)
                .take(3)
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if warned > 100 {
        eprintln!(
            "warning: ... and {} more unknown fields (see `gdmm coverage`)",
            warned - 100
        );
    }
}

/// Parsed save plus the build-spec representation used by the existing build
/// and improve paths. The spec remains JSON for compatibility with CLI files.
#[derive(Debug, Clone)]
pub struct SaveImport {
    pub character: gd_model::save::SaveCharacter,
    pub spec: serde_json::Value,
    pub data_fingerprint: String,
    pub game_version: String,
}

/// Parse one save and retain its exact source identity. Build-spec shaping is
/// intentionally delegated to the existing CLI-compatible JSON contract by
/// the caller until the full parser is moved behind this boundary.
pub fn parse_save(data: &[u8]) -> Result<gd_model::save::SaveCharacter> {
    gd_model::save::parse_save(data).map_err(anyhow::Error::msg)
}

/// Collect and checked-merge save, transfer-stash, and GDIA sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryBuildReport {
    pub input_sources: usize,
    pub source_fingerprints: usize,
    pub items: usize,
    pub unresolved: usize,
    pub deduplicated: usize,
}

pub fn collect_inventory(
    player: Option<&Path>,
    transfers: &[PathBuf],
    gdia: Option<&Path>,
    items: Option<&gd_model::items::ItemDb>,
) -> Result<(gd_model::inventory::InventorySnapshot, InventoryBuildReport)> {
    collect_inventory_with_reader(player, transfers, gdia, items, &mut |path| {
        std::fs::read(path)
    })
}

fn collect_inventory_with_reader(
    player: Option<&Path>,
    transfers: &[PathBuf],
    gdia: Option<&Path>,
    items: Option<&gd_model::items::ItemDb>,
    read: &mut impl FnMut(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<(gd_model::inventory::InventorySnapshot, InventoryBuildReport)> {
    use gd_data::provenance::sha256_hex;
    use gd_model::inventory::InventorySnapshot;
    if player.is_none() && transfers.is_empty() && gdia.is_none() {
        bail!("inventory-build requires at least one source");
    }
    let mut snapshots = Vec::new();
    if let Some(path) = player {
        let data = read(path).with_context(|| format!("reading player save {}", path.display()))?;
        let save =
            parse_save(&data).with_context(|| format!("parsing player save {}", path.display()))?;
        snapshots.push(InventorySnapshot::from_save(&save, sha256_hex(&data)));
    }
    for path in transfers {
        let data =
            read(path).with_context(|| format!("reading transfer stash {}", path.display()))?;
        let stash = gd_model::transfer::parse_transfer(&data)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("parsing transfer stash {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("transfer path has no UTF-8 file name"))?;
        if !matches!(
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("gst" | "dst" | "cst" | "gsh" | "dsh" | "csh")
        ) {
            bail!(
                "transfer input {} must have a .gst, .dst, .cst, .gsh, .dsh, or .csh extension",
                path.display()
            );
        }
        snapshots.push(InventorySnapshot::from_transfer(
            &stash,
            sha256_hex(&data),
            name,
        ));
    }
    if let Some(path) = gdia {
        let data = read(path).with_context(|| format!("reading GDIA export {}", path.display()))?;
        let items = items.ok_or_else(|| anyhow::anyhow!("GDIA input requires --game-dir"))?;
        let raw = std::str::from_utf8(&data)
            .with_context(|| format!("GDIA export {} is not UTF-8 JSON", path.display()))?;
        let pool = gd_search::item_pool::resolve_physical_pool(raw, items).map_err(|error| {
            anyhow::anyhow!("resolving GDIA export {}: {error}", path.display())
        })?;
        let mut snapshot = pool.into_inventory_snapshot();
        snapshot.add_source("gdia-export.json", sha256_hex(&data));
        snapshots.push(snapshot);
    }
    let mut merged = InventorySnapshot::default();
    let mut deduplicated = 0;
    for snapshot in snapshots {
        let report = merged
            .try_extend(&snapshot)
            .map_err(|error| anyhow::anyhow!("merging inventory sources: {error}"))?;
        deduplicated += report.deduplicated_instance_ids.len();
    }
    Ok((
        merged.clone(),
        InventoryBuildReport {
            input_sources: usize::from(player.is_some())
                + transfers.len()
                + usize::from(gdia.is_some()),
            source_fingerprints: merged.source_fingerprints.len(),
            items: merged.items.len(),
            unresolved: merged.unresolved.len(),
            deduplicated,
        },
    ))
}

pub struct Application {
    model: Arc<LoadedModel>,
    busy: Arc<AtomicBool>,
}

impl Application {
    pub fn new(model: LoadedModel) -> Self {
        let _ = gd_search::warm_evaluation_cache();
        Self {
            model: Arc::new(model),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn model(&self) -> &LoadedModel {
        &self.model
    }

    /// Return the immutable model handle for front-end background work.
    pub fn model_handle(&self) -> Arc<LoadedModel> {
        Arc::clone(&self.model)
    }
}
