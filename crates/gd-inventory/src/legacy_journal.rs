//! Classify legacy queue evidence without replaying or cleaning up a transfer.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::sqlite::{GdiaRow, GdiaSqliteReader};

const JOURNAL: &str = "standalone-viewer-transfer.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyJournalClassification {
    Clear,
    InvalidJournal,
    PendingQueued,
    PendingDeliveryObserved,
    PendingAmbiguous,
    PendingReturned,
    PendingUnknown,
    AcknowledgedCleanupOutstanding,
    AcknowledgedRowAbsent,
    IdentityConflict,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Journal {
    item_id: i64,
    fingerprint: String,
    queue_path: String,
    published_utc: String,
    state: u8,
    acknowledgement_path: Option<String>,
    deleted_before: Vec<String>,
}

/// Inspect a native queue root. Without a database reader, acknowledged
/// journals remain outstanding until their row can be verified.
pub fn classify_legacy_journal(
    queue_root: impl AsRef<Path>,
    database: Option<&mut GdiaSqliteReader>,
) -> Result<LegacyJournalClassification> {
    classify(queue_root.as_ref(), None, database)
}

/// Inspect a mounted queue using an explicitly configured Windows queue root
/// (for example, CrossOver's original C:\\ path). Journal paths are rebased only
/// after matching that root and validating every relative component.
pub fn classify_mapped_legacy_journal(
    queue_root: impl AsRef<Path>,
    windows_queue_root: &str,
    database: Option<&mut GdiaSqliteReader>,
) -> Result<LegacyJournalClassification> {
    let root = windows_path(windows_queue_root).context("invalid configured Windows queue root")?;
    classify(queue_root.as_ref(), Some(&root), database)
}

fn classify(
    queue_root: &Path,
    windows_root: Option<&str>,
    database: Option<&mut GdiaSqliteReader>,
) -> Result<LegacyJournalClassification> {
    use LegacyJournalClassification::*;
    let absolute_root = std::path::absolute(queue_root)?;
    let root = match absolute_root.canonicalize() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Clear),
        Err(error) => return Err(error.into()),
    };
    let journal_path = root.join(JOURNAL);
    let journal = match journal_path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => fs::read(&journal_path)?,
        Ok(_) => return Ok(InvalidJournal),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            for entry in fs::read_dir(&root)? {
                if entry?
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{JOURNAL}.tmp-"))
                {
                    return Ok(InvalidJournal);
                }
            }
            return Ok(Clear);
        }
        Err(error) => return Err(error.into()),
    };
    let Ok(journal) = serde_json::from_slice::<Journal>(&journal) else {
        return Ok(InvalidJournal);
    };
    if journal.item_id <= 0
        || journal.fingerprint.is_empty()
        || journal.fingerprint.contains(['\n', '\r', '\0'])
        || !valid_publication_time(&journal.published_utc)
        || journal.state > 1
        || (journal.state == 1 && journal.acknowledgement_path.is_none())
    {
        return Ok(InvalidJournal);
    }
    let resolve = |path, subdirectory| {
        let path =
            validated_relative_path(&absolute_root, &root, windows_root, path, subdirectory)?;
        Ok::<_, anyhow::Error>(path)
    };
    let Ok(outgoing) = resolve(&journal.queue_path, "outgoing") else {
        return Ok(InvalidJournal);
    };
    if let Some(path) = &journal.acknowledgement_path
        && resolve(path, "deleted").is_err()
    {
        return Ok(InvalidJournal);
    }
    let Ok(deleted_before) = journal
        .deleted_before
        .iter()
        .map(|path| resolve(path, "deleted").map(|path| relative_key(&path)))
        .collect::<Result<HashSet<_>>>()
    else {
        return Ok(InvalidJournal);
    };

    let row_present = if let Some(database) = database {
        match database.read_player(journal.item_id)? {
            Some(row) if legacy_row_matches(&row, &journal.fingerprint) => Some(true),
            Some(_) => return Ok(IdentityConflict),
            None => Some(false),
        }
    } else {
        None
    };
    if journal.state == 1 {
        return Ok(if row_present == Some(false) {
            AcknowledgedRowAbsent
        } else {
            AcknowledgedCleanupOutstanding
        });
    }

    let queued = csv_matches(&root.join(outgoing), &journal.fingerprint)?;
    let deleted_matches = count_matches(&root, "deleted", &journal.fingerprint, &deleted_before)?;
    let returned_matches = count_matches(&root, "ingoing", &journal.fingerprint, &HashSet::new())?;
    Ok(match (queued, deleted_matches, returned_matches) {
        (true, 0, 0) => PendingQueued,
        (false, 1, 0) => PendingDeliveryObserved,
        (false, 0, 1) => PendingReturned,
        (false, 0, 0) => PendingUnknown,
        _ => PendingAmbiguous,
    })
}

fn legacy_row_matches(row: &GdiaRow, fingerprint: &str) -> bool {
    let item = &row.state;
    let field = |value: &Option<String>| value.as_deref().unwrap_or_default().trim().to_owned();
    item.stack_count == Some(1)
        && item.field_availability.has_expansion_fields()
        && [
            item.mod_label.clone().unwrap_or_default(),
            u8::from(row.raw_is_hardcore.unwrap_or_default() != 0).to_string(),
            field(&item.base),
            field(&item.prefix),
            field(&item.suffix),
            row.raw_seeds.item.unwrap_or_default().to_string(),
            item.seed_rerolls.unwrap_or_default().to_string(),
            field(&item.modifier),
            field(&item.component),
            field(&item.completion_bonus),
            row.raw_seeds.component.unwrap_or_default().to_string(),
            field(&item.augment),
            row.raw_seeds.augment.unwrap_or_default().to_string(),
            field(&item.transmute),
            field(&item.ascendant),
            field(&item.ascendant_2h),
            item.affix_rerolls.unwrap_or_default().to_string(),
        ]
        .join(";")
            == fingerprint
}

fn valid_publication_time(value: &str) -> bool {
    let Some(value) = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix("+00:00"))
    else {
        return false;
    };
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if value.contains('.')
        && (fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    let [
        y1,
        y2,
        y3,
        y4,
        b'-',
        m1,
        m2,
        b'-',
        d1,
        d2,
        b'T',
        h1,
        h2,
        b':',
        i1,
        i2,
        b':',
        s1,
        s2,
    ] = whole.as_bytes()
    else {
        return false;
    };
    if ![y1, y2, y3, y4, m1, m2, d1, d2, h1, h2, i1, i2, s1, s2]
        .into_iter()
        .all(u8::is_ascii_digit)
    {
        return false;
    }
    let pair = |tens: u8, ones: u8| (tens - b'0') * 10 + ones - b'0';
    let year = u16::from(pair(*y1, *y2)) * 100 + u16::from(pair(*y3, *y4));
    let days = match pair(*m1, *m2) {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year > 0
        && (1..=days).contains(&pair(*d1, *d2))
        && pair(*h1, *h2) < 24
        && pair(*i1, *i2) < 60
        && pair(*s1, *s2) < 60
}

fn windows_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let bytes = path.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":/" {
        return None;
    }
    let path = path.trim_end_matches('/');
    path.get(3..)?
        .split('/')
        .all(valid_component)
        .then(|| path.to_owned())
}

fn valid_component(component: &str) -> bool {
    !matches!(component, "" | "." | "..") && !component.contains(['\\', ':', '\0'])
}

fn validated_relative_path(
    absolute_root: &Path,
    root: &Path,
    windows_root: Option<&str>,
    path: &str,
    subdirectory: &str,
) -> Result<PathBuf> {
    let relative = if let Some(windows_root) = windows_root {
        let path = windows_path(path).context("invalid Windows journal path")?;
        let (prefix, rest) = path
            .split_at_checked(windows_root.len())
            .context("journal path outside queue root")?;
        ensure!(
            prefix.eq_ignore_ascii_case(windows_root),
            "journal path outside queue root"
        );
        let relative = rest
            .strip_prefix('/')
            .context("journal path outside queue root")?;
        PathBuf::from(relative)
    } else {
        let path = Path::new(path);
        path.strip_prefix(absolute_root)
            .or_else(|_| path.strip_prefix(root))
            .context("journal path outside queue root")?
            .to_owned()
    };
    let mut components = relative.components();
    let first = components
        .next()
        .context("missing journal queue directory")?;
    ensure!(
        first
            .as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(subdirectory)),
        "unexpected journal queue directory"
    );
    let mut relative = PathBuf::from(subdirectory);
    let mut full = root.join(subdirectory);
    require_entry_type(&full, false)?;
    let mut components = components.peekable();
    while let Some(component) = components.next() {
        let name = component
            .as_os_str()
            .to_str()
            .context("non-UTF-8 journal path")?;
        ensure!(valid_component(name), "invalid journal path component");
        relative.push(name);
        full.push(name);
        require_entry_type(&full, components.peek().is_none())?;
    }
    ensure!(is_csv(&relative), "journal queue path is not a CSV");
    Ok(relative)
}

fn require_entry_type(path: &Path, file: bool) -> Result<()> {
    match path.symlink_metadata() {
        Ok(metadata) => ensure!(
            if file {
                metadata.is_file()
            } else {
                metadata.is_dir()
            },
            "unsafe journal queue path {}",
            path.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn relative_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

fn is_csv(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
}

fn count_matches(
    root: &Path,
    directory: &str,
    fingerprint: &str,
    excluded: &HashSet<String>,
) -> Result<usize> {
    let mut pending = vec![root.join(directory)];
    let mut count = 0;
    while let Some(directory) = pending.pop() {
        require_entry_type(&directory, false)?;
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file()
                && is_csv(&path)
                && !excluded.contains(&relative_key(path.strip_prefix(root)?))
                && csv_matches(&path, fingerprint)?
            {
                count += 1;
            }
        }
    }
    Ok(count)
}

fn csv_matches(path: &Path, fingerprint: &str) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    // Read only enough bytes for an exact match, plus a BOM and line ending.
    let mut line = Vec::new();
    BufReader::new(file)
        .take(fingerprint.len() as u64 + 6)
        .read_until(b'\n', &mut line)?;
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line);
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    Ok(line == fingerprint.as_bytes())
}
