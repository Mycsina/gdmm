//! Authenticated files shared across the native service and CrossOver.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, ensure};

use crate::protocol::{Envelope, MAX_MESSAGE_SIZE, MessageKind, SessionKey, valid_id};

#[cfg(unix)]
mod anchored;

#[cfg(unix)]
use anchored::Directory;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A directory handle binds pathname resolution to the opened session.
/// Immutable files are published using a no-replace atomic rename.
#[cfg(unix)]
pub struct Mailbox {
    session_id: String,
    session: Directory,
    key: SessionKey,
}

#[cfg(unix)]
impl Mailbox {
    pub fn open(root: impl AsRef<Path>, session_id: &str, key: SessionKey) -> Result<Self> {
        ensure!(valid_id(session_id), "invalid mailbox session identity");
        let root = Directory::private_root(root.as_ref())?;
        let session = root.subdir("sessions", true)?.subdir(session_id, true)?;
        for name in [
            "commands",
            "claims",
            "observations",
            "receipts",
            "acknowledgements",
        ] {
            session.subdir(name, true)?;
        }
        Ok(Self {
            session_id: session_id.into(),
            session,
            key,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn publish(&self, envelope: &Envelope, now: i64) -> Result<()> {
        envelope.verify(&self.key, &self.session_id, now)?;
        self.publish_verified(envelope).map(|_| ())
    }

    pub(crate) fn claim(&self, envelope: &Envelope, now: i64) -> Result<bool> {
        ensure!(
            envelope.kind == MessageKind::Claimed,
            "only execution claims can claim custody"
        );
        envelope.verify(&self.key, &self.session_id, now)?;
        self.publish_verified(envelope)
    }

    fn publish_verified(&self, envelope: &Envelope) -> Result<bool> {
        envelope.verify_tag(&self.key, &self.session_id)?;
        let (directory, filename) = self.locate(envelope.kind, &envelope.op_id)?;
        let mut control_lock = None;
        let replace = matches!(envelope.kind, MessageKind::State | MessageKind::Lease);
        if replace {
            let lock = self.session.open_lock(".control.lock")?;
            lock.lock()?;
            control_lock = Some(lock);
        }
        if let Some(existing) = read_bytes(&directory, &filename)? {
            let existing = Envelope::decode(&existing)?;
            existing.verify_tag(&self.key, &self.session_id)?;
            if existing == *envelope {
                // Publication may have reached disk before its directory sync.
                directory.sync()?;
                return Ok(false);
            }
            ensure!(
                replace
                    && existing.kind == envelope.kind
                    && existing.op_id == envelope.op_id
                    && existing.sequence < envelope.sequence
                    && existing.message_id != envelope.message_id,
                "conflicting mailbox publication for {}",
                envelope.op_id
            );
        }
        let bytes = envelope.encode()?;
        let (temp, mut file) = temporary_file(&directory)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            let published = match directory.rename(&temp, &filename, replace) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let existing = read_bytes(&directory, &filename)?
                        .context("missing mailbox publication")?;
                    let existing = Envelope::decode(&existing)?;
                    ensure!(
                        existing == *envelope,
                        "conflicting mailbox publication for {}",
                        envelope.op_id
                    );
                    false
                }
                Err(error) => return Err(error.into()),
            };
            directory.sync()?;
            Ok(published)
        })();
        directory.remove_temp(&temp);
        drop(control_lock);
        result
    }

    pub fn read(&self, kind: MessageKind, op_id: &str, now: i64) -> Result<Option<Envelope>> {
        let message = self.read_authenticated(kind, op_id)?;
        if let Some(message) = &message {
            message.verify(&self.key, &self.session_id, now)?;
        }
        Ok(message)
    }

    pub(crate) fn read_authenticated(
        &self,
        kind: MessageKind,
        op_id: &str,
    ) -> Result<Option<Envelope>> {
        let (directory, filename) = self.locate(kind, op_id)?;
        let Some(bytes) = read_bytes(&directory, &filename)? else {
            return Ok(None);
        };
        let message = Envelope::decode(&bytes)?;
        message.verify_tag(&self.key, &self.session_id)?;
        ensure!(
            message.kind == kind && message.op_id == op_id,
            "mailbox filename conflicts with envelope"
        );
        Ok(Some(message))
    }

    pub(crate) fn sign(&self, envelope: &mut Envelope) -> Result<()> {
        ensure!(
            envelope.session_id == self.session_id,
            "mailbox session mismatch"
        );
        envelope.sign(&self.key)
    }

    pub(crate) fn verify_live(&self, envelope: &Envelope, now: i64) -> Result<()> {
        envelope.verify(&self.key, &self.session_id, now)
    }

    pub(crate) fn verify_tag(&self, envelope: &Envelope) -> Result<()> {
        envelope.verify_tag(&self.key, &self.session_id)
    }

    fn locate(&self, kind: MessageKind, op_id: &str) -> Result<(Directory, String)> {
        use MessageKind::*;
        ensure!(valid_id(op_id), "invalid mailbox operation identity");
        ensure!(
            !kind.is_control() || op_id == self.session_id,
            "control message session mismatch"
        );
        let (directory, filename) = match kind {
            Hello => ("", "hello.json".into()),
            State => ("", "state.json".into()),
            Lease => ("", "lease.json".into()),
            Prepare => ("commands", format!("{op_id}.prepare.json")),
            Execute => ("commands", format!("{op_id}.execute.json")),
            Authorize => ("commands", format!("{op_id}.authorize.json")),
            Claimed => ("claims", format!("{op_id}.json")),
            Observed => ("observations", format!("{op_id}.json")),
            Prepared => ("receipts", format!("{op_id}.prepared.json")),
            Applied => ("receipts", format!("{op_id}.applied.json")),
            Extracted => ("receipts", format!("{op_id}.extracted.json")),
            Rejected => ("receipts", format!("{op_id}.rejected.json")),
            Acknowledged => ("acknowledgements", format!("{op_id}.json")),
        };
        let directory = if directory.is_empty() {
            self.session.duplicate()?
        } else {
            self.session.subdir(directory, false)?
        };
        Ok((directory, filename))
    }
}

fn read_bytes(directory: &Directory, name: &str) -> Result<Option<Vec<u8>>> {
    let Some(file) = directory.open_message(name)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take((MAX_MESSAGE_SIZE + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_MESSAGE_SIZE,
        "mailbox message exceeds 64 KiB"
    );
    Ok(Some(bytes))
}

fn temporary_file(directory: &Directory) -> Result<(String, File)> {
    for _ in 0..64 {
        let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(".tmp-{}-{count}", std::process::id());
        match directory.create_file(&name) {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("could not allocate a mailbox staging file")
}
