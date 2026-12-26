use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    database::{
        Vault, bump_inventory_revision, get_item, insert_item, reconciliation, set_item_state,
    },
    identity::{allocated_id, hash, hex},
    item::{ItemState, PhysicalDescriptor, VaultItem, sqlite_enum},
    mailbox::Mailbox,
    protocol::{Envelope, MessageKind, VERSION, canonical_json, decode_hash, valid_id},
};

const PREPARATION_MS: i64 = 30_000;
const APPLICATION_MS: i64 = 10_000;
const SAVE_MS: i64 = 120_000;

sqlite_enum! {
    Direction { ToGame => "to_game", ToVault => "to_vault" }
}

sqlite_enum! {
    OperationState {
        Reserved => "reserved",
        PreparePublished => "prepare_published",
        Prepared => "prepared",
        ExecutePublished => "execute_published",
        Claimed => "claimed",
        AppliedPendingSave => "applied_pending_save",
        GameOwned => "game_owned",
        Released => "released",
        IncomingPending => "incoming_pending",
        Authorized => "authorized",
        ExtractedPendingSave => "extracted_pending_save",
        Available => "available",
        ReconciliationRequired => "reconciliation_required",
    }
}

impl OperationState {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::GameOwned | Self::Released | Self::Available | Self::ReconciliationRequired
        )
    }

    fn authorization_issued(self) -> bool {
        matches!(
            self,
            Self::ExecutePublished
                | Self::Claimed
                | Self::AppliedPendingSave
                | Self::Authorized
                | Self::ExtractedPendingSave
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub hardcore: bool,
    #[serde(rename = "mod")]
    pub mod_name: String,
}

impl Scope {
    fn matches_descriptor(&self, descriptor: &PhysicalDescriptor) -> bool {
        descriptor.hardcore == Some(self.hardcore) && descriptor.normalized_mod() == self.mod_name
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferTarget {
    /// Shared stash tab, numbered from one.
    pub tab: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameSession {
    pub session_id: String,
    pub game_build: String,
    pub abi_revision: String,
    pub state_revision: u64,
    pub character_id: Option<String>,
    pub scope: Option<Scope>,
    pub multiplayer: Option<bool>,
    pub loading: bool,
    pub waiting: bool,
    pub transfer_open: bool,
    pub shared_tab_count: u32,
    pub staging_tab: u32,
    pub outgoing_tab: u32,
    pub build_verified: bool,
    pub deposit_enabled: bool,
    pub extract_enabled: bool,
    pub lease_expires_at_ms: i64,
}

impl GameSession {
    pub(crate) fn rejection(&self, intent: &TransferIntent, now: i64) -> Option<&'static str> {
        let target = match intent.direction {
            Direction::ToGame => self.outgoing_tab,
            Direction::ToVault => self.staging_tab,
        };
        let enabled = match intent.direction {
            Direction::ToGame => self.deposit_enabled,
            Direction::ToVault => self.extract_enabled,
        };
        if now >= self.lease_expires_at_ms {
            Some("SESSION_EXPIRED")
        } else if !self.build_verified || self.game_build != intent.game_build {
            Some("UNSUPPORTED_BUILD")
        } else if self.abi_revision.is_empty() || self.abi_revision != intent.abi_revision {
            Some("ABI_UNVERIFIED")
        } else if !enabled {
            Some("CAPABILITY_DISABLED")
        } else if self.scope.as_ref() != Some(&intent.scope) {
            Some("SCOPE_MISMATCH")
        } else if self.multiplayer != Some(false) {
            Some("MULTIPLAYER_ACTIVE")
        } else if self.loading || self.waiting {
            Some("GAME_NOT_READY")
        } else if !self.transfer_open {
            Some("STASH_CLOSED")
        } else if self.shared_tab_count < 2
            || !(1..=self.shared_tab_count).contains(&self.staging_tab)
            || !(1..=self.shared_tab_count).contains(&self.outgoing_tab)
            || self.staging_tab == self.outgoing_tab
            || intent.target.tab != target
        {
            Some("INVALID_TAB")
        } else if self.state_revision != intent.expected_state_revision
            || self.character_id.as_deref() != Some(&intent.character_id)
        {
            Some("STALE_GAME_STATE")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutgoingRequest {
    pub op_id: String,
    pub item_id: String,
    pub expected_revision: u64,
    pub content_hash: [u8; 32],
    pub scope: Scope,
    pub target: TransferTarget,
    pub expected_state_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncomingObservation {
    pub placement_id: String,
    pub descriptor: PhysicalDescriptor,
    pub scope: Scope,
    pub target: TransferTarget,
    pub character_id: String,
    pub state_revision: u64,
    pub before_count: u32,
    pub precondition_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransferIntent {
    pub direction: Direction,
    pub item_id: String,
    pub item_revision: u64,
    pub content_hash: String,
    pub quantity: u32,
    pub scope: Scope,
    pub target: TransferTarget,
    pub expected_state_revision: u64,
    pub character_id: String,
    pub game_build: String,
    pub abi_revision: String,
    pub descriptor: PhysicalDescriptor,
    pub placement_id: Option<String>,
}

impl TransferIntent {
    pub(crate) fn fingerprint(&self) -> Result<[u8; 32]> {
        Ok(hash(canonical_json(&serde_json::to_value(self)?)?))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            valid_id(&self.item_id)
                && self.item_revision > 0
                && self.quantity == 1
                && !self.character_id.is_empty()
                && !self.game_build.is_empty()
                && !self.abi_revision.is_empty(),
            "invalid transfer intent"
        );
        ensure!(
            self.descriptor.content_hash()? == decode_hash(&self.content_hash)?,
            "transfer intent content hash mismatch"
        );
        ensure!(
            self.scope.matches_descriptor(&self.descriptor),
            "SCOPE_MISMATCH"
        );
        self.descriptor.validate_for_transfer()?;
        ensure!(
            match (&self.direction, &self.placement_id) {
                (Direction::ToGame, None) => true,
                (Direction::ToVault, Some(id)) => valid_id(id),
                _ => false,
            },
            "invalid physical placement identity"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Authorization {
    pub request_hash: String,
    pub precondition_hash: String,
    pub authorization_id: String,
    pub intent: Option<TransferIntent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum Receipt {
    Prepared {
        request_hash: String,
        precondition_hash: String,
        state_revision: u64,
        before_count: u32,
        expires_at_ms: i64,
    },
    Claimed {
        request_hash: String,
        authorization_id: String,
    },
    Applied {
        request_hash: String,
        direction: Direction,
        content_hash: String,
        quantity: u32,
        tab: u32,
        before_count: u32,
        after_count: u32,
        game_build: String,
        application_verified: bool,
    },
    Rejected {
        request_hash: String,
        code: String,
        mutation_started: bool,
    },
}

impl Receipt {
    fn phase(&self) -> &'static str {
        match self {
            Self::Prepared { .. } => "prepared",
            Self::Claimed { .. } => "claimed",
            Self::Applied {
                direction: Direction::ToGame,
                ..
            } => "applied",
            Self::Applied {
                direction: Direction::ToVault,
                ..
            } => "extracted",
            Self::Rejected { .. } => "rejected",
        }
    }

    pub(crate) fn kind(&self) -> MessageKind {
        match self {
            Self::Prepared { .. } => MessageKind::Prepared,
            Self::Claimed { .. } => MessageKind::Claimed,
            Self::Applied {
                direction: Direction::ToGame,
                ..
            } => MessageKind::Applied,
            Self::Applied {
                direction: Direction::ToVault,
                ..
            } => MessageKind::Extracted,
            Self::Rejected { .. } => MessageKind::Rejected,
        }
    }

    fn request_hash(&self) -> &str {
        match self {
            Self::Prepared { request_hash, .. }
            | Self::Claimed { request_hash, .. }
            | Self::Applied { request_hash, .. }
            | Self::Rejected { request_hash, .. } => request_hash,
        }
    }
}

/// Evidence supplied by the native save verifier. The verifier must compare
/// stable saves for the whole custody boundary, including the source character
/// for extraction. If any material saved field is unreadable, set
/// `complete_physical_match` to false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveEvidence {
    pub session_id: String,
    pub game_build: String,
    pub character_id: String,
    pub scope: Scope,
    pub target: TransferTarget,
    pub direction: Direction,
    pub content_hash: String,
    pub before_count: u32,
    pub after_count: u32,
    pub snapshot_hash: String,
    pub complete_physical_match: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub op_id: String,
    pub item_id: String,
    pub session_id: String,
    pub direction: Direction,
    pub request_hash: [u8; 32],
    pub expected_revision: u64,
    pub state: OperationState,
    pub created_at: i64,
    pub updated_at: i64,
    pub deadline: i64,
    pub terminal: bool,
    pub error_code: Option<String>,
    intent: TransferIntent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptOutcome {
    Advanced(OperationState),
    Duplicate,
    ReconciliationRequired,
}

impl Vault {
    pub fn operation(&self, op_id: &str) -> Result<Option<Operation>> {
        load_operation(&self.connection, op_id)
    }

    pub fn reserve_outgoing(
        &mut self,
        mailbox: &Mailbox,
        request: &OutgoingRequest,
        game: &GameSession,
        now: i64,
    ) -> Result<Operation> {
        ensure!(valid_id(&request.op_id), "invalid outgoing operation ID");
        ensure!(
            game.session_id == mailbox.session_id(),
            "game session mismatch"
        );
        let character = game
            .character_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .context("unknown game character")?;
        let tx = self.write()?;
        let item = get_item(&tx, &request.item_id)?.context("unknown physical item")?;
        let intent = TransferIntent {
            direction: Direction::ToGame,
            item_id: request.item_id.clone(),
            item_revision: request.expected_revision,
            content_hash: hex(&request.content_hash),
            quantity: 1,
            scope: request.scope.clone(),
            target: request.target,
            expected_state_revision: request.expected_state_revision,
            character_id: character.clone(),
            game_build: game.game_build.clone(),
            abi_revision: game.abi_revision.clone(),
            descriptor: item.descriptor,
            placement_id: None,
        };
        let fingerprint = intent.fingerprint()?;
        if let Some(prior) = load_operation(&tx, &request.op_id)? {
            ensure!(
                prior.session_id == mailbox.session_id() && prior.request_hash == fingerprint,
                "IDEMPOTENCY_CONFLICT: reused outgoing operation ID"
            );
            return Ok(prior);
        }
        ensure!(item.revision == request.expected_revision, "STALE_ITEM");
        ensure!(item.state == ItemState::Available, "ITEM_ALREADY_RESERVED");
        ensure!(
            item.content_hash == request.content_hash,
            "STALE_ITEM: content hash changed"
        );
        intent.validate()?;
        let deadline = deadline(now, PREPARATION_MS)?;
        let operation = insert_operation(
            &tx,
            &request.op_id,
            mailbox.session_id(),
            intent,
            OperationState::Reserved,
            now,
            deadline,
        )?;
        set_item_state(&tx, &operation.item_id, ItemState::Reserved, None, now)?;
        queue(
            &tx,
            mailbox,
            &operation,
            MessageKind::Prepare,
            serde_json::to_value(&operation.intent)?,
            now,
            deadline,
        )?;
        tx.commit()?;
        Ok(operation)
    }

    /// Convert one authenticated placement observation into an inaccessible
    /// incoming row. The placement identifier is unique within its game session.
    pub fn observe_incoming(
        &mut self,
        mailbox: &Mailbox,
        envelope: &Envelope,
        game: &GameSession,
        now: i64,
    ) -> Result<Operation> {
        mailbox.verify_tag(envelope)?;
        ensure!(
            envelope.kind == MessageKind::Observed && game.session_id == mailbox.session_id(),
            "invalid placement observation"
        );
        let observation: IncomingObservation = serde_json::from_value(envelope.payload.clone())?;
        let body = canonical_json(&envelope.payload)?;
        let tx = self.write()?;
        let observed_id = &envelope.op_id;
        if let Some(operation) = load_operation(&tx, observed_id)? {
            let previous = game_evidence(&tx, observed_id, "observation")?;
            ensure!(
                operation.session_id == envelope.session_id && previous.as_deref() == Some(&body),
                "IDEMPOTENCY_CONFLICT: reused observation operation ID"
            );
            return Ok(operation);
        }
        mailbox.verify_live(envelope, now)?;
        ensure!(
            valid_id(&observation.placement_id) && observation.before_count > 0,
            "invalid observed placement identity or multiplicity"
        );
        decode_hash(&observation.precondition_hash)?;
        let item_id = allocated_id(&tx)?;
        let item = VaultItem::new(
            item_id.clone(),
            observation.descriptor.clone(),
            ItemState::IncomingPending,
            now,
        )?;
        let intent = TransferIntent {
            direction: Direction::ToVault,
            item_id,
            item_revision: item.revision,
            content_hash: hex(&item.content_hash),
            quantity: 1,
            scope: observation.scope,
            target: observation.target,
            expected_state_revision: observation.state_revision,
            character_id: observation.character_id,
            game_build: game.game_build.clone(),
            abi_revision: game.abi_revision.clone(),
            descriptor: observation.descriptor,
            placement_id: Some(observation.placement_id.clone()),
        };
        intent.validate()?;
        ensure!(
            game.rejection(&intent, now).is_none(),
            "game cannot accept incoming custody operations"
        );
        insert_item(&tx, &item)?;
        tx.execute(
            "INSERT INTO item_origin VALUES (?1, ?2, ?3, ?4)",
            params![
                item.item_id,
                format!("game:{}", mailbox.session_id()),
                observation.placement_id,
                body
            ],
        )?;
        let operation = insert_operation(
            &tx,
            observed_id,
            mailbox.session_id(),
            intent,
            OperationState::IncomingPending,
            now,
            envelope.expires_at_ms,
        )?;
        ensure!(
            record_inbox(&tx, envelope, now)? == InboxOutcome::New,
            "IDEMPOTENCY_CONFLICT: reused placement message identity or sequence"
        );
        save_game_evidence(&tx, observed_id, "observation", &body)?;
        bump_inventory_revision(&tx)?;
        tx.commit()?;
        Ok(operation)
    }

    /// Commit exactly one execution authorization to the outbox. From this
    /// transaction onward an absent or uncertain mutation receipt requires review.
    pub fn authorize(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        game: &GameSession,
        now: i64,
    ) -> Result<OperationState> {
        ensure!(
            game.session_id == mailbox.session_id(),
            "game session mismatch"
        );
        let tx = self.write()?;
        let operation = require_operation(&tx, op_id)?;
        ensure!(
            operation.session_id == mailbox.session_id(),
            "operation session mismatch"
        );
        if operation.state.authorization_issued() || operation.terminal {
            return Ok(operation.state);
        }
        let (kind, next, precondition_hash, authorization_intent) = match operation.state {
            OperationState::Prepared => {
                let receipt = stored_receipt(&tx, op_id, "prepared")?
                    .context("missing preparation receipt")?;
                let Receipt::Prepared {
                    precondition_hash, ..
                } = receipt
                else {
                    anyhow::bail!("invalid preparation receipt");
                };
                (
                    MessageKind::Execute,
                    OperationState::ExecutePublished,
                    precondition_hash,
                    None,
                )
            }
            OperationState::IncomingPending => {
                let bytes = game_evidence(&tx, op_id, "observation")?
                    .context("missing placement observation")?;
                let placement: IncomingObservation = serde_json::from_slice(&bytes)?;
                (
                    MessageKind::Authorize,
                    OperationState::Authorized,
                    placement.precondition_hash,
                    Some(operation.intent.clone()),
                )
            }
            _ => anyhow::bail!(
                "operation cannot authorize from {}",
                operation.state.as_str()
            ),
        };
        let rejection = game
            .rejection(&operation.intent, now)
            .or((now >= operation.deadline).then_some("PREPARATION_EXPIRED"));
        if let Some(error) = rejection {
            release(&tx, &operation, error, now)?;
            tx.commit()?;
            return Ok(OperationState::Released);
        }
        let authorization = Authorization {
            request_hash: hex(&operation.request_hash),
            precondition_hash,
            authorization_id: allocated_id(&tx)?,
            intent: authorization_intent,
        };
        let deadline = deadline(now, APPLICATION_MS)?
            .min(operation.deadline)
            .min(game.lease_expires_at_ms);
        queue(
            &tx,
            mailbox,
            &operation,
            kind,
            serde_json::to_value(authorization)?,
            now,
            deadline,
        )?;
        transition(&tx, &operation, next, None, now, deadline)?;
        tx.commit()?;
        Ok(next)
    }

    /// Publish committed instructions. Failure leaves each unconfirmed message
    /// in the outbox, using the same immutable identity on retry.
    pub fn flush_outbox(&mut self, mailbox: &Mailbox, now: i64) -> Result<usize> {
        let pending: Vec<(String, Vec<u8>, [u8; 32])> = {
            let mut statement = self.connection.prepare(
                "SELECT b.message_id, b.payload, b.payload_hash FROM outbox b
                 JOIN transfer_op o USING (op_id)
                 WHERE o.session_id = ?1 AND b.published_at IS NULL
                   AND ((o.terminal = 0 AND o.deadline > ?2) OR b.message_kind = 'transfer.acknowledged')
                 ORDER BY b.sequence",
            )?;
            statement
                .query_map(params![mailbox.session_id(), now], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut published = 0;
        for (message_id, bytes, payload_hash) in pending {
            ensure!(hash(&bytes) == payload_hash, "outbox payload hash mismatch");
            let envelope = Envelope::decode(&bytes)?;
            ensure!(
                envelope.message_id == message_id,
                "outbox message identity mismatch"
            );
            if now >= envelope.expires_at_ms {
                continue;
            }
            mailbox.publish(&envelope, now)?;
            let tx = self.write()?;
            let operation = require_operation(&tx, &envelope.op_id)?;
            if operation.state == OperationState::Reserved && envelope.kind == MessageKind::Prepare
            {
                transition(
                    &tx,
                    &operation,
                    OperationState::PreparePublished,
                    None,
                    now,
                    operation.deadline,
                )?;
            }
            tx.execute(
                "UPDATE outbox SET published_at = ?1 WHERE message_id = ?2",
                params![now, message_id],
            )?;
            tx.commit()?;
            published += 1;
        }
        Ok(published)
    }

    /// Read all presently published receipts for an operation in causal order.
    /// Authenticated evidence may arrive after expiry or in a different state
    /// following a restart. Incomplete evidence never releases an item.
    pub fn ingest_receipts(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        now: i64,
    ) -> Result<Vec<ReceiptOutcome>> {
        let mut messages = Vec::new();
        for kind in [
            MessageKind::Prepared,
            MessageKind::Claimed,
            MessageKind::Rejected,
            MessageKind::Applied,
            MessageKind::Extracted,
        ] {
            if let Some(message) = mailbox.read_authenticated(kind, op_id)? {
                messages.push(message);
            }
        }
        messages.sort_by_key(|message| message.sequence);
        messages
            .iter()
            .map(|message| self.accept_receipt(mailbox, message, now))
            .collect()
    }

    pub fn accept_receipt(
        &mut self,
        mailbox: &Mailbox,
        envelope: &Envelope,
        now: i64,
    ) -> Result<ReceiptOutcome> {
        mailbox.verify_tag(envelope)?;
        let tx = self.write()?;
        let operation = require_operation(&tx, &envelope.op_id)?;
        ensure!(
            operation.session_id == envelope.session_id,
            "receipt belongs to another operation session"
        );
        let body = canonical_json(&envelope.payload)?;
        let receipt: Receipt = match serde_json::from_value(envelope.payload.clone()) {
            Ok(receipt) => receipt,
            Err(error) => {
                if operation.state.authorization_issued() {
                    quarantine(&tx, &operation, "INVALID_RECEIPT", &envelope.encode()?, now)?;
                    tx.commit()?;
                    return Ok(ReceiptOutcome::ReconciliationRequired);
                }
                return Err(error.into());
            }
        };
        ensure!(
            envelope.kind == receipt.kind(),
            "receipt kind does not match payload"
        );
        let stored = receipt_bytes(&tx, &operation.op_id, receipt.phase())?;
        let inbox = record_inbox(&tx, envelope, now)?;
        if inbox == InboxOutcome::Conflict || stored.as_ref().is_some_and(|prior| *prior != body) {
            quarantine(
                &tx,
                &operation,
                "CONFLICTING_RECEIPT",
                &envelope.encode()?,
                now,
            )?;
            tx.commit()?;
            return Ok(ReceiptOutcome::ReconciliationRequired);
        }
        if stored.is_some() {
            tx.commit()?;
            return Ok(ReceiptOutcome::Duplicate);
        }
        if operation.state == OperationState::ReconciliationRequired {
            store_receipt(&tx, &operation.op_id, receipt.phase(), &body, now)?;
            tx.commit()?;
            return Ok(ReceiptOutcome::ReconciliationRequired);
        }
        let timely = envelope.issued_at_ms >= operation.created_at
            && envelope.issued_at_ms <= now
            && envelope.issued_at_ms < operation.deadline;
        let identity_matches =
            decode_hash(receipt.request_hash()).ok() == Some(operation.request_hash);
        let outcome = if !timely || !identity_matches || inbox == InboxOutcome::Stale {
            quarantine(
                &tx,
                &operation,
                "UNVERIFIED_RECEIPT",
                &envelope.encode()?,
                now,
            )?;
            ReceiptOutcome::ReconciliationRequired
        } else {
            apply_receipt(&tx, &operation, &receipt, envelope.issued_at_ms, now)?
        };
        store_receipt(&tx, &operation.op_id, receipt.phase(), &body, now)?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Commit final custody only after receiving independent saved evidence.
    pub fn confirm_saved(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        evidence: &SaveEvidence,
        now: i64,
    ) -> Result<ReceiptOutcome> {
        let tx = self.write()?;
        let operation = require_operation(&tx, op_id)?;
        ensure!(
            operation.session_id == mailbox.session_id(),
            "save session mismatch"
        );
        let body = canonical_json(&serde_json::to_value(evidence)?)?;
        if let Some(prior) = receipt_bytes(&tx, op_id, "saved")? {
            if prior == body {
                return Ok(ReceiptOutcome::Duplicate);
            }
            quarantine(&tx, &operation, "CONFLICTING_SAVE_EVIDENCE", &body, now)?;
            tx.commit()?;
            return Ok(ReceiptOutcome::ReconciliationRequired);
        }
        let phase = match operation.direction {
            Direction::ToGame => "applied",
            Direction::ToVault => "extracted",
        };
        let applied = stored_receipt(&tx, op_id, phase)?;
        let matching_counts = matches!(applied, Some(Receipt::Applied { before_count, after_count, .. })
            if before_count == evidence.before_count && after_count == evidence.after_count);
        let applied_state = matches!(
            operation.state,
            OperationState::AppliedPendingSave | OperationState::ExtractedPendingSave
        );
        if !applied_state
            || !matching_counts
            || !evidence.complete_physical_match
            || evidence.session_id != operation.session_id
            || evidence.game_build != operation.intent.game_build
            || evidence.character_id != operation.intent.character_id
            || evidence.scope != operation.intent.scope
            || evidence.target != operation.intent.target
            || evidence.direction != operation.direction
            || evidence.content_hash != operation.intent.content_hash
            || decode_hash(&evidence.snapshot_hash).is_err()
        {
            quarantine(&tx, &operation, "SAVE_UNVERIFIED", &body, now)?;
            tx.commit()?;
            return Ok(ReceiptOutcome::ReconciliationRequired);
        }
        let (state, item_state) = match operation.direction {
            Direction::ToGame => (OperationState::GameOwned, ItemState::GameOwned),
            Direction::ToVault => (OperationState::Available, ItemState::Available),
        };
        store_receipt(&tx, op_id, "saved", &body, now)?;
        save_game_evidence(&tx, op_id, "persisted", &body)?;
        set_item_state(&tx, &operation.item_id, item_state, None, now)?;
        transition(&tx, &operation, state, None, now, operation.deadline)?;
        queue(
            &tx,
            mailbox,
            &operation,
            MessageKind::Acknowledged,
            json!({"request_hash": hex(&operation.request_hash), "state": state}),
            now,
            deadline(now, PREPARATION_MS)?,
        )?;
        tx.commit()?;
        Ok(ReceiptOutcome::Advanced(state))
    }

    pub fn cancel_before_execution(&mut self, op_id: &str, now: i64) -> Result<OperationState> {
        let tx = self.write()?;
        let operation = require_operation(&tx, op_id)?;
        if operation.terminal {
            return Ok(operation.state);
        }
        ensure!(
            !operation.state.authorization_issued(),
            "operation has a durable execution authorization"
        );
        release(&tx, &operation, "CANCELLED_BEFORE_EXECUTION", now)?;
        tx.commit()?;
        Ok(OperationState::Released)
    }

    /// Replay mailbox evidence before ending a game session. A pending
    /// authorization is never replayed into another session.
    pub fn recover_session(
        &mut self,
        session_id: &str,
        now: i64,
        session_ended: bool,
    ) -> Result<usize> {
        let tx = self.write()?;
        let ids = {
            let mut statement = tx.prepare(
                "SELECT op_id FROM transfer_op WHERE session_id = ?1 AND terminal = 0
                 AND (?2 OR deadline <= ?3) ORDER BY created_at, op_id",
            )?;
            statement
                .query_map(params![session_id, session_ended, now], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for op_id in &ids {
            let operation = require_operation(&tx, op_id)?;
            if operation.state.authorization_issued() {
                let evidence = json!({"session_ended": session_ended, "last_state": operation.state,
                    "deadline": operation.deadline});
                quarantine(
                    &tx,
                    &operation,
                    "TRANSFER_CUSTODY_UNCERTAIN",
                    &serde_json::to_vec(&evidence)?,
                    now,
                )?;
            } else {
                release(&tx, &operation, "NO_EXECUTION_AUTHORIZATION", now)?;
            }
        }
        tx.commit()?;
        Ok(ids.len())
    }
}

fn deadline(now: i64, duration: i64) -> Result<i64> {
    ensure!(now >= 0, "negative transfer timestamp");
    now.checked_add(duration)
        .context("transfer deadline overflow")
}

fn load_operation(connection: &Connection, op_id: &str) -> Result<Option<Operation>> {
    Ok(connection
        .query_row(
            "SELECT op_id, item_id, session_id, direction, request_hash, expected_revision,
         state, created_at, updated_at, deadline, terminal, error_code, request
         FROM transfer_op WHERE op_id = ?1",
            [op_id],
            |row| {
                let request: Vec<u8> = row.get(12)?;
                let intent = serde_json::from_slice(&request).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        12,
                        rusqlite::types::Type::Blob,
                        Box::new(error),
                    )
                })?;
                Ok(Operation {
                    op_id: row.get(0)?,
                    item_id: row.get(1)?,
                    session_id: row.get(2)?,
                    direction: row.get(3)?,
                    request_hash: row.get(4)?,
                    expected_revision: row.get(5)?,
                    state: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                    deadline: row.get(9)?,
                    terminal: row.get(10)?,
                    error_code: row.get(11)?,
                    intent,
                })
            },
        )
        .optional()?)
}

fn require_operation(connection: &Connection, op_id: &str) -> Result<Operation> {
    load_operation(connection, op_id)?
        .with_context(|| format!("unknown transfer operation {op_id}"))
}

fn insert_operation(
    connection: &Connection,
    op_id: &str,
    session_id: &str,
    intent: TransferIntent,
    state: OperationState,
    now: i64,
    deadline: i64,
) -> Result<Operation> {
    let request_hash = intent.fingerprint()?;
    connection.execute(
        "INSERT INTO transfer_op (op_id, item_id, direction, request_hash, expected_revision,
         session_id, scope, request, state, created_at, updated_at, deadline, terminal)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, 0)",
        params![
            op_id,
            intent.item_id,
            intent.direction,
            request_hash.as_slice(),
            intent.item_revision,
            session_id,
            serde_json::to_vec(&intent.scope)?,
            serde_json::to_vec(&intent)?,
            state,
            now,
            deadline
        ],
    )?;
    connection.execute(
        "INSERT INTO operation_event (op_id, to_state, created_at) VALUES (?1, ?2, ?3)",
        params![op_id, state, now],
    )?;
    require_operation(connection, op_id)
}

fn transition(
    connection: &Connection,
    operation: &Operation,
    next: OperationState,
    reason: Option<&str>,
    now: i64,
    deadline: i64,
) -> Result<()> {
    let updated = connection.execute(
        "UPDATE transfer_op SET state = ?1, terminal = ?2, updated_at = ?3, deadline = ?4,
         error_code = ?5 WHERE op_id = ?6 AND state = ?7",
        params![
            next,
            next.terminal(),
            now,
            deadline,
            reason,
            operation.op_id,
            operation.state
        ],
    )?;
    ensure!(updated == 1, "transfer state changed during transaction");
    connection.execute(
        "INSERT INTO operation_event (op_id, from_state, to_state, error_code, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![operation.op_id, operation.state, next, reason, now],
    )?;
    Ok(())
}

fn queue(
    connection: &Connection,
    mailbox: &Mailbox,
    operation: &Operation,
    kind: MessageKind,
    payload: Value,
    now: i64,
    expires: i64,
) -> Result<()> {
    let sequence: u64 = connection.query_row(
        "SELECT coalesce(max(sequence), 0) + 1 FROM outbox JOIN transfer_op USING (op_id)
         WHERE session_id = ?1",
        [&operation.session_id],
        |row| row.get(0),
    )?;
    let mut envelope = Envelope {
        version: VERSION,
        kind,
        session_id: operation.session_id.clone(),
        message_id: allocated_id(connection)?,
        op_id: operation.op_id.clone(),
        sequence,
        issued_at_ms: now,
        expires_at_ms: expires,
        payload,
        auth: String::new(),
    };
    mailbox.sign(&mut envelope)?;
    let bytes = envelope.encode()?;
    connection.execute(
        "INSERT INTO outbox (message_id, op_id, message_kind, sequence, payload, payload_hash, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![envelope.message_id, operation.op_id, kind.as_str(), sequence, bytes, hash(&bytes).as_slice(), now],
    )?;
    Ok(())
}

fn apply_receipt(
    connection: &Connection,
    operation: &Operation,
    receipt: &Receipt,
    issued: i64,
    now: i64,
) -> Result<ReceiptOutcome> {
    use OperationState::*;
    let (next, expires, acknowledged) = match (operation.state, receipt) {
        (
            PreparePublished,
            Receipt::Prepared {
                precondition_hash,
                state_revision,
                expires_at_ms,
                ..
            },
        ) if decode_hash(precondition_hash).is_ok()
            && *state_revision == operation.intent.expected_state_revision
            && *expires_at_ms > issued
            && *expires_at_ms <= operation.deadline =>
        {
            (Prepared, *expires_at_ms, Some(MessageKind::Prepare))
        }
        (
            ExecutePublished | Authorized,
            Receipt::Claimed {
                authorization_id, ..
            },
        ) if authorization_matches(connection, operation, authorization_id, issued)? => {
            let next = if operation.direction == Direction::ToGame {
                Claimed
            } else {
                Authorized
            };
            (
                next,
                operation.deadline,
                Some(authorization_kind(operation.direction)),
            )
        }
        (
            Claimed | Authorized,
            Receipt::Applied {
                direction,
                content_hash,
                quantity,
                tab,
                before_count,
                after_count,
                game_build,
                application_verified,
                ..
            },
        ) if *direction == operation.direction
            && *content_hash == operation.intent.content_hash
            && *quantity == 1
            && *tab == operation.intent.target.tab
            && *game_build == operation.intent.game_build
            && *application_verified
            && expected_before(connection, operation)? == Some(*before_count)
            && stored_receipt(connection, &operation.op_id, "claimed")?.is_some()
            && count_changed(*direction, *before_count, *after_count) =>
        {
            save_game_evidence(
                connection,
                &operation.op_id,
                "application",
                &serde_json::to_vec(receipt)?,
            )?;
            let next = if operation.direction == Direction::ToGame {
                set_item_state(
                    connection,
                    &operation.item_id,
                    ItemState::GamePending,
                    None,
                    now,
                )?;
                AppliedPendingSave
            } else {
                ExtractedPendingSave
            };
            (next, deadline(now, SAVE_MS)?, None)
        }
        (
            state,
            Receipt::Rejected {
                code,
                mutation_started: false,
                ..
            },
        ) if !state.terminal()
            && !matches!(state, AppliedPendingSave | ExtractedPendingSave)
            && !code.is_empty()
            && !receipt_claimed(connection, operation)?
            && (!state.authorization_issued()
                || authorization_was_published(connection, operation, issued)?) =>
        {
            release(connection, operation, code, now)?;
            return Ok(ReceiptOutcome::Advanced(Released));
        }
        _ => {
            quarantine(
                connection,
                operation,
                "UNEXPECTED_TRANSFER_RECEIPT",
                &serde_json::to_vec(receipt)?,
                now,
            )?;
            return Ok(ReceiptOutcome::ReconciliationRequired);
        }
    };
    if let Some(kind) = acknowledged {
        connection.execute(
            "UPDATE outbox SET acknowledged_at = ?1 WHERE op_id = ?2 AND message_kind = ?3",
            params![now, operation.op_id, kind.as_str()],
        )?;
    }
    if next != operation.state {
        transition(connection, operation, next, None, now, expires)?;
    }
    Ok(ReceiptOutcome::Advanced(next))
}

fn count_changed(direction: Direction, before: u32, after: u32) -> bool {
    match direction {
        Direction::ToGame => before.checked_add(1) == Some(after),
        Direction::ToVault => after.checked_add(1) == Some(before),
    }
}

fn expected_before(connection: &Connection, operation: &Operation) -> Result<Option<u32>> {
    match operation.direction {
        Direction::ToGame => Ok(
            match stored_receipt(connection, &operation.op_id, "prepared")? {
                Some(Receipt::Prepared { before_count, .. }) => Some(before_count),
                _ => None,
            },
        ),
        Direction::ToVault => {
            let Some(bytes) = game_evidence(connection, &operation.op_id, "observation")? else {
                return Ok(None);
            };
            let observation: IncomingObservation = serde_json::from_slice(&bytes)?;
            Ok(Some(observation.before_count))
        }
    }
}

fn authorization_kind(direction: Direction) -> MessageKind {
    match direction {
        Direction::ToGame => MessageKind::Execute,
        Direction::ToVault => MessageKind::Authorize,
    }
}

fn authorization_for(
    connection: &Connection,
    operation: &Operation,
    issued: i64,
) -> Result<Option<Authorization>> {
    let bytes: Option<Vec<u8>> = connection
        .query_row(
            "SELECT payload FROM outbox WHERE op_id = ?1 AND message_kind = ?2
         AND published_at IS NOT NULL AND created_at <= ?3",
            params![
                operation.op_id,
                authorization_kind(operation.direction).as_str(),
                issued
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let envelope = Envelope::decode(&bytes)?;
    Ok(Some(serde_json::from_value(envelope.payload)?))
}

fn authorization_matches(
    connection: &Connection,
    operation: &Operation,
    id: &str,
    issued: i64,
) -> Result<bool> {
    Ok(authorization_for(connection, operation, issued)?
        .is_some_and(|value| value.authorization_id == id))
}

fn authorization_was_published(
    connection: &Connection,
    operation: &Operation,
    issued: i64,
) -> Result<bool> {
    Ok(authorization_for(connection, operation, issued)?.is_some())
}

fn receipt_claimed(connection: &Connection, operation: &Operation) -> Result<bool> {
    Ok(receipt_bytes(connection, &operation.op_id, "claimed")?.is_some())
}

fn release(connection: &Connection, operation: &Operation, reason: &str, now: i64) -> Result<()> {
    let item_state = match operation.direction {
        Direction::ToGame => ItemState::Available,
        Direction::ToVault => ItemState::GameOwned,
    };
    set_item_state(connection, &operation.item_id, item_state, None, now)?;
    transition(
        connection,
        operation,
        OperationState::Released,
        Some(reason),
        now,
        operation.deadline,
    )
}

fn quarantine(
    connection: &Connection,
    operation: &Operation,
    reason: &str,
    evidence: &[u8],
    now: i64,
) -> Result<()> {
    // A conflicting late receipt also invalidates any successor transfer that
    // reserved the same item since the original operation ended.
    let successor: Option<String> = connection
        .query_row(
            "SELECT op_id FROM transfer_op WHERE item_id = ?1 AND terminal = 0 AND op_id <> ?2",
            params![operation.item_id, operation.op_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(op_id) = successor {
        let successor = require_operation(connection, &op_id)?;
        transition(
            connection,
            &successor,
            OperationState::ReconciliationRequired,
            Some(reason),
            now,
            successor.deadline,
        )?;
        reconciliation(
            connection,
            Some(&successor.item_id),
            Some(&op_id),
            None,
            reason,
            evidence,
        )?;
    }
    if operation.state != OperationState::ReconciliationRequired {
        set_item_state(
            connection,
            &operation.item_id,
            ItemState::Quarantined,
            Some(reason),
            now,
        )?;
        transition(
            connection,
            operation,
            OperationState::ReconciliationRequired,
            Some(reason),
            now,
            operation.deadline,
        )?;
    }
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM reconciliation_case WHERE op_id = ?1 AND reason = ?2 AND evidence = ?3)",
        params![operation.op_id, reason, evidence], |row| row.get(0),
    )?;
    if !exists {
        reconciliation(
            connection,
            Some(&operation.item_id),
            Some(&operation.op_id),
            None,
            reason,
            evidence,
        )?;
    }
    Ok(())
}

fn store_receipt(
    connection: &Connection,
    op_id: &str,
    phase: &str,
    payload: &[u8],
    now: i64,
) -> Result<()> {
    connection.execute(
        "INSERT INTO receipt VALUES (?1, ?2, ?3, ?4, ?5)",
        params![op_id, phase, payload, hash(payload).as_slice(), now],
    )?;
    Ok(())
}

fn receipt_bytes(connection: &Connection, op_id: &str, phase: &str) -> Result<Option<Vec<u8>>> {
    Ok(connection
        .query_row(
            "SELECT payload FROM receipt WHERE op_id = ?1 AND phase = ?2",
            params![op_id, phase],
            |row| row.get(0),
        )
        .optional()?)
}

fn stored_receipt(connection: &Connection, op_id: &str, phase: &str) -> Result<Option<Receipt>> {
    receipt_bytes(connection, op_id, phase)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(Into::into))
        .transpose()
}

fn save_game_evidence(
    connection: &Connection,
    op_id: &str,
    phase: &str,
    bytes: &[u8],
) -> Result<()> {
    connection.execute(
        "INSERT INTO game_snapshot VALUES (?1, ?2, ?3)",
        params![op_id, phase, bytes],
    )?;
    Ok(())
}

fn game_evidence(connection: &Connection, op_id: &str, phase: &str) -> Result<Option<Vec<u8>>> {
    Ok(connection
        .query_row(
            "SELECT evidence FROM game_snapshot WHERE op_id = ?1 AND phase = ?2",
            params![op_id, phase],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(PartialEq, Eq)]
enum InboxOutcome {
    New,
    Duplicate,
    Conflict,
    Stale,
}

fn record_inbox(connection: &Connection, envelope: &Envelope, now: i64) -> Result<InboxOutcome> {
    let fingerprint = hash(envelope.signing_bytes()?);
    let existing: Option<(String, [u8; 32])> = connection
        .query_row(
            "SELECT message_id, payload_hash FROM mailbox_inbox
         WHERE message_id = ?1 OR (session_id = ?2 AND sequence = ?3)",
            params![envelope.message_id, envelope.session_id, envelope.sequence],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, previous)) = existing {
        return Ok(if id == envelope.message_id && previous == fingerprint {
            InboxOutcome::Duplicate
        } else {
            InboxOutcome::Conflict
        });
    }
    let last: u64 = connection.query_row(
        "SELECT coalesce(max(sequence), 0) FROM mailbox_inbox WHERE session_id = ?1",
        [&envelope.session_id],
        |row| row.get(0),
    )?;
    if last >= envelope.sequence {
        return Ok(InboxOutcome::Stale);
    }
    connection.execute(
        "INSERT INTO mailbox_inbox VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            envelope.message_id,
            envelope.session_id,
            envelope.sequence,
            envelope.op_id,
            fingerprint.as_slice(),
            now
        ],
    )?;
    Ok(InboxOutcome::New)
}
