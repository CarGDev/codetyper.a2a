//! The advisory lock that serialises every ledger reader and writer, across threads and processes: flock through
//! `std::fs::File::try_lock` polled for at most `LOCK_WAIT`, so a stuck holder makes callers return `Busy` (the dispatcher
//! skips that tick) instead of hanging. A crashed holder releases the lock with its file descriptor: no stale lock exists.
use super::ledger_files::NOFOLLOW;
use std::fs::{File, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a busy ledger is waited for, and how often it is looked at.
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(2);
const LOCK_POLL: Duration = Duration::from_millis(25);

pub(super) enum LockError {
    Busy,
    Symlink,
    Io(String),
}

/// Held while alive; dropping it closes the file, which releases the lock.
pub(super) struct Guard(File);

fn open_error(path: &Path, e: std::io::Error) -> LockError {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        LockError::Symlink
    } else {
        LockError::Io(e.kind().to_string())
    }
}

fn wait(file: &File, shared: bool) -> Result<(), LockError> {
    let started = Instant::now();
    loop {
        let tried = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match tried {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                std::thread::sleep(LOCK_POLL)
            }
            Err(TryLockError::WouldBlock) => return Err(LockError::Busy),
            Err(TryLockError::Error(e)) => return Err(LockError::Io(e.kind().to_string())),
        }
    }
}

/// Open (creating it private from the start, mode 0600, never through a symlink) and take the exclusive lock.
pub(super) fn exclusive(path: &Path) -> Result<Guard, LockError> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(path)
        .map_err(|e| open_error(path, e))?;
    wait(&file, false)?;
    Ok(Guard(file))
}

/// A shared lock on an EXISTING lock file (nothing is created); `None` when no writer ever made one.
pub(super) fn shared_existing(path: &Path) -> Result<Option<Guard>, LockError> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(None);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW)
        .open(path)
        .map_err(|e| open_error(path, e))?;
    wait(&file, true)?;
    Ok(Some(Guard(file)))
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
