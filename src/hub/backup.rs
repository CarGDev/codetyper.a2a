//! The pre-migration backup of the hub database: a consistent snapshot published once, atomically.
use super::migrations::user_version;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

pub(super) type Snapshot = dyn Fn(&Connection, &Path) -> Result<(), String>;
pub(super) type Publish = dyn Fn(&Path, &Path) -> Result<(), String>;

/// What `backup` did, so the caller can say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BackupOutcome {
    /// A new backup was published.
    Taken,
    /// A backup of that version already existed and was left alone.
    AlreadyThere,
    /// Another process migrated first, so nothing was published.
    Superseded,
}

/// The file a backup of version `from` is published as: `<db>.bak-v<from>`.
pub(super) fn backup_path(path: &Path, from: i64) -> PathBuf {
    let mut bak = path.as_os_str().to_owned();
    bak.push(format!(".bak-v{from}"));
    bak.into()
}

/// A consistent snapshot of the whole database, WAL included (`VACUUM INTO`), written to `target`.
pub(super) fn snapshot_into(conn: &Connection, target: &Path) -> Result<(), String> {
    let target_text = target
        .to_str()
        .ok_or_else(|| format!("snapshot path is not valid UTF-8: {}", target.display()))?;
    conn.execute("VACUUM INTO ?1", [target_text])
        .map_err(|e| format!("snapshot failed: {e}"))?;
    // opened for writing: some platforms refuse to flush a read-only handle
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("snapshot not flushed: {e}"))
}

/// Keep a snapshot of the file as it is at version `from` in `<db>.bak-v<from>`, once: an existing backup is never
/// replaced. It is taken before the migration transaction (so a slow copy never holds the write lock), written under
/// a temporary name and published atomically (so a crash leaves no truncated backup that would be trusted later), and
/// discarded if another process migrated the file in the meantime (it would no longer be a copy of the old file). Any
/// failure is an error: a migration that cannot be backed up does not start.
pub(super) fn backup(
    conn: &Connection,
    path: &Path,
    label: i64,
    expected_version: i64,
    snapshot: &Snapshot,
    publisher: &Publish,
) -> Result<BackupOutcome, String> {
    let bak = backup_path(path, label);
    if bak.exists() {
        return Ok(BackupOutcome::AlreadyThere);
    }
    let tmp = temp_path(&bak);
    let outcome = snapshot(conn, &tmp).and_then(|()| {
        if snapshot_version(&tmp)? != expected_version {
            return Ok(BackupOutcome::Superseded);
        }
        publisher(&tmp, &bak).map(|()| BackupOutcome::Taken)
    });
    let _ = std::fs::remove_file(&tmp);
    outcome
}

fn snapshot_version(tmp: &Path) -> Result<i64, String> {
    let taken = Connection::open(tmp).map_err(|e| format!("snapshot unreadable: {e}"))?;
    user_version(&taken)
}

/// Move the finished snapshot into place unless a backup is already there.
pub(super) fn publish(tmp: &Path, bak: &Path) -> Result<(), String> {
    publish_with(tmp, bak, &|from, to| std::fs::hard_link(from, to))
}

/// `publish` with the linking step injectable. A hard link fails if the target exists, which is what keeps an
/// existing backup safe. On a filesystem without hard links the snapshot is renamed into place instead (still atomic,
/// and an existing backup is checked first); if that fails too, publishing fails closed.
pub(super) fn publish_with(
    tmp: &Path,
    bak: &Path,
    link: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    match link(tmp, bak) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) if bak.exists() => Ok(()),
        Err(link_error) => std::fs::rename(tmp, bak).map_err(|e| {
            format!(
                "cannot publish {}: {e} (hard link failed first: {link_error})",
                bak.display()
            )
        }),
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary name next to `bak`, unique in this process (counter) and across processes (pid, clock).
pub(super) fn temp_path(bak: &Path) -> PathBuf {
    let mut tmp = bak.as_os_str().to_owned();
    tmp.push(format!(
        ".tmp-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(tmp)
}

/// A snapshot still being written is younger than this; older temporary files belong to a crashed process.
const STALE_TEMP_AGE: Duration = Duration::from_secs(3600);

/// Remove temporary snapshots a crashed process left next to the database (best effort).
pub(super) fn sweep_stale_temps(path: &Path) {
    let (Some(dir), Some(db_name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| is_temp_snapshot_name(name, db_name));
        let is_old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > STALE_TEMP_AGE);
        if is_ours && is_old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `<db>.bak-v<digits>.tmp-<digits>-<digits>[-<digits>]`, nothing looser.
fn is_temp_snapshot_name(name: &str, db_name: &str) -> bool {
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let Some(rest) = name
        .strip_prefix(db_name)
        .and_then(|r| r.strip_prefix(".bak-v"))
    else {
        return false;
    };
    let Some((version, groups)) = rest.split_once(".tmp-") else {
        return false;
    };
    let parts: Vec<&str> = groups.split('-').collect();
    all_digits(version) && matches!(parts.len(), 2 | 3) && parts.iter().all(|p| all_digits(p))
}

#[cfg(test)]
#[path = "../../tests/unit/hub/backup_tests.rs"]
mod tests;
