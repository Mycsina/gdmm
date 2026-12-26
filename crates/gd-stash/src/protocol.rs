//! Version 1 wire protocol. See PROTOCOL.md for the Rust/C++ signing contract.

use std::{fmt, io::Read};

use anyhow::{Context, Result, bail, ensure};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{
    hmac::{hmac_sha256, tag_matches},
    identity::hex,
};

pub const VERSION: u32 = 1;
pub const MAX_MESSAGE_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageKind {
    #[serde(rename = "session.hello")]
    Hello,
    #[serde(rename = "session.state")]
    State,
    #[serde(rename = "session.lease")]
    Lease,
    #[serde(rename = "transfer.prepare")]
    Prepare,
    #[serde(rename = "transfer.prepared")]
    Prepared,
    #[serde(rename = "transfer.execute")]
    Execute,
    #[serde(rename = "transfer.claimed")]
    Claimed,
    #[serde(rename = "transfer.observed")]
    Observed,
    #[serde(rename = "transfer.authorize")]
    Authorize,
    #[serde(rename = "transfer.applied")]
    Applied,
    #[serde(rename = "transfer.extracted")]
    Extracted,
    #[serde(rename = "transfer.rejected")]
    Rejected,
    #[serde(rename = "transfer.acknowledged")]
    Acknowledged,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hello => "session.hello",
            Self::State => "session.state",
            Self::Lease => "session.lease",
            Self::Prepare => "transfer.prepare",
            Self::Prepared => "transfer.prepared",
            Self::Execute => "transfer.execute",
            Self::Claimed => "transfer.claimed",
            Self::Observed => "transfer.observed",
            Self::Authorize => "transfer.authorize",
            Self::Applied => "transfer.applied",
            Self::Extracted => "transfer.extracted",
            Self::Rejected => "transfer.rejected",
            Self::Acknowledged => "transfer.acknowledged",
        }
    }

    pub(crate) fn is_control(self) -> bool {
        matches!(self, Self::Hello | Self::State | Self::Lease)
    }
}

/// A session secret is provisioned out of band by the trusted launcher.
pub struct SessionKey([u8; 32]);

impl SessionKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[cfg(unix)]
    pub fn generate() -> Result<Self> {
        let mut bytes = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u32,
    pub kind: MessageKind,
    pub session_id: String,
    pub message_id: String,
    pub op_id: String,
    pub sequence: u64,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub payload: Value,
    pub auth: String,
}

impl Envelope {
    pub fn signing_bytes(&self) -> Result<Vec<u8>> {
        self.validate_header()?;
        let header = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.version,
            self.kind.as_str(),
            self.session_id,
            self.message_id,
            self.op_id,
            self.sequence,
            self.issued_at_ms,
            self.expires_at_ms,
        );
        let mut bytes = header.into_bytes();
        bytes.extend(canonical_json(&self.payload)?);
        Ok(bytes)
    }

    pub fn sign(&mut self, key: &SessionKey) -> Result<()> {
        self.auth = hex(&hmac_sha256(key.as_bytes(), &self.signing_bytes()?));
        Ok(())
    }

    pub fn verify(&self, key: &SessionKey, session_id: &str, now: i64) -> Result<()> {
        self.verify_tag(key, session_id)?;
        ensure!(
            self.issued_at_ms <= now,
            "mailbox message is from the future"
        );
        ensure!(now < self.expires_at_ms, "mailbox message has expired");
        Ok(())
    }

    pub(crate) fn verify_tag(&self, key: &SessionKey, session_id: &str) -> Result<()> {
        ensure!(
            self.session_id == session_id,
            "mailbox message belongs to another session"
        );
        let actual = decode_hash(&self.auth).context("invalid envelope authentication tag")?;
        let expected = hmac_sha256(key.as_bytes(), &self.signing_bytes()?);
        ensure!(
            tag_matches(&expected, &actual),
            "invalid mailbox authentication"
        );
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= MAX_MESSAGE_SIZE,
            "mailbox message exceeds 64 KiB"
        );
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_MESSAGE_SIZE,
            "mailbox message exceeds 64 KiB"
        );
        let strict: StrictValue = serde_json::from_slice(bytes)?;
        let envelope: Self = serde_json::from_value(strict.0)?;
        envelope.validate_header()?;
        Ok(envelope)
    }

    fn validate_header(&self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported mailbox protocol version"
        );
        ensure!(
            valid_id(&self.session_id) && valid_id(&self.message_id) && valid_id(&self.op_id),
            "mailbox identifiers must be canonical UUIDs"
        );
        ensure!(
            !self.kind.is_control() || self.op_id == self.session_id,
            "session control messages must bind to the session identity"
        );
        ensure!(
            self.sequence > 0 && self.sequence <= i64::MAX as u64,
            "invalid mailbox sequence"
        );
        ensure!(
            self.issued_at_ms >= 0 && self.issued_at_ms < self.expires_at_ms,
            "invalid mailbox timestamp interval"
        );
        ensure!(
            self.payload.is_object(),
            "mailbox payload must be a JSON object"
        );
        Ok(())
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, value)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                value == b'-'
            } else {
                hex_value(value).is_some()
            }
        })
}

pub(crate) fn decode_hash(value: &str) -> Result<[u8; 32]> {
    ensure!(value.len() == 64, "expected 64 lowercase hex characters");
    let mut bytes = [0; 32];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let high = hex_value(pair[0]).context("invalid hex digit")?;
        let low = hex_value(pair[1]).context("invalid hex digit")?;
        bytes[index] = (high << 4) | low;
    }
    Ok(bytes)
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        _ => None,
    }
}

/// Compact UTF-8 JSON with object names sorted by their UTF-8 bytes.
pub fn canonical_json(value: &Value) -> Result<Vec<u8>> {
    fn append(value: &Value, bytes: &mut Vec<u8>) -> Result<()> {
        match value {
            Value::Object(object) => {
                let mut entries: Vec<_> = object.iter().collect();
                entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
                bytes.push(b'{');
                for (index, (key, value)) in entries.into_iter().enumerate() {
                    if index > 0 {
                        bytes.push(b',');
                    }
                    serde_json::to_writer(&mut *bytes, key)?;
                    bytes.push(b':');
                    append(value, bytes)?;
                }
                bytes.push(b'}');
            }
            Value::Array(values) => {
                bytes.push(b'[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        bytes.push(b',');
                    }
                    append(value, bytes)?;
                }
                bytes.push(b']');
            }
            Value::Number(number) if number.is_f64() => {
                bail!("version 1 canonical JSON requires integers");
            }
            primitive => serde_json::to_writer(bytes, primitive)?,
        }
        Ok(())
    }
    let mut bytes = Vec::new();
    append(value, &mut bytes)?;
    Ok(bytes)
}

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrictVisitor;
        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate keys or floating point numbers")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(value.into()))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(value.into()))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(value.into()))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(value.into()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
                let mut array = Vec::new();
                while let Some(StrictValue(value)) = entries.next_element()? {
                    array.push(value);
                }
                Ok(StrictValue(Value::Array(array)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
                let mut object = Map::new();
                while let Some((key, StrictValue(value))) =
                    entries.next_entry::<String, StrictValue>()?
                {
                    if object.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate JSON object key"));
                    }
                }
                Ok(StrictValue(Value::Object(object)))
            }
        }
        deserializer.deserialize_any(StrictVisitor)
    }
}
