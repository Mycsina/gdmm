//! Deterministic game endpoint for testing the service's filesystem and
//! custody contracts without touching a game process or a save file.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;

use crate::{
    GameSession, IncomingObservation, PhysicalDescriptor, Receipt, SaveEvidence, TransferTarget,
    identity::{hash, hex, migrated_id},
    mailbox::Mailbox,
    protocol::{Envelope, MessageKind, VERSION, canonical_json, valid_id},
    transfer::{Authorization, Direction, TransferIntent},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    None,
    AfterClaim,
    AfterMutation,
    AfterReceipt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Rejected,
    Applied,
    AlreadyClaimed,
    Interrupted(CrashPoint),
}

#[derive(Clone, Serialize)]
struct Copy {
    descriptor: PhysicalDescriptor,
    content_hash: String,
}

struct Preparation {
    intent: TransferIntent,
    request_hash: String,
    precondition_hash: String,
    before_count: u32,
    expires_at_ms: i64,
}

struct Application {
    intent: TransferIntent,
    before_count: u32,
    after_count: u32,
}

type Tabs = BTreeMap<u32, BTreeMap<String, Copy>>;

pub struct SimulatedGameEndpoint {
    pub session: GameSession,
    pub tab_capacity: usize,
    sequence: u64,
    highest_command_sequence: u64,
    tables: Tabs,
    saved: Tabs,
    preparations: BTreeMap<String, Preparation>,
    applications: BTreeMap<String, Application>,
}

impl SimulatedGameEndpoint {
    pub fn new(session: GameSession, tab_capacity: usize) -> Result<Self> {
        ensure!(
            valid_id(&session.session_id),
            "invalid simulator session identity"
        );
        Ok(Self {
            session,
            tab_capacity,
            sequence: 0,
            highest_command_sequence: 0,
            tables: BTreeMap::new(),
            saved: BTreeMap::new(),
            preparations: BTreeMap::new(),
            applications: BTreeMap::new(),
        })
    }

    /// Set up a previously saved placement to observe from the staging tab.
    pub fn place_saved(
        &mut self,
        tab: u32,
        placement_id: &str,
        descriptor: PhysicalDescriptor,
    ) -> Result<()> {
        ensure!(
            valid_id(placement_id),
            "invalid simulator placement identifier"
        );
        ensure!(
            self.tables
                .values()
                .all(|items| !items.contains_key(placement_id)),
            "placement ID is already in use"
        );
        let copy = Copy {
            content_hash: hex(&descriptor.content_hash()?),
            descriptor,
        };
        self.tables
            .entry(tab)
            .or_default()
            .insert(placement_id.into(), copy.clone());
        self.saved
            .entry(tab)
            .or_default()
            .insert(placement_id.into(), copy);
        Ok(())
    }

    pub fn count(&self, tab: u32) -> usize {
        self.tables.get(&tab).map_or(0, BTreeMap::len)
    }

    pub fn observe(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        placement_id: &str,
        now: i64,
    ) -> Result<Envelope> {
        let tab = self.session.staging_tab;
        let copy = self
            .tables
            .get(&tab)
            .and_then(|items| items.get(placement_id))
            .context("placement is not in the staging tab")?;
        let before_count = multiplicity(&self.tables, tab, &copy.content_hash)?;
        let observation = IncomingObservation {
            placement_id: placement_id.into(),
            descriptor: copy.descriptor.clone(),
            scope: self.session.scope.clone().context("unknown game scope")?,
            target: TransferTarget { tab },
            character_id: self
                .session
                .character_id
                .clone()
                .context("unknown character")?,
            state_revision: self.session.state_revision,
            before_count,
            precondition_hash: self.precondition(tab, &copy.content_hash, Some(placement_id))?,
        };
        let envelope = self.envelope(mailbox, MessageKind::Observed, op_id, &observation, now)?;
        mailbox.publish(&envelope, now)?;
        Ok(envelope)
    }

    pub fn prepare(&mut self, mailbox: &Mailbox, op_id: &str, now: i64) -> Result<Envelope> {
        if let Some(rejection) = mailbox.read_authenticated(MessageKind::Rejected, op_id)? {
            return Ok(rejection);
        }
        if let Some(prepared) = mailbox.read_authenticated(MessageKind::Prepared, op_id)? {
            return Ok(prepared);
        }
        let command = mailbox
            .read(MessageKind::Prepare, op_id, now)?
            .context("no prepare command")?;
        self.accept_sequence(&command)?;
        let intent: TransferIntent = serde_json::from_value(command.payload)?;
        intent.validate()?;
        ensure!(
            intent.direction == Direction::ToGame,
            "prepare requires an outgoing operation"
        );
        let request_hash = hex(&intent.fingerprint()?);
        if let Some(reason) = self.can_mutate(&intent, now) {
            return self.reject(mailbox, op_id, request_hash, reason, now);
        }
        let tab = intent.target.tab;
        let before_count = multiplicity(&self.tables, tab, &intent.content_hash)?;
        let precondition_hash = self.precondition(tab, &intent.content_hash, None)?;
        let expires_at_ms = command.expires_at_ms;
        let prepared = Receipt::Prepared {
            request_hash: request_hash.clone(),
            precondition_hash: precondition_hash.clone(),
            state_revision: self.session.state_revision,
            before_count,
            expires_at_ms,
        };
        self.preparations.insert(
            op_id.into(),
            Preparation {
                intent,
                request_hash,
                precondition_hash,
                before_count,
                expires_at_ms,
            },
        );
        self.publish_receipt(mailbox, op_id, &prepared, now)
    }

    pub fn execute(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        direction: Direction,
        now: i64,
        crash: CrashPoint,
    ) -> Result<ExecutionOutcome> {
        if mailbox
            .read_authenticated(MessageKind::Claimed, op_id)?
            .is_some()
        {
            return Ok(ExecutionOutcome::AlreadyClaimed);
        }
        if mailbox
            .read_authenticated(MessageKind::Rejected, op_id)?
            .is_some()
        {
            return Ok(ExecutionOutcome::Rejected);
        }
        let kind = match direction {
            Direction::ToGame => MessageKind::Execute,
            Direction::ToVault => MessageKind::Authorize,
        };
        let command = mailbox
            .read(kind, op_id, now)?
            .context("no execution authorization")?;
        self.accept_sequence(&command)?;
        let authorization: Authorization = serde_json::from_value(command.payload)?;
        let (intent, before, expected_condition) = match direction {
            Direction::ToGame => {
                let Some(prepared) = self.preparations.get(op_id) else {
                    self.reject(
                        mailbox,
                        op_id,
                        authorization.request_hash,
                        "PREPARATION_MISSING",
                        now,
                    )?;
                    return Ok(ExecutionOutcome::Rejected);
                };
                ensure!(
                    authorization.intent.is_none()
                        && prepared.request_hash == authorization.request_hash
                        && prepared.precondition_hash == authorization.precondition_hash,
                    "authorization disagrees with durable preparation"
                );
                if now >= prepared.expires_at_ms {
                    self.reject(
                        mailbox,
                        op_id,
                        authorization.request_hash,
                        "PREPARATION_EXPIRED",
                        now,
                    )?;
                    return Ok(ExecutionOutcome::Rejected);
                }
                (
                    prepared.intent.clone(),
                    prepared.before_count,
                    prepared.precondition_hash.clone(),
                )
            }
            Direction::ToVault => {
                let intent = authorization
                    .intent
                    .context("missing authorized observation intent")?;
                let observation = mailbox
                    .read_authenticated(MessageKind::Observed, op_id)?
                    .context("game has no matching placement observation")?;
                let observation: IncomingObservation = serde_json::from_value(observation.payload)?;
                ensure!(
                    intent.placement_id.as_deref() == Some(&observation.placement_id)
                        && intent.descriptor == observation.descriptor
                        && intent.scope == observation.scope
                        && intent.target == observation.target
                        && intent.character_id == observation.character_id
                        && intent.expected_state_revision == observation.state_revision
                        && observation.precondition_hash == authorization.precondition_hash
                        && hex(&intent.fingerprint()?) == authorization.request_hash,
                    "authorization disagrees with durable observation"
                );
                (
                    intent,
                    observation.before_count,
                    observation.precondition_hash,
                )
            }
        };
        intent.validate()?;
        ensure!(
            intent.direction == direction && valid_id(&authorization.authorization_id),
            "invalid authorization"
        );
        let tab = intent.target.tab;
        let current_condition =
            self.precondition(tab, &intent.content_hash, intent.placement_id.as_deref())?;
        let rejection = self
            .can_mutate(&intent, now)
            .or((current_condition != expected_condition).then_some("PRECONDITION_CHANGED"));
        if let Some(reason) = rejection {
            self.reject(mailbox, op_id, authorization.request_hash, reason, now)?;
            return Ok(ExecutionOutcome::Rejected);
        }
        let claimed = Receipt::Claimed {
            request_hash: authorization.request_hash.clone(),
            authorization_id: authorization.authorization_id,
        };
        let claim = self.envelope(mailbox, MessageKind::Claimed, op_id, &claimed, now)?;
        if !mailbox.claim(&claim, now)? {
            return Ok(ExecutionOutcome::AlreadyClaimed);
        }
        if crash == CrashPoint::AfterClaim {
            return Ok(ExecutionOutcome::Interrupted(crash));
        }
        let items = self.tables.entry(tab).or_default();
        match direction {
            Direction::ToGame => {
                ensure!(
                    !items.contains_key(op_id),
                    "operation has already been applied"
                );
                items.insert(
                    op_id.into(),
                    Copy {
                        descriptor: intent.descriptor.clone(),
                        content_hash: intent.content_hash.clone(),
                    },
                );
            }
            Direction::ToVault => {
                let placement = intent
                    .placement_id
                    .as_ref()
                    .context("missing physical placement ID")?;
                ensure!(
                    items.remove(placement).is_some(),
                    "authorized placement left the staging tab"
                );
            }
        }
        let after = multiplicity(&self.tables, tab, &intent.content_hash)?;
        if crash == CrashPoint::AfterMutation {
            return Ok(ExecutionOutcome::Interrupted(crash));
        }
        let applied = Receipt::Applied {
            request_hash: authorization.request_hash,
            direction,
            content_hash: intent.content_hash.clone(),
            quantity: 1,
            tab,
            before_count: before,
            after_count: after,
            game_build: self.session.game_build.clone(),
            application_verified: true,
        };
        self.publish_receipt(mailbox, op_id, &applied, now)?;
        self.applications.insert(
            op_id.into(),
            Application {
                intent,
                before_count: before,
                after_count: after,
            },
        );
        if crash == CrashPoint::AfterReceipt {
            return Ok(ExecutionOutcome::Interrupted(crash));
        }
        Ok(ExecutionOutcome::Applied)
    }

    /// Simulate a stable save and return the evidence consumed by the native
    /// save-verifier boundary. The simulator represents every descriptor field.
    pub fn save(&mut self, op_id: &str) -> Result<SaveEvidence> {
        let application = self
            .applications
            .get(op_id)
            .context("operation has no applied game evidence")?;
        let intent = &application.intent;
        let tab = intent.target.tab;
        let before = multiplicity(&self.saved, tab, &intent.content_hash)?;
        let after = multiplicity(&self.tables, tab, &intent.content_hash)?;
        let complete_physical_match =
            before == application.before_count && after == application.after_count;
        let snapshot_hash = hex(&hash(canonical_json(&serde_json::to_value(&self.tables)?)?));
        self.saved = self.tables.clone();
        Ok(SaveEvidence {
            session_id: self.session.session_id.clone(),
            game_build: self.session.game_build.clone(),
            character_id: intent.character_id.clone(),
            scope: intent.scope.clone(),
            target: intent.target,
            direction: intent.direction,
            content_hash: intent.content_hash.clone(),
            before_count: before,
            after_count: after,
            snapshot_hash,
            complete_physical_match,
        })
    }

    fn accept_sequence(&mut self, command: &Envelope) -> Result<()> {
        ensure!(
            command.session_id == self.session.session_id
                && command.sequence > self.highest_command_sequence,
            "stale or foreign simulator command"
        );
        self.highest_command_sequence = command.sequence;
        Ok(())
    }

    fn can_mutate(&self, intent: &TransferIntent, now: i64) -> Option<&'static str> {
        self.session
            .rejection(intent, now)
            .or_else(|| match intent.direction {
                Direction::ToGame => {
                    (self.count(intent.target.tab) >= self.tab_capacity).then_some("STASH_FULL")
                }
                Direction::ToVault => (!self.tables.get(&intent.target.tab).is_some_and(|items| {
                    intent
                        .placement_id
                        .as_ref()
                        .and_then(|id| items.get(id))
                        .is_some_and(|item| item.content_hash == intent.content_hash)
                }))
                .then_some("PRECONDITION_CHANGED"),
            })
    }

    fn precondition(&self, tab: u32, content: &str, placement: Option<&str>) -> Result<String> {
        let precondition = json!({
            "tab": tab, "content_hash": content, "placement_id": placement,
            "state_revision": self.session.state_revision, "game_build": self.session.game_build,
            "character_id": self.session.character_id, "scope": self.session.scope,
            "contents": self.tables.get(&tab),
        });
        Ok(hex(&hash(canonical_json(&precondition)?)))
    }

    fn reject(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        request_hash: String,
        reason: &str,
        now: i64,
    ) -> Result<Envelope> {
        self.publish_receipt(
            mailbox,
            op_id,
            &Receipt::Rejected {
                request_hash,
                code: reason.into(),
                mutation_started: false,
            },
            now,
        )
    }

    fn publish_receipt(
        &mut self,
        mailbox: &Mailbox,
        op_id: &str,
        receipt: &Receipt,
        now: i64,
    ) -> Result<Envelope> {
        let envelope = self.envelope(mailbox, receipt.kind(), op_id, receipt, now)?;
        mailbox.publish(&envelope, now)?;
        Ok(envelope)
    }

    fn envelope(
        &mut self,
        mailbox: &Mailbox,
        kind: MessageKind,
        op_id: &str,
        payload: &impl Serialize,
        now: i64,
    ) -> Result<Envelope> {
        ensure!(
            self.session.session_id == mailbox.session_id(),
            "simulator session mismatch"
        );
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("simulator sequence overflow")?;
        let message_id = migrated_id(
            &self.session.session_id,
            i64::try_from(self.sequence)?,
            "simulator-message",
        );
        let mut envelope = Envelope {
            version: VERSION,
            kind,
            session_id: self.session.session_id.clone(),
            message_id,
            op_id: op_id.into(),
            sequence: self.sequence,
            issued_at_ms: now,
            expires_at_ms: now
                .checked_add(30_000)
                .context("simulator message expiry overflow")?,
            payload: serde_json::to_value(payload)?,
            auth: String::new(),
        };
        mailbox.sign(&mut envelope)?;
        Ok(envelope)
    }
}

fn multiplicity(tabs: &Tabs, tab: u32, content: &str) -> Result<u32> {
    Ok(tabs
        .get(&tab)
        .into_iter()
        .flat_map(|items| items.values())
        .filter(|item| item.content_hash == content)
        .count()
        .try_into()?)
}
