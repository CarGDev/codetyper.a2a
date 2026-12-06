//! Reading the ledger for `codetypera2a usage`, strictly read-only: no folder or file is created, nothing is moved aside
//! (a corrupt line is counted, not quarantined), and the lock is only tried for a bounded time so a stuck writer can never
//! hang the command.
use super::config::UsageConfig;
use super::ledger::LedgerRow;
use super::ledger_files::ROTATED;
use super::lock::{self, LockError};
use super::window::{self, Row, WindowError, cycle};
use chrono::{DateTime, FixedOffset, Utc};
use std::path::Path;

#[derive(Debug)]
pub enum ViewError {
    Busy,
    Symlink,
    Io,
    Window(WindowError),
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViewError::Busy => write!(f, "ledger is busy, try again"),
            ViewError::Symlink => write!(
                f,
                "the usage folder or a ledger file is a symlink; it is not read"
            ),
            ViewError::Io => write!(f, "the ledger cannot be read"),
            ViewError::Window(_) => write!(f, "invalid reset day"),
        }
    }
}

fn lock_error(e: LockError) -> ViewError {
    match e {
        LockError::Busy => ViewError::Busy,
        LockError::Symlink => ViewError::Symlink,
        LockError::Io(_) => ViewError::Io,
    }
}

/// The rows of one file and how many lines were not rows (a last line cut short counts too).
fn rows_of(path: &Path) -> Result<(Vec<LedgerRow>, usize), ViewError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => return Err(ViewError::Symlink),
        Ok(_) => {}
        Err(_) => return Ok((Vec::new(), 0)),
    }
    let text =
        String::from_utf8_lossy(&std::fs::read(path).map_err(|_| ViewError::Io)?).into_owned();
    let complete = text.rfind('\n').map_or(0, |i| i + 1);
    let (mut rows, mut bad, mut at) = (Vec::new(), 0, 0);
    for line in text.split('\n') {
        let whole = at < complete;
        at += line.len() + 1;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<LedgerRow>(line) {
            Ok(row) if whole && row.when().is_some() => rows.push(row),
            _ => bad += 1,
        }
    }
    Ok((rows, bad))
}

/// The tokens of the configured provider in the cycle that contains `now`, and a note when lines were unreadable.
/// A missing usage folder is zero.
pub fn totals(
    dir: &Path,
    now: DateTime<Utc>,
    tz: FixedOffset,
    cfg: &UsageConfig,
) -> Result<(u64, Option<String>), ViewError> {
    let cycle = cycle(now, tz, cfg.reset_day).map_err(ViewError::Window)?;
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => return Err(ViewError::Symlink),
        Ok(_) => {}
        Err(_) => return Ok((0, None)),
    }
    let _lock = lock::shared_existing(&dir.join("ledger.lock")).map_err(lock_error)?;
    let (mut all, mut bad) = (Vec::new(), 0);
    for name in ROTATED.iter().copied().chain(["ledger.jsonl"]) {
        let (rows, skipped) = rows_of(&dir.join(name))?;
        all.extend(rows);
        bad += skipped;
    }
    let rows: Vec<Row> = all
        .into_iter()
        .filter_map(|r| {
            Some(Row {
                ts: r.when()?,
                model: format!("{}/{}", r.provider, r.model),
                input: r.input,
                output: r.output,
                reasoning: r.reasoning,
            })
        })
        .collect();
    let note = (bad > 0).then(|| format!("{bad} ledger line(s) are not valid rows; they are set aside the next time the ledger is written"));
    Ok((window::total(&rows, &cycle, now, &cfg.provider), note))
}
