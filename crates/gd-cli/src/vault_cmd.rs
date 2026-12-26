use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use gd_model::items::{SLOTS, Slot};
use gd_stash::{
    ItemState, Vault, VaultFilter, default_vault_path, discover_crossover_gdia_db,
    discover_crossover_transfer_stashes,
};
use serde::Serialize;

#[derive(Args)]
pub(crate) struct VaultArgs {
    /// Override the native vault SQLite path (default: Application Support/gdmm/inventory/vault.sqlite3).
    #[arg(long, global = true)]
    vault: Option<PathBuf>,
    /// Emit machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: VaultCommand,
}

#[derive(Subcommand)]
enum VaultCommand {
    /// Show native vault item counts, reconciliations, and discovered local GDIA / stash paths.
    Status,
    /// Losslessly import items and replica tooltips from a legacy GDIA userdata.db (read-only).
    ImportGdia {
        /// Path to GDIA userdata.db (default: auto-discovered CrossOver bottle).
        #[arg(long)]
        source: Option<PathBuf>,
        /// Optional legacy itemqueue directory containing standalone-viewer-transfer.json.
        #[arg(long)]
        journal_dir: Option<PathBuf>,
        /// Stable source generation identifier for idempotent re-runs.
        #[arg(long, default_value = "gdia-local")]
        source_id: String,
    },
    /// Search physical copies stored in the native vault (matches names, affixes, and tooltip lines).
    Search {
        /// Case-insensitive substring query.
        query: Option<String>,
        /// Filter by equipment slot (requires Grim Dawn game data).
        #[arg(long, value_parser = parse_slot)]
        slot: Option<Slot>,
        /// Only show hardcore items.
        #[arg(long, conflicts_with = "softcore")]
        hardcore: bool,
        /// Only show softcore items.
        #[arg(long, conflicts_with = "hardcore")]
        softcore: bool,
        /// Only show quarantined items instead of available items.
        #[arg(long)]
        quarantined: bool,
        /// Maximum rows to return.
        #[arg(long, default_value_t = 25)]
        limit: u32,
    },
    /// Create a consistent online SQLite backup of the native vault.
    Backup {
        /// Destination SQLite path.
        destination: PathBuf,
    },
}

fn parse_slot(value: &str) -> Result<Slot, String> {
    let compact = |name: &str| name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    let value = compact(value);
    SLOTS
        .iter()
        .copied()
        .find(|slot| compact(slot.name()) == value)
        .ok_or_else(|| {
            let names: Vec<_> = SLOTS.iter().map(Slot::name).collect();
            format!("expected one of {}", names.join(", "))
        })
}

fn resolve_vault_path(override_path: Option<&Path>) -> Result<PathBuf> {
    match override_path {
        Some(path) => Ok(path.to_path_buf()),
        None => default_vault_path(),
    }
}

#[derive(Serialize)]
struct StatusReport {
    vault_path: PathBuf,
    vault_id: String,
    total_items: u64,
    available: u64,
    quarantined: u64,
    softcore: u64,
    hardcore: u64,
    mods: std::collections::BTreeMap<String, u64>,
    active_transfers: u64,
    unresolved_reconciliations: u64,
    inventory_revision: u64,
    discovered_gdia_dbs: Vec<PathBuf>,
    discovered_transfer_stashes: Vec<PathBuf>,
}

#[derive(Serialize)]
struct SearchRow {
    item_id: String,
    display_name: String,
    base_record: String,
    item_seed: Option<u32>,
    hardcore: Option<bool>,
    mod_name: String,
    state: String,
    unresolved_reason: Option<String>,
    replica_lines: Vec<String>,
}

pub(crate) fn run(game_dir: Option<&Path>, args: VaultArgs) -> Result<()> {
    let vault_path = resolve_vault_path(args.vault.as_deref())?;
    match args.cmd {
        VaultCommand::Status => {
            let vault = Vault::open(&vault_path)?;
            let summary = vault.summary()?;
            let report = StatusReport {
                vault_path,
                vault_id: vault.vault_id().to_string(),
                total_items: summary.total_items,
                available: summary.available,
                quarantined: summary.quarantined,
                softcore: summary.softcore,
                hardcore: summary.hardcore,
                mods: summary.mods,
                active_transfers: summary.active_transfers,
                unresolved_reconciliations: summary.unresolved_reconciliations,
                inventory_revision: summary.inventory_revision,
                discovered_gdia_dbs: discover_crossover_gdia_db().unwrap_or_default(),
                discovered_transfer_stashes: discover_crossover_transfer_stashes()
                    .unwrap_or_default(),
            };
            let mut out = io::stdout().lock();
            if args.json {
                serde_json::to_writer_pretty(&mut out, &report)?;
                writeln!(out)?;
            } else {
                writeln!(
                    out,
                    "Vault: {} ({})",
                    report.vault_path.display(),
                    report.vault_id
                )?;
                writeln!(
                    out,
                    "Items: {} total | {} available | {} quarantined | {} SC / {} HC",
                    report.total_items,
                    report.available,
                    report.quarantined,
                    report.softcore,
                    report.hardcore
                )?;
                writeln!(
                    out,
                    "Transfers: {} active | {} unresolved reconciliations | rev {}",
                    report.active_transfers,
                    report.unresolved_reconciliations,
                    report.inventory_revision
                )?;
                if !report.discovered_gdia_dbs.is_empty() {
                    writeln!(out, "\nDiscovered GDIA databases:")?;
                    for p in &report.discovered_gdia_dbs {
                        writeln!(out, "  - {}", p.display())?;
                    }
                }
                if !report.discovered_transfer_stashes.is_empty() {
                    writeln!(out, "\nDiscovered transfer stashes:")?;
                    for p in &report.discovered_transfer_stashes {
                        writeln!(out, "  - {}", p.display())?;
                    }
                }
            }
            Ok(())
        }
        VaultCommand::ImportGdia {
            source,
            journal_dir,
            source_id,
        } => {
            let source_path = match source {
                Some(path) => path,
                None => discover_crossover_gdia_db()
                    .unwrap_or_default()
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "no GDIA userdata.db discovered; pass --source /path/to/userdata.db"
                        )
                    })?,
            };
            let mut vault = Vault::open(&vault_path)?;
            let report = vault
                .migrate_gdia(&source_path, &source_id, journal_dir.as_deref())
                .with_context(|| format!("migrating GDIA database {}", source_path.display()))?;
            let mut out = io::stdout().lock();
            if args.json {
                serde_json::to_writer_pretty(&mut out, &report)?;
                writeln!(out)?;
            } else {
                writeln!(out, "Migrated GDIA database: {}", source_path.display())?;
                writeln!(out, "Target vault: {}", vault_path.display())?;
                writeln!(
                    out,
                    "PlayerItem rows: {} total | {} imported available | {} imported quarantined | {} already migrated",
                    report.legacy_player_item_count,
                    report.imported_available,
                    report.imported_quarantined,
                    report.already_migrated
                )?;
                writeln!(
                    out,
                    "Replica lines: {} total | {} imported | {} orphan retained",
                    report.legacy_replica_line_count,
                    report.imported_replica_lines,
                    report.retained_orphan_replica_lines
                )?;
                writeln!(out, "Legacy journal: {}", report.journal_classification)?;
            }
            Ok(())
        }
        VaultCommand::Search {
            query,
            slot,
            hardcore,
            softcore,
            quarantined,
            limit,
        } => {
            let vault = Vault::open(&vault_path)?;
            let model = if slot.is_some() {
                let dir = super::resolve_game_dir(game_dir.map(Path::to_path_buf))?;
                Some(gd_app::load_model(&dir)?)
            } else {
                None
            };
            let filter = VaultFilter {
                text: query.as_deref(),
                hardcore: if hardcore {
                    Some(true)
                } else if softcore {
                    Some(false)
                } else {
                    None
                },
                state: Some(if quarantined {
                    ItemState::Quarantined
                } else {
                    ItemState::Available
                }),
                slot,
                item_db: model.as_ref().map(|m| &m.items),
                limit: Some(limit),
                ..Default::default()
            };
            let items = vault.query_items(&filter)?;
            let rows: Vec<SearchRow> = items
                .into_iter()
                .map(|item| {
                    let replica_lines = vault
                        .replica_lines(&item.item_id)
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|(_, text)| text)
                        .collect();
                    let base_record = item.descriptor.base_record.clone().unwrap_or_default();
                    SearchRow {
                        display_name: item
                            .display_name
                            .clone()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| base_record.clone()),
                        mod_name: item.descriptor.normalized_mod(),
                        item_seed: item.descriptor.item_seed,
                        hardcore: item.descriptor.hardcore,
                        state: item.state.as_str().to_string(),
                        unresolved_reason: item.unresolved_reason,
                        base_record,
                        item_id: item.item_id,
                        replica_lines,
                    }
                })
                .collect();
            let mut out = io::stdout().lock();
            if args.json {
                serde_json::to_writer_pretty(&mut out, &rows)?;
                writeln!(out)?;
            } else if rows.is_empty() {
                writeln!(
                    out,
                    "No matching items in vault ({}).",
                    vault_path.display()
                )?;
            } else {
                writeln!(out, "Name | Mode | Seed | Base | ID")?;
                for row in &rows {
                    let mode = match row.hardcore {
                        Some(true) => "HC",
                        Some(false) => "SC",
                        None => "?",
                    };
                    let seed = row
                        .item_seed
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "—".into());
                    writeln!(
                        out,
                        "{} | {} | {} | {} | {}",
                        row.display_name, mode, seed, row.base_record, row.item_id
                    )?;
                }
            }
            Ok(())
        }
        VaultCommand::Backup { destination } => {
            if destination == vault_path {
                bail!("backup destination must differ from the active vault path");
            }
            let vault = Vault::open(&vault_path)?;
            let report = vault.backup_to(&destination)?;
            let mut out = io::stdout().lock();
            if args.json {
                serde_json::to_writer_pretty(&mut out, &report)?;
                writeln!(out)?;
            } else {
                writeln!(
                    out,
                    "Backed up vault to {} (logical sha256: {})",
                    destination.display(),
                    report.logical_hash
                )?;
            }
            Ok(())
        }
    }
}
