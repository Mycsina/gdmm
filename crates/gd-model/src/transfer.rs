//! Grim Dawn shared transfer-stash (`transfer.*`) reader.
//!
//! Transfer files use the same byte-wise key stream as character saves. The
//! outer block has result 18 and each tab block has result 0. Block lengths
//! and end markers are encrypted with the current key but do not advance it.
//! Only the observed v5 and v11 layouts are accepted.

use std::fmt;

use crate::inventory::{InventoryPosition, InventorySnapshot, InventorySource, OwnedItemInstance};
use crate::save::{SaveItem, SaveStashTheme};

/// A parsed shared transfer stash.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferStash {
    pub version: u32,
    pub expansion: u8,
    pub mod_label: String,
    pub tabs: Vec<TransferTab>,
}

/// A physical tab in a transfer stash.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferTab {
    pub tab: usize,
    pub width: u32,
    pub height: u32,
    pub theme: Option<SaveStashTheme>,
    pub items: Vec<TransferItem>,
}

/// One physical transfer-stash item, including its grid coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferItem {
    pub item: SaveItem,
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

/// Explicit names for callers that prefer the stash terminology.
pub type TransferStashTab = TransferTab;
pub type TransferStashItem = TransferItem;

#[derive(Debug)]
pub enum TransferError {
    Format(String),
    Unsupported(String),
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(msg) => write!(f, "malformed transfer stash: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported transfer stash: {msg}"),
        }
    }
}

impl std::error::Error for TransferError {}

/// Parse an obfuscated shared transfer-stash file.
pub fn parse_transfer(data: &[u8]) -> Result<TransferStash, TransferError> {
    let mut r = TransferReader::new(data);
    let unknown1 = r.read_u32(true)?;
    if unknown1 != 2 {
        return Err(TransferError::Format(format!(
            "file marker {unknown1}, expected 2"
        )));
    }
    let (result, outer_end) = r.read_block_start(None)?;
    if result != 18 {
        return Err(TransferError::Format(format!(
            "outer block result {result}, expected 18"
        )));
    }

    let version = r.read_u32(true)?;
    if version != 5 && version != 11 {
        return Err(TransferError::Unsupported(format!(
            "transfer stash version {version}, only 5 and 11 are supported"
        )));
    }
    let unknown2 = r.read_u32(false)?;
    if unknown2 != 0 {
        return Err(TransferError::Format(format!(
            "outer unknown marker {unknown2}, expected 0"
        )));
    }
    let mod_label = r.read_string(outer_end)?;
    let expansion = r.read_byte()?;
    let tab_count = r.read_u32(true)? as usize;
    if tab_count > 100 {
        return Err(TransferError::Format(format!(
            "tab count {tab_count} exceeds the supported limit"
        )));
    }

    let mut tabs = Vec::with_capacity(tab_count);
    for tab in 0..tab_count {
        let (tab_result, tab_end) = r.read_block_start(Some(outer_end))?;
        if tab_result != 0 {
            return Err(TransferError::Format(format!(
                "tab {tab} block result {tab_result}, expected 0"
            )));
        }
        let width = r.read_u32(true)?;
        let height = r.read_u32(true)?;
        if width == 0 || height == 0 || width > 1000 || height > 1000 {
            return Err(TransferError::Format(format!(
                "tab {tab} dimensions {width}x{height} are invalid"
            )));
        }
        let item_count = r.read_u32(true)? as usize;
        let minimum_item_size = if version == 11 { 64 } else { 52 };
        if item_count > (tab_end.saturating_sub(r.offset) / minimum_item_size) {
            return Err(TransferError::Format(format!(
                "tab {tab} item count {item_count} cannot fit in its block"
            )));
        }
        let mut items = Vec::with_capacity(item_count);
        for index in 0..item_count {
            let item = read_item(&mut r, version, tab_end)?;
            let x = r.read_float(tab_end)?;
            let y = r.read_float(tab_end)?;
            let unknown_post_coordinate = if version == 11 {
                r.read_u32_bounded(true, tab_end)?
            } else {
                0
            };
            let mut item = item;
            item.unknown_post_coordinate = unknown_post_coordinate;
            items.push(TransferItem { item, index, x, y });
        }
        let theme = if version == 11 {
            Some(SaveStashTheme {
                border: r.read_u32_bounded(true, tab_end)?,
                background: r.read_u32_bounded(true, tab_end)?,
                icon: r.read_u32_bounded(true, tab_end)?,
                foreground: r.read_u32_bounded(true, tab_end)?,
                title: r.read_wstring(tab_end)?,
            })
        } else {
            None
        };
        r.read_block_end(tab_end)?;
        tabs.push(TransferTab {
            tab,
            width,
            height,
            theme,
            items,
        });
    }
    r.read_block_end(outer_end)?;
    if r.offset != data.len() {
        return Err(TransferError::Format(format!(
            "trailing bytes after outer block at byte {} of {}",
            r.offset,
            data.len()
        )));
    }
    Ok(TransferStash {
        version,
        expansion,
        mod_label,
        tabs,
    })
}

/// Parse a shared transfer stash. This name is equivalent to
/// [`parse_transfer`] and makes the file role explicit at call sites.
pub fn parse_transfer_stash(data: &[u8]) -> Result<TransferStash, TransferError> {
    parse_transfer(data)
}

fn read_item(
    r: &mut TransferReader<'_>,
    version: u32,
    limit: usize,
) -> Result<SaveItem, TransferError> {
    let base_name = r.read_string(limit)?;
    let prefix_name = r.read_string(limit)?;
    let suffix_name = r.read_string(limit)?;
    let modifier_name = r.read_string(limit)?;
    let transmute_name = r.read_string(limit)?;
    let seed = r.read_u32_bounded(true, limit)?;
    let component_name = r.read_string(limit)?;
    let relic_bonus = r.read_string(limit)?;
    let component_seed = r.read_u32_bounded(true, limit)?;
    let augment_name = r.read_string(limit)?;
    let (ascended_name, ascended_2h_name) = if version == 11 {
        (r.read_string(limit)?, r.read_string(limit)?)
    } else {
        (String::new(), String::new())
    };
    let unknown1 = r.read_u32_bounded(true, limit)?;
    let augment_seed = r.read_u32_bounded(true, limit)?;
    let completion = r.read_u32_bounded(true, limit)?;
    let stack_size = r.read_u32_bounded(true, limit)?;
    // The observed v11 transfer record has one reroll counter here. Keep it
    // in SaveItem's seed-rerolls slot; the separate affix counter is not
    // serialized by this transfer layout and remains zero.
    let seed_rerolls = if version == 11 {
        r.read_u32_bounded(true, limit)?
    } else {
        0
    };
    let affix_rerolls = 0;
    Ok(SaveItem {
        base_name,
        prefix_name,
        suffix_name,
        modifier_name,
        transmute_name,
        seed,
        component_name,
        relic_bonus,
        component_seed,
        augment_name,
        unknown1,
        augment_seed,
        ascended_name,
        ascended_2h_name,
        unknown2: String::new(),
        completion,
        stack_size,
        seed_rerolls,
        affix_rerolls,
        unknown_post_coordinate: 0,
    })
}

impl InventorySnapshot {
    /// Build an ownership snapshot while retaining every physical transfer
    /// copy and its tab/index identity.
    pub fn from_transfer(
        stash: &TransferStash,
        transfer_sha256: impl Into<String>,
        file_kind: impl Into<String>,
    ) -> Self {
        let transfer_sha256 = transfer_sha256.into();
        let file_kind = file_kind.into();
        let lower_kind = file_kind.to_ascii_lowercase();
        let inferred_hardcore = if lower_kind.ends_with(".gsh")
            || lower_kind.ends_with(".dsh")
            || lower_kind.ends_with(".csh")
            || lower_kind.ends_with(".bsh")
        {
            Some(true)
        } else if lower_kind.ends_with(".gst")
            || lower_kind.ends_with(".dst")
            || lower_kind.ends_with(".cst")
            || lower_kind.ends_with(".bst")
        {
            Some(false)
        } else {
            None
        };
        let mut snapshot = Self::default();
        snapshot
            .source_fingerprints
            .insert(file_kind.clone(), transfer_sha256.clone());
        for tab in &stash.tabs {
            for entry in &tab.items {
                if entry.item.base_name.is_empty() {
                    continue;
                }
                let source = InventorySource::SharedTransfer {
                    transfer_sha256: transfer_sha256.clone(),
                    file_kind: file_kind.clone(),
                    tab: tab.tab,
                    index: entry.index,
                };
                snapshot.items.push(
                    OwnedItemInstance::from_save_at(
                        &entry.item,
                        source,
                        Some(InventoryPosition {
                            x: entry.x,
                            y: entry.y,
                        }),
                    )
                    .with_scope(inferred_hardcore, Some(stash.mod_label.clone())),
                );
            }
        }
        snapshot
    }
}

struct TransferReader<'a> {
    data: &'a [u8],
    offset: usize,
    key: u32,
    table: [u32; 256],
}

impl<'a> TransferReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        let raw = data
            .get(..4)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; 4]);
        let key = u32::from_le_bytes(raw) ^ 0x5555_5555;
        let mut next = key;
        let mut table = [0; 256];
        for slot in &mut table {
            next = next.rotate_right(1).wrapping_mul(39_916_801);
            *slot = next;
        }
        Self {
            data,
            offset: if data.len() >= 4 { 4 } else { data.len() },
            key,
            table,
        }
    }

    fn raw(&mut self, n: usize) -> Result<&'a [u8], TransferError> {
        let end = self
            .offset
            .checked_add(n)
            .ok_or_else(|| TransferError::Format("read offset overflows usize".into()))?;
        if end > self.data.len() {
            return Err(TransferError::Format(format!(
                "read past end at byte {} (need {n} bytes)",
                self.offset
            )));
        }
        let out = &self.data[self.offset..end];
        self.offset = end;
        Ok(out)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.key ^= self.table[byte as usize];
        }
    }

    fn read_u32(&mut self, update: bool) -> Result<u32, TransferError> {
        let raw = self.raw(4)?;
        let key = self.key;
        let value = u32::from_le_bytes(raw.try_into().unwrap()) ^ key;
        if update {
            self.update(raw);
        }
        Ok(value)
    }

    fn read_u32_bounded(&mut self, update: bool, limit: usize) -> Result<u32, TransferError> {
        if self.offset.checked_add(4).is_none() || self.offset + 4 > limit {
            return Err(TransferError::Format(format!(
                "field at byte {} crosses block boundary {limit}",
                self.offset
            )));
        }
        self.read_u32(update)
    }

    fn read_byte(&mut self) -> Result<u8, TransferError> {
        let raw = self.raw(1)?[0];
        let value = raw ^ (self.key as u8);
        self.update(&[raw]);
        Ok(value)
    }

    fn read_string(&mut self, limit: usize) -> Result<String, TransferError> {
        let len = self.read_u32_bounded(true, limit)? as usize;
        if len > limit.saturating_sub(self.offset) {
            return Err(TransferError::Format(format!(
                "string length {len} at byte {} crosses block boundary {limit}",
                self.offset
            )));
        }
        let raw = self.raw(len)?;
        let mut plain = Vec::with_capacity(len);
        for &byte in raw {
            plain.push(byte ^ self.key as u8);
            self.key ^= self.table[byte as usize];
        }
        String::from_utf8(plain)
            .map_err(|_| TransferError::Format("string is not valid ASCII/UTF-8".into()))
    }

    fn read_wstring(&mut self, limit: usize) -> Result<String, TransferError> {
        let len = self.read_u32_bounded(true, limit)? as usize;
        let bytes = len
            .checked_mul(2)
            .ok_or_else(|| TransferError::Format("wide string length overflows usize".into()))?;
        if bytes > limit.saturating_sub(self.offset) {
            return Err(TransferError::Format(format!(
                "wide string length {len} crosses block boundary {limit}"
            )));
        }
        let raw = self.raw(bytes)?;
        let mut plain = Vec::with_capacity(bytes);
        for &byte in raw {
            plain.push(byte ^ self.key as u8);
            self.key ^= self.table[byte as usize];
        }
        String::from_utf16(
            &plain
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
        .map_err(|_| TransferError::Format("wide string is not valid UTF-16".into()))
    }

    fn read_float(&mut self, limit: usize) -> Result<f32, TransferError> {
        Ok(f32::from_bits(self.read_u32_bounded(true, limit)?))
    }

    fn read_block_start(
        &mut self,
        containing_end: Option<usize>,
    ) -> Result<(u32, usize), TransferError> {
        let result = self.read_u32(true)?;
        let length = self.read_u32(false)? as usize;
        let end = self
            .offset
            .checked_add(length)
            .ok_or_else(|| TransferError::Format("block length overflows usize".into()))?;
        if end > self.data.len()
            || end + 4 > self.data.len()
            || containing_end.is_some_and(|limit| end + 4 > limit)
        {
            return Err(TransferError::Format(format!(
                "block at byte {} ends at {end}, outside file",
                self.offset.saturating_sub(8)
            )));
        }
        Ok((result, end))
    }

    fn read_block_end(&mut self, end: usize) -> Result<(), TransferError> {
        if self.offset != end {
            return Err(TransferError::Format(format!(
                "block ended at byte {}, expected {end}",
                self.offset
            )));
        }
        let marker = self.read_u32(false)?;
        if marker != 0 {
            return Err(TransferError::Format(format!(
                "block end marker {marker}, expected 0"
            )));
        }
        Ok(())
    }
}
