//! The files of the ledger: where they are, creating them private from the start, refusing a symlink, reading rows,
//! setting corrupt lines aside, and rotating a full ledger. Nothing here is outside the usage folder.
use super::ledger::{LedgerError, LedgerRow, Warn};
use crate::targets::atomic::{create_new, write_atomic};
use chrono::{DateTime, Utc};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(super) const FILE_MODE: u32 = 0o600;
/// `O_NOFOLLOW` as the platform defines it, so a symlink swapped in after a check is still refused at the open.
pub(super) const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const DIR_MODE: u32 = 0o700;
const STAMP: &str = "%Y%m%dT%H%M%SZ";
/// A ledger is the current file plus at most two rotated ones.
pub(super) const ROTATED: [&str; 2] = ["ledger.jsonl.2", "ledger.jsonl.1"];
const MAX_ASIDE_COPIES: u32 = 100;

fn io(e: std::io::Error) -> LedgerError {
    LedgerError::Io(e.kind().to_string())
}

pub(super) fn refuse_symlink(path: &Path, what: &'static str) -> Result<(), LedgerError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(LedgerError::Symlink(what)),
        _ => Ok(()),
    }
}

/// The usage folder, created 0700 when missing, and never a symlink.
pub(super) fn ensure_dir(dir: &Path) -> Result<(), LedgerError> {
    refuse_symlink(dir, "the usage folder")?;
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(dir)
            .map_err(io)?;
    }
    Ok(())
}

/// A file's text; `None` when it is not there. Invalid UTF-8 is read lossily (the bad bytes then fail to parse).
pub(super) fn read(path: &Path) -> Result<Option<String>, LedgerError> {
    refuse_symlink(path, "a ledger file")?;
    let mut file = match open_nofollow(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).map_err(io)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Append one line, creating the file 0600, and sync it before returning.
/// Open for reading, refusing a symlink at the open itself (no check-then-open gap).
pub(super) fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW)
        .open(path)
}

pub(super) fn open_append(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(FILE_MODE)
        .custom_flags(NOFOLLOW)
        .open(path)
}

pub(super) fn append_line(path: &Path, line: &str) -> Result<(), LedgerError> {
    refuse_symlink(path, "the ledger")?;
    let created = !path.exists();
    let mut file = open_append(path).map_err(io)?;
    file.write_all(format!("{line}\n").as_bytes()).map_err(io)?;
    file.sync_data().map_err(io)?;
    if created {
        // the new directory entry too (best effort)
        sync_dir(path);
    }
    Ok(())
}

pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), LedgerError> {
    refuse_symlink(path, "a ledger file")?;
    write_atomic(path, bytes, FILE_MODE, &|from, to| {
        std::fs::rename(from, to)
    })
    .map_err(|e| LedgerError::Io(e.replace(&path.display().to_string(), "<file>")))
}

/// `<path>.corrupt-<UTC>[-N]`, one that does not exist yet.
pub(super) fn aside_name(path: &Path, now: DateTime<Utc>) -> Result<PathBuf, LedgerError> {
    let stamp = now.format(STAMP).to_string();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (0..MAX_ASIDE_COPIES)
        .map(|n| match n {
            0 => path.with_file_name(format!("{name}.corrupt-{stamp}")),
            n => path.with_file_name(format!("{name}.corrupt-{stamp}-{n}")),
        })
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .ok_or_else(|| LedgerError::Io("too many corrupt copies".into()))
}

/// The rows of one file. Lines that do not parse (and a last line cut short by a crash) are moved to a `.corrupt-`
/// file first, the good lines stay in the file, and the count is returned as a warning.
pub(super) fn load_file(
    path: &Path,
    now: DateTime<Utc>,
) -> Result<(Vec<LedgerRow>, Option<Warn>), LedgerError> {
    let Some(text) = read(path)? else {
        return Ok((Vec::new(), None));
    };
    let (mut rows, mut good, mut bad) = (Vec::new(), String::new(), String::new());
    let complete_until = text.rfind('\n').map_or(0, |i| i + 1);
    for (start, line) in line_starts(&text) {
        let parsed = (start < complete_until)
            .then(|| serde_json::from_str::<LedgerRow>(line).ok())
            .flatten()
            .filter(|r| r.when().is_some());
        match parsed {
            Some(row) => {
                rows.push(row);
                good.push_str(line);
                good.push('\n');
            }
            None if line.trim().is_empty() => {}
            None => {
                bad.push_str(line);
                bad.push('\n');
            }
        }
    }
    if bad.is_empty() {
        return Ok((rows, None));
    }
    let lines = bad.lines().count();
    // the bad lines are written first: nothing is lost if the next step fails
    let aside = aside_name(path, now)?;
    let mut copy = create_new(&aside, FILE_MODE).map_err(io)?;
    copy.write_all(bad.as_bytes())
        .and_then(|()| copy.sync_all())
        .map_err(io)?;
    sync_dir(path);
    replace(path, good.as_bytes())?;
    Ok((rows, Some(Warn::CorruptLedger { lines })))
}

fn line_starts(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = 0;
    text.split('\n').map(move |line| {
        let start = offset;
        offset += line.len() + 1;
        (start, line)
    })
}

pub(super) fn newest_ts(rows: &[LedgerRow]) -> Option<DateTime<Utc>> {
    rows.iter().filter_map(LedgerRow::when).max()
}

/// Make room when the ledger is over `max_bytes`: `.2` goes only when everything in it is older than `keep_from`
/// (otherwise nothing is rotated and the caller is told), then `.1` becomes `.2` and the ledger becomes `.1`.
pub(super) fn rotate(
    dir: &Path,
    max_bytes: u64,
    keep_from: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<Option<Warn>, LedgerError> {
    let (current, one, two) = (
        dir.join("ledger.jsonl"),
        dir.join(ROTATED[1]),
        dir.join(ROTATED[0]),
    );
    if std::fs::metadata(&current).map_or(0, |m| m.len()) <= max_bytes {
        return Ok(None);
    }
    if two.exists() {
        let (old, _) = load_file(&two, now)?;
        let droppable = keep_from
            .zip(newest_ts(&old))
            .is_some_and(|(keep, newest)| newest < keep)
            || old.is_empty();
        if !droppable {
            return Ok(Some(Warn::RotationSkipped));
        }
        std::fs::remove_file(&two).map_err(io)?;
    }
    if one.exists() {
        refuse_symlink(&one, "a ledger file")?;
        std::fs::rename(&one, &two).map_err(io)?;
    }
    std::fs::rename(&current, &one).map_err(io)?;
    Ok(None)
}

/// Make a new directory entry durable (best effort).
fn sync_dir(path: &Path) {
    if let Some(folder) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = folder.sync_all();
    }
}
