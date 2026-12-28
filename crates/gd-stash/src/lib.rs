//! Native physical inventory, custody journal and authenticated game mailbox.

mod backup;
mod database;
pub mod hmac;
mod identity;
mod item;
pub mod mailbox;
mod migration;
mod offline_transfer;
pub mod protocol;
mod query;
mod schema;
pub mod simulator;
mod transfer;

pub use backup::BackupReport;
pub use database::Vault;
pub use item::{ItemState, PhysicalDescriptor, VaultItem};
pub use migration::MigrationReport;
pub use offline_transfer::OfflineTransferReport;
pub use query::{
    VaultFilter, VaultSummary, default_vault_path, discover_crossover_gdia_db,
    discover_crossover_transfer_stashes, discover_game_transfer_stashes,
};
pub use transfer::{
    Direction, GameSession, IncomingObservation, Operation, OperationState, OutgoingRequest,
    Receipt, ReceiptOutcome, SaveEvidence, Scope, TransferTarget,
};
