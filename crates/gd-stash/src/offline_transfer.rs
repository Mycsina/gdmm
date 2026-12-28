use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use gd_model::{
    inventory::normalize_mod_label,
    save::SaveItem,
    transfer::{
        TransferItem, TransferStash, TransferTab, encode_transfer_with_original_key, parse_transfer,
    },
};
use rusqlite::{OptionalExtension, params};

use crate::{
    Vault,
    database::{bump_inventory_revision, insert_item, set_item_state},
    identity::{allocated_id, hash, hex, now_ms},
    item::{ItemState, PhysicalDescriptor, VaultItem},
};

const CLOSE_GAME: &str = "Close Grim Dawn before sending items to the game stash so your stash file cannot be overwritten.";

#[derive(Debug)]
pub struct OfflineTransferReport {
    pub backup_path: PathBuf,
    /// Number shown in the game stash UI, starting at one.
    pub tab: usize,
}

impl Vault {
    /// Move an exact Vault item into an existing offline shared stash. A pending
    /// database record reserves the item across a process exit or power loss.
    /// The next operation on the same stash resolves an interrupted write if
    /// the on-disk bytes still match either side of the recorded change.
    pub fn transfer_item_to_game_stash(
        &mut self,
        item_id: &str,
        stash_path: &Path,
        item_size: impl FnMut(&str) -> Option<(u32, u32)>,
    ) -> Result<OfflineTransferReport> {
        self.send_to_stash(item_id, stash_path, item_size, ensure_game_closed)
    }

    fn send_to_stash(
        &mut self,
        item_id: &str,
        stash_path: &Path,
        mut item_size: impl FnMut(&str) -> Option<(u32, u32)>,
        check_game_closed: impl Fn() -> Result<()>,
    ) -> Result<OfflineTransferReport> {
        check_game_closed()?;
        let (path, hardcore) = shared_stash_path(stash_path)?;
        let parent = path.parent().context("The game stash folder is missing.")?;
        let _lock = stash_lock(&path)?;
        let original = fs::read(&path).context("Could not read the game stash.")?;
        let before = hash(&original);
        self.resolve_offline_transfer(&path, &before)?;
        let item = self
            .get_item(item_id)?
            .context("This item is missing from the Vault.")?;
        ensure!(
            item.state == ItemState::Available,
            "This item is no longer available to send."
        );
        let mut stash = parse_transfer(&original)?;
        let descriptor = &item.descriptor;
        ensure!(
            descriptor.hardcore == Some(hardcore)
                && descriptor.normalized_mod()
                    == normalize_mod_label(Some(&stash.mod_label)).to_ascii_lowercase(),
            "Choose a game stash for this item's difficulty mode and mod."
        );
        let item = exact_save_item(descriptor)?;
        let size = item_size(&item.base_name).unwrap_or((2, 4));
        let (tab, x, y) = stash
            .tabs
            .iter_mut()
            .find_map(|tab| find_space(tab, size, &mut item_size).map(|(x, y)| (tab, x, y)))
            .context(
                "There is no room in the game stash. Free some space in-game and try again.",
            )?;
        let number = tab.tab + 1;
        tab.items.push(TransferItem {
            index: tab.items.len(),
            x: x as f32,
            y: y as f32,
            item,
        });
        let updated = encode_transfer_with_original_key(&stash, &original)?;
        let after = hash(&updated);

        let metadata = path.symlink_metadata()?;
        ensure!(metadata.is_file(), "The game stash must be a regular file.");
        let mut staging = tempfile::Builder::new()
            .prefix(".gdmm-transfer-")
            .tempfile_in(parent)?;
        staging.as_file().set_permissions(metadata.permissions())?;
        staging.write_all(&updated)?;
        staging.as_file().sync_all()?;
        let backup_path = path.with_added_extension(format!(
            "{}.{}.bak",
            now_ms(),
            allocated_id(&self.connection)?
        ));
        write_stash_backup(&backup_path, &original, metadata.permissions())?;
        sync_directory(parent)?;
        check_game_closed()?;
        ensure!(
            fs::read(&path)? == original,
            "The game stash changed. Refresh and try again."
        );

        let tx = self.write()?;
        tx.execute(
            "INSERT INTO offline_transfer VALUES (?1, ?2, ?3, ?4)",
            params![
                path.as_os_str().as_encoded_bytes(),
                item_id,
                before.as_slice(),
                after.as_slice()
            ],
        )?;
        set_item_state(&tx, item_id, ItemState::Reserved, None, now_ms())?;
        tx.commit()?;

        if let Err(error) = check_game_closed().and_then(|()| {
            ensure!(
                fs::read(&path)? == original,
                "The game stash changed. Refresh and try again."
            );
            Ok(())
        }) {
            self.finish_offline_transfer(&path, item_id, ItemState::Available)?;
            return Err(error);
        }
        if let Err(error) = staging.persist(&path) {
            self.finish_offline_transfer(&path, item_id, ItemState::Available)?;
            return Err(error.error).context("Could not replace the game stash.");
        }
        sync_directory(parent).context("The game stash was written. Retry with the same stash to finish recording the transfer.")?;
        self.finish_offline_transfer(&path, item_id, ItemState::GameOwned)?;
        Ok(OfflineTransferReport {
            backup_path,
            tab: number,
        })
    }

    fn finish_offline_transfer(
        &mut self,
        path: &Path,
        item_id: &str,
        state: ItemState,
    ) -> Result<()> {
        let tx = self.write()?;
        set_item_state(&tx, item_id, state, None, now_ms())?;
        tx.execute(
            "DELETE FROM offline_transfer WHERE stash_path = ?1",
            [path.as_os_str().as_encoded_bytes()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn resolve_offline_transfer(&mut self, path: &Path, current: &[u8; 32]) -> Result<()> {
        let pending: Option<(String, Vec<u8>, Vec<u8>)> = self.connection.query_row(
            "SELECT item_id, before_hash, after_hash FROM offline_transfer WHERE stash_path = ?1",
            [path.as_os_str().as_encoded_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        if let Some((id, before, after)) = pending {
            let state = if current == after.as_slice() {
                ItemState::GameOwned
            } else if current == before.as_slice() {
                ItemState::Available
            } else {
                bail!(
                    "An earlier transfer was interrupted and the game stash has since changed. Check the game stash and its backup before sending more items."
                );
            };
            self.finish_offline_transfer(path, &id, state)?;
        }
        Ok(())
    }

    /// Add game stash items to the browser. The game retains custody, so these
    /// rows cannot be sent back or counted as additional Vault-owned copies.
    pub fn import_game_stash(&mut self, stash_path: &Path) -> Result<usize> {
        let (path, hardcore) = shared_stash_path(stash_path)?;
        let bytes = fs::read(&path).context("Could not read the game stash.")?;
        let stash = parse_transfer(&bytes)?;
        let source = format!("game-stash:{}", path.display());
        let tx = self.write()?;
        let mut previous = {
            let mut query = tx.prepare(
                "SELECT source_key, item_id, state FROM item_origin JOIN vault_item USING (item_id)
                 WHERE source_id = ?1",
            )?;
            query
                .query_map([&source], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (row.get::<_, String>(1)?, row.get::<_, ItemState>(2)?),
                    ))
                })?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?
        };
        let mut copies = HashMap::new();
        let mut count = 0;
        let mut inserted = false;
        let now = now_ms();
        for entry in stash.tabs.iter().flat_map(|tab| &tab.items) {
            if entry.item.base_name.is_empty() {
                continue;
            }
            let descriptor = game_descriptor(&stash, hardcore, &entry.item);
            let digest = hex(&descriptor.content_hash()?);
            let ordinal = copies.entry(digest.clone()).or_insert(0_u32);
            let key = format!("{digest}:{ordinal}");
            *ordinal += 1;
            if let Some((id, state)) = previous.remove(&key) {
                if state == ItemState::Retired {
                    set_item_state(&tx, &id, ItemState::GameOwned, None, now)?;
                    count += 1;
                }
            } else {
                let item =
                    VaultItem::new(allocated_id(&tx)?, descriptor, ItemState::GameOwned, now)?;
                insert_item(&tx, &item)?;
                tx.execute(
                    "INSERT INTO item_origin VALUES (?1, ?2, ?3, ?4)",
                    params![
                        item.item_id,
                        source,
                        key,
                        serde_json::to_vec(&item.descriptor)?
                    ],
                )?;
                inserted = true;
                count += 1;
            }
        }
        for (id, state) in previous.values() {
            if *state == ItemState::GameOwned {
                set_item_state(&tx, id, ItemState::Retired, None, now)?;
            }
        }
        if inserted {
            bump_inventory_revision(&tx)?;
        }
        tx.commit()?;
        Ok(count)
    }
}

fn shared_stash_path(path: &Path) -> Result<(PathBuf, bool)> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let hardcore = match name.to_ascii_lowercase().as_str() {
        "transfer.gst" => false,
        "transfer.gsh" => true,
        _ => bail!("Choose a transfer.gst or transfer.gsh game stash file."),
    };
    ensure!(
        path.symlink_metadata()?.is_file(),
        "The game stash must be a regular file."
    );
    Ok((path.canonicalize()?, hardcore))
}

fn stash_lock(path: &Path) -> Result<File> {
    let lock_path = path.with_added_extension("gdmm.lock");
    if let Ok(metadata) = lock_path.symlink_metadata() {
        ensure!(
            metadata.is_file(),
            "The game stash lock must be a regular file."
        );
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    file.try_lock().map_err(|error| {
        anyhow::anyhow!("The game stash is in use by another transfer: {error}")
    })?;
    Ok(file)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_stash_backup(path: &Path, bytes: &[u8], permissions: fs::Permissions) -> Result<()> {
    let parent = path.parent().context("The backup folder is missing.")?;
    let mut backup = tempfile::Builder::new()
        .prefix(".gdmm-backup-")
        .tempfile_in(parent)?;
    backup.as_file().set_permissions(permissions)?;
    backup.write_all(bytes)?;
    backup.as_file().sync_all()?;
    backup
        .persist_noclobber(path)
        .context("Could not save a backup of the game stash.")?;
    Ok(())
}

fn ensure_game_closed() -> Result<()> {
    #[cfg(unix)]
    let found = {
        let result = Command::new("ps")
            .args(["-axww", "-o", "comm=", "-o", "args="])
            .output()
            .context("Could not check whether Grim Dawn is running.")?;
        ensure!(
            result.status.success(),
            "Could not check whether Grim Dawn is running."
        );
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .any(game_process)
    };
    #[cfg(windows)]
    let found = {
        let result = Command::new("tasklist")
            .args(["/NH", "/FO", "CSV", "/FI", "IMAGENAME eq Grim Dawn.exe"])
            .output()
            .context("Could not check whether Grim Dawn is running.")?;
        ensure!(
            result.status.success(),
            "Could not check whether Grim Dawn is running."
        );
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .any(|line| line.to_ascii_lowercase().starts_with("\"grim dawn.exe\","))
    };
    #[cfg(not(any(unix, windows)))]
    bail!("This system cannot check whether Grim Dawn is running.");
    #[cfg(any(unix, windows))]
    ensure!(!found, CLOSE_GAME);
    Ok(())
}

#[cfg(unix)]
fn game_process(line: &str) -> bool {
    let line = line.trim_start().to_ascii_lowercase();
    let prefix = match line.split_once("grim dawn.exe") {
        Some((prefix, suffix)) if suffix.is_empty() || suffix.starts_with([' ', '"', '\t']) => {
            prefix
        }
        _ => return false,
    };
    prefix.is_empty()
        || prefix.ends_with(['/', '\\'])
        || prefix.split_whitespace().next().is_some_and(|command| {
            command
                .rsplit('/')
                .next()
                .is_some_and(|name| name.starts_with("wine") || name == "cxbottle")
        })
}

fn find_space(
    tab: &TransferTab,
    (width, height): (u32, u32),
    item_size: &mut impl FnMut(&str) -> Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || width > tab.width || height > tab.height {
        return None;
    }
    let mut occupied = vec![false; (tab.width * tab.height) as usize];
    for entry in &tab.items {
        let (x, y) = (entry.x, entry.y);
        if x.fract() != 0.0
            || y.fract() != 0.0
            || x < 0.0
            || y < 0.0
            || x >= tab.width as f32
            || y >= tab.height as f32
        {
            return None;
        }
        let (x, y) = (x as u32, y as u32);
        // An unknown existing item may exceed the new-item default. Keep
        // every cell to the right and below its anchor clear of new items.
        let (w, h) = item_size(&entry.item.base_name).unwrap_or((tab.width - x, tab.height - y));
        if w == 0 || h == 0 || w > tab.width - x || h > tab.height - y {
            return None;
        }
        for row in y..y + h {
            let start = (row * tab.width + x) as usize;
            occupied[start..start + w as usize].fill(true);
        }
    }

    for y in 0..=tab.height - height {
        for x in 0..=tab.width - width {
            if (y..y + height).all(|row| {
                let start = (row * tab.width + x) as usize;
                occupied[start..start + width as usize]
                    .iter()
                    .all(|cell| !cell)
            }) {
                return Some((x, y));
            }
        }
    }
    None
}

fn exact_save_item(d: &PhysicalDescriptor) -> Result<SaveItem> {
    let mut single = d.clone();
    single.stack_count = Some(1);
    single
        .validate_for_transfer()
        .context("This item is missing details needed to send it safely.")?;
    let quantity = d
        .stack_count
        .filter(|&stack| stack > 0)
        .context("This item's stack size is missing.")?;
    let number =
        |value: Option<i64>| -> Result<u32> { Ok(u32::try_from(value.unwrap_or_default())?) };
    Ok(SaveItem {
        base_name: d.base_record.clone().unwrap_or_default(),
        prefix_name: d.prefix_record.clone().unwrap_or_default(),
        suffix_name: d.suffix_record.clone().unwrap_or_default(),
        modifier_name: d.modifier_record.clone().unwrap_or_default(),
        transmute_name: d.transmute_record.clone().unwrap_or_default(),
        seed: d.item_seed.unwrap_or_default(),
        component_name: d.component_record.clone().unwrap_or_default(),
        relic_bonus: d.relic_completion_bonus_record.clone().unwrap_or_default(),
        component_seed: d.component_seed.unwrap_or_default(),
        augment_name: d.augment_record.clone().unwrap_or_default(),
        unknown1: number(d.legacy_unknown)?,
        augment_seed: d.augment_seed.unwrap_or_default(),
        ascended_name: d.ascendant_record.clone().unwrap_or_default(),
        ascended_2h_name: d.ascendant_2h_record.clone().unwrap_or_default(),
        completion: number(d.materia_combines)?,
        stack_size: quantity,
        seed_rerolls: d.seed_rerolls.unwrap_or_default(),
        affix_rerolls: d.affix_rerolls.unwrap_or_default(),
        ..SaveItem::default()
    })
}

fn game_descriptor(stash: &TransferStash, hardcore: bool, item: &SaveItem) -> PhysicalDescriptor {
    PhysicalDescriptor {
        base_record: Some(item.base_name.clone()),
        prefix_record: Some(item.prefix_name.clone()),
        suffix_record: Some(item.suffix_name.clone()),
        modifier_record: Some(item.modifier_name.clone()),
        transmute_record: Some(item.transmute_name.clone()),
        component_record: Some(item.component_name.clone()),
        relic_completion_bonus_record: Some(item.relic_bonus.clone()),
        augment_record: Some(item.augment_name.clone()),
        ascendant_record: Some(item.ascended_name.clone()),
        ascendant_2h_record: Some(item.ascended_2h_name.clone()),
        item_seed: Some(item.seed),
        component_seed: Some(item.component_seed),
        augment_seed: Some(item.augment_seed),
        seed_rerolls: Some(item.seed_rerolls),
        affix_rerolls: Some(item.affix_rerolls),
        stack_count: Some(item.stack_size),
        materia_combines: Some(i64::from(item.completion)),
        legacy_unknown: Some(i64::from(item.unknown1)),
        hardcore: Some(hardcore),
        mod_name: Some(stash.mod_label.clone()),
        field_availability: [
            "ascendant_record",
            "ascendant_2h_record",
            "seed_rerolls",
            "affix_rerolls",
        ]
        .map(str::to_owned)
        .into(),
        ..PhysicalDescriptor::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_model::{save::SaveStashTheme, transfer::encode_transfer};

    fn test_stash() -> TransferStash {
        TransferStash {
            version: 11,
            expansion: 7,
            mod_label: String::new(),
            tabs: vec![TransferTab {
                tab: 0,
                width: 4,
                height: 4,
                theme: Some(SaveStashTheme {
                    border: 0,
                    background: 0,
                    icon: 0,
                    foreground: 0,
                    title: "Test".into(),
                }),
                items: vec![TransferItem {
                    item: SaveItem {
                        base_name: "first".into(),
                        ..Default::default()
                    },
                    index: 0,
                    x: 0.0,
                    y: 0.0,
                }],
            }],
        }
    }

    fn exact_item() -> SaveItem {
        SaveItem {
            base_name: "second".into(),
            prefix_name: "prefix".into(),
            suffix_name: "suffix".into(),
            modifier_name: "modifier".into(),
            transmute_name: "transmute".into(),
            seed: u32::MAX,
            component_name: "component".into(),
            relic_bonus: "completion bonus".into(),
            augment_name: "augment".into(),
            component_seed: 12,
            augment_seed: 13,
            ascended_name: "ascended".into(),
            ascended_2h_name: "ascended 2h".into(),
            seed_rerolls: 4,
            affix_rerolls: 5,
            unknown1: 0x7fff_ffff,
            completion: 2,
            stack_size: 6,
            ..Default::default()
        }
    }

    fn set_up() -> (tempfile::TempDir, PathBuf, TransferStash, Vault, VaultItem) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("transfer.gsh");
        let stash = test_stash();
        fs::write(&path, encode_transfer(&stash).unwrap()).unwrap();
        let vault = Vault::open(directory.path().join("vault.sqlite")).unwrap();
        let descriptor = game_descriptor(&stash, true, &exact_item());
        let item = VaultItem::new("second".into(), descriptor, ItemState::Available, 0).unwrap();
        insert_item(&vault.connection, &item).unwrap();
        (directory, path, stash, vault, item)
    }

    #[test]
    fn offline_send_preserves_exact_item_and_existing_grid_and_backs_up_original() {
        let (_directory, path, before, mut vault, item) = set_up();
        let report = vault
            .send_to_stash(&item.item_id, &path, |_| Some((2, 4)), || Ok(()))
            .unwrap();
        assert_eq!(report.tab, 1);
        assert_eq!(
            fs::read(report.backup_path).unwrap(),
            encode_transfer(&before).unwrap()
        );
        let mut expected = before;
        expected.tabs[0].items.push(TransferItem {
            item: exact_item(),
            index: 1,
            x: 2.0,
            y: 0.0,
        });
        assert_eq!(parse_transfer(&fs::read(&path).unwrap()).unwrap(), expected);
        assert_eq!(
            vault.get_item(&item.item_id).unwrap().unwrap().state,
            ItemState::GameOwned
        );
        assert!(
            vault
                .send_to_stash(&item.item_id, &path, |_| Some((1, 1)), || Ok(()))
                .is_err()
        );
    }

    #[test]
    fn offline_send_refuses_a_running_game_and_an_unsafe_placement() {
        let (directory, path, before, mut vault, item) = set_up();
        let error = vault
            .send_to_stash(
                &item.item_id,
                &path,
                |_| Some((1, 1)),
                || anyhow::bail!(CLOSE_GAME),
            )
            .unwrap_err();
        assert_eq!(error.to_string(), CLOSE_GAME);
        let full = vault
            .send_to_stash(&item.item_id, &path, |_| None, || Ok(()))
            .unwrap_err();
        assert!(full.to_string().contains("no room"));
        assert_eq!(fs::read(&path).unwrap(), encode_transfer(&before).unwrap());
        assert_eq!(
            vault.get_item(&item.item_id).unwrap().unwrap().state,
            ItemState::Available
        );
        assert!(!fs::read_dir(directory.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "bak")
        }));
    }

    #[test]
    fn offline_write_recovery_completes_only_when_file_has_the_recorded_bytes() {
        let (_directory, path, _, mut vault, item) = set_up();
        let path = path.canonicalize().unwrap();
        let before = hash(b"before");
        let after = hash(b"after");
        vault
            .connection
            .execute(
                "INSERT INTO offline_transfer VALUES (?1, ?2, ?3, ?4)",
                params![
                    path.as_os_str().as_encoded_bytes(),
                    item.item_id,
                    before.as_slice(),
                    after.as_slice()
                ],
            )
            .unwrap();
        set_item_state(
            &vault.connection,
            &item.item_id,
            ItemState::Reserved,
            None,
            0,
        )
        .unwrap();
        assert!(
            vault
                .resolve_offline_transfer(&path, &hash(b"changed"))
                .is_err()
        );
        assert_eq!(
            vault.get_item(&item.item_id).unwrap().unwrap().state,
            ItemState::Reserved
        );
        vault.resolve_offline_transfer(&path, &after).unwrap();
        assert_eq!(
            vault.get_item(&item.item_id).unwrap().unwrap().state,
            ItemState::GameOwned
        );
    }

    #[test]
    fn import_keeps_game_custody_and_refreshes_identical_and_removed_items() {
        let (_directory, path, mut stash, mut vault, _) = set_up();
        let original = fs::read(&path).unwrap();
        assert_eq!(vault.import_game_stash(&path).unwrap(), 1);
        assert_eq!(vault.import_game_stash(&path).unwrap(), 0);
        assert_eq!(fs::read(&path).unwrap(), original);
        let filter = crate::VaultFilter {
            state: Some(ItemState::GameOwned),
            ..Default::default()
        };
        assert_eq!(vault.query_items(&filter).unwrap().len(), 1);

        stash.tabs[0].items.clear();
        fs::write(&path, encode_transfer(&stash).unwrap()).unwrap();
        assert_eq!(vault.import_game_stash(&path).unwrap(), 0);
        assert!(vault.query_items(&filter).unwrap().is_empty());

        fs::write(&path, original).unwrap();
        assert_eq!(vault.import_game_stash(&path).unwrap(), 1);
        assert_eq!(vault.query_items(&filter).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn process_detection_matches_direct_and_wine_process_names() {
        assert!(game_process("Grim Dawn.exe Grim Dawn.exe"));
        assert!(game_process(r"C:\Games\Grim Dawn\x64\Grim Dawn.exe"));
        assert!(game_process(
            r"/opt/CrossOver/wine64-preloader C:\Games\Grim Dawn.exe -x64"
        ));
        assert!(!game_process("bash bash -c echo Grim Dawn.exe"));
    }
}
