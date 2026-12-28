//! Grim Dawn shared transfer-stash (`transfer.*`) reader and writer.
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
        let minimum_item_size = if version == 11 { 80 } else { 64 };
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

/// Encode a shared stash using a default file header key.
pub fn encode_transfer(stash: &TransferStash) -> Result<Vec<u8>, TransferError> {
    encode_with_key(stash, 0x7942_6f31)
}

/// Encode an edited stash using the original file's header key.
pub fn encode_transfer_with_original_key(
    stash: &TransferStash,
    original: &[u8],
) -> Result<Vec<u8>, TransferError> {
    let key = original
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| TransferError::Format("missing file header key".into()))?;
    encode_with_key(stash, key ^ HEADER_MASK)
}

fn encode_with_key(stash: &TransferStash, key: u32) -> Result<Vec<u8>, TransferError> {
    let modern = match stash.version {
        5 => false,
        11 => true,
        version => {
            return Err(TransferError::Unsupported(format!(
                "transfer stash version {version}"
            )));
        }
    };
    if stash.tabs.len() > 100 {
        return Err(TransferError::Format("too many stash tabs".into()));
    }

    let mut w = TransferWriter::new(key);
    w.word(2);
    let outer = w.start_block(18);
    w.word(stash.version);
    w.marker(0);
    w.string(&stash.mod_label)?;
    w.byte(stash.expansion);
    w.count(stash.tabs.len())?;
    for (tab_index, tab) in stash.tabs.iter().enumerate() {
        if tab.tab != tab_index
            || !(1..=1000).contains(&tab.width)
            || !(1..=1000).contains(&tab.height)
            || tab.theme.is_some() != modern
        {
            return Err(TransferError::Format(format!(
                "invalid layout for tab {tab_index}"
            )));
        }
        let block = w.start_block(0);
        w.word(tab.width);
        w.word(tab.height);
        w.count(tab.items.len())?;
        for (index, entry) in tab.items.iter().enumerate() {
            if index != entry.index {
                return Err(TransferError::Format(format!(
                    "invalid item index in tab {tab_index}"
                )));
            }
            w.item(&entry.item, modern)?;
            w.word(entry.x.to_bits());
            w.word(entry.y.to_bits());
        }
        if let Some(theme) = &tab.theme {
            for word in [theme.border, theme.background, theme.icon, theme.foreground] {
                w.word(word);
            }
            w.count(theme.title.encode_utf16().count())?;
            for unit in theme.title.encode_utf16() {
                for byte in unit.to_le_bytes() {
                    w.byte(byte);
                }
            }
        }
        w.end_block(block)?;
    }
    w.end_block(outer)?;
    Ok(w.bytes)
}

const HEADER_MASK: u32 = 0x5555_5555;

fn key_table(mut key: u32) -> [u32; 256] {
    std::array::from_fn(|_| {
        key = key.rotate_right(1).wrapping_mul(39_916_801);
        key
    })
}

struct TransferWriter {
    bytes: Vec<u8>,
    key: u32,
    table: [u32; 256],
}

impl TransferWriter {
    fn new(key: u32) -> Self {
        Self {
            bytes: (key ^ HEADER_MASK).to_le_bytes().to_vec(),
            key,
            table: key_table(key),
        }
    }

    fn emit(&mut self, byte: u8) {
        self.bytes.push(byte);
        self.key ^= self.table[byte as usize];
    }

    fn byte(&mut self, value: u8) {
        self.emit(value ^ self.key as u8);
    }

    fn word(&mut self, value: u32) {
        for byte in (value ^ self.key).to_le_bytes() {
            self.emit(byte);
        }
    }

    fn count(&mut self, value: usize) -> Result<(), TransferError> {
        self.word(field_length(value)?);
        Ok(())
    }

    fn marker(&mut self, value: u32) {
        self.bytes
            .extend_from_slice(&(value ^ self.key).to_le_bytes());
    }

    fn start_block(&mut self, result: u32) -> (usize, u32) {
        self.word(result);
        let location = (self.bytes.len(), self.key);
        self.marker(0);
        location
    }

    fn end_block(&mut self, (offset, key): (usize, u32)) -> Result<(), TransferError> {
        let length = field_length(self.bytes.len() - offset - 4)?;
        self.bytes[offset..offset + 4].copy_from_slice(&(length ^ key).to_le_bytes());
        self.marker(0);
        Ok(())
    }

    fn string(&mut self, value: &str) -> Result<(), TransferError> {
        self.count(value.len())?;
        for byte in value.bytes() {
            self.byte(byte);
        }
        Ok(())
    }

    fn item(&mut self, item: &SaveItem, modern: bool) -> Result<(), TransferError> {
        if !item.unknown2.is_empty()
            || item.unknown_post_coordinate != 0
            || (!modern
                && (!item.ascended_name.is_empty()
                    || !item.ascended_2h_name.is_empty()
                    || item.seed_rerolls != 0
                    || item.affix_rerolls != 0))
        {
            return Err(TransferError::Unsupported(
                "this stash version cannot store all fields of the item".into(),
            ));
        }
        for record in [
            &item.base_name,
            &item.prefix_name,
            &item.suffix_name,
            &item.modifier_name,
            &item.transmute_name,
        ] {
            self.string(record)?;
        }
        self.word(item.seed);
        self.string(&item.component_name)?;
        self.string(&item.relic_bonus)?;
        self.word(item.component_seed);
        self.string(&item.augment_name)?;
        if modern {
            self.string(&item.ascended_name)?;
            self.string(&item.ascended_2h_name)?;
        }
        for word in [
            item.unknown1,
            item.augment_seed,
            item.completion,
            item.stack_size,
        ] {
            self.word(word);
        }
        if modern {
            self.word(item.seed_rerolls);
            self.word(item.affix_rerolls);
        }
        Ok(())
    }
}

fn field_length(value: usize) -> Result<u32, TransferError> {
    u32::try_from(value).map_err(|_| TransferError::Format("field is too large".into()))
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
    let (seed_rerolls, affix_rerolls) = if version == 11 {
        (
            r.read_u32_bounded(true, limit)?,
            r.read_u32_bounded(true, limit)?,
        )
    } else {
        (0, 0)
    };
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
        let key = u32::from_le_bytes(raw) ^ HEADER_MASK;
        Self {
            data,
            offset: if data.len() >= 4 { 4 } else { data.len() },
            key,
            table: key_table(key),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stash(version: u32) -> TransferStash {
        let modern = version == 11;
        TransferStash {
            version,
            expansion: 7,
            mod_label: "custom world".into(),
            tabs: vec![TransferTab {
                tab: 0,
                width: 10,
                height: 19,
                theme: modern.then(|| SaveStashTheme {
                    border: 1,
                    background: 2,
                    icon: 3,
                    foreground: 4,
                    title: "Équipement ⚔ 🛡".into(),
                }),
                items: vec![TransferItem {
                    item: SaveItem {
                        base_name: "records/item.dbr".into(),
                        prefix_name: "records/prefix.dbr".into(),
                        suffix_name: "records/suffix.dbr".into(),
                        modifier_name: "records/modifier.dbr".into(),
                        transmute_name: "records/transmute.dbr".into(),
                        seed: u32::MAX,
                        component_name: "records/component.dbr".into(),
                        relic_bonus: "records/completion.dbr".into(),
                        component_seed: 25,
                        augment_name: "records/augment.dbr".into(),
                        unknown1: 42,
                        augment_seed: 99,
                        completion: 3,
                        stack_size: 17,
                        ascended_name: if modern {
                            "records/ascended.dbr".into()
                        } else {
                            String::new()
                        },
                        ascended_2h_name: if modern {
                            "records/ascended2h.dbr".into()
                        } else {
                            String::new()
                        },
                        seed_rerolls: if modern { 2 } else { 0 },
                        affix_rerolls: if modern { 3 } else { 0 },
                        ..Default::default()
                    },
                    index: 0,
                    x: 2.0,
                    y: 13.0,
                }],
            }],
        }
    }

    #[test]
    fn transfer_round_trips_supported_layouts_and_preserves_every_original_byte() {
        for version in [5, 11] {
            let expected = stash(version);
            let original = encode_with_key(&expected, 0x7aff_c109).unwrap();
            let decoded = parse_transfer(&original).unwrap();
            assert_eq!(decoded, expected);
            assert_eq!(
                encode_transfer_with_original_key(&decoded, &original).unwrap(),
                original
            );
        }
    }

    #[test]
    fn transfer_added_item_round_trips_without_changing_original_items() {
        for version in [5, 11] {
            let original = encode_transfer(&stash(version)).unwrap();
            let mut edited = parse_transfer(&original).unwrap();
            let mut item = edited.tabs[0].items[0].clone();
            item.index = 1;
            item.x = 6.0;
            item.y = 3.0;
            item.item.seed = 123456;
            edited.tabs[0].items.push(item);
            let encoded = encode_transfer_with_original_key(&edited, &original).unwrap();
            assert_eq!(parse_transfer(&encoded).unwrap(), edited);
            assert_eq!(&encoded[..4], &original[..4]);
        }
    }

    #[test]
    fn transfer_writer_rejects_fields_that_v5_cannot_store() {
        let mut old = stash(5);
        old.tabs[0].items[0].item.affix_rerolls = 1;
        assert!(matches!(
            encode_transfer(&old),
            Err(TransferError::Unsupported(_))
        ));
    }
}
