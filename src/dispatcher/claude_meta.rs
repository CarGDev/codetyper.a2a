//! The per-session meta file of a headless Claude session (`<runs>/<session>.json`: folder, started flag, started
//! conversations). Read-modify-write is done under an advisory lock, and a finished turn writes its meta before its pid
//! file goes, so a wake that starts right after a run can neither read an old list nor start while it is being written.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn meta_file(runs: &Path, session: &str) -> PathBuf {
    runs.join(format!("{session}.json"))
}

/// Locks of sessions whose meta has not changed for this long are removed with the next write.
const LOCK_MAX_AGE: Duration = Duration::from_secs(7 * 86_400);

/// The lock file next to the meta (`<session>.lock`; the active-run scan only looks at `.pid` files).
fn lock_file(runs: &Path, session: &str) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(runs)
        .map_err(|err| format!("cannot create {}: {err}", runs.display()))?;
    let path = runs.join(format!("{session}.lock"));
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))
}

fn read_unlocked(runs: &Path, session: &str) -> Value {
    std::fs::read_to_string(meta_file(runs, session))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// The meta, read while no update is in the middle of writing it. Fails closed: without the lock there is no read,
/// because an unlocked read could act on a list another wake is about to change.
pub(super) fn read(runs: &Path, session: &str) -> Result<Value, String> {
    let lock = lock_file(runs, session)?;
    lock.lock_shared()
        .map_err(|err| format!("cannot lock the meta of session {session}: {err}"))?;
    Ok(read_unlocked(runs, session))
}

/// Write to a temporary file and rename it over the meta, so a reader never sees a truncated file.
pub(super) fn write(runs: &Path, session: &str, meta: &Value) -> Result<(), String> {
    std::fs::create_dir_all(runs)
        .map_err(|err| format!("cannot create {}: {err}", runs.display()))?;
    let target = meta_file(runs, session);
    let tmp = runs.join(format!("{session}.json.tmp{}", std::process::id()));
    std::fs::write(&tmp, meta.to_string())
        .and_then(|()| std::fs::rename(&tmp, &target))
        .map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot write {}: {err}", target.display())
        })
}

/// Read the meta, let `change` edit it, write it back, all under the exclusive lock (released when `lock` drops).
/// Without the lock `change` never runs. Lock files of sessions that are gone are cleaned up on the way.
pub(super) fn update(
    runs: &Path,
    session: &str,
    change: impl FnOnce(&mut Value),
) -> Result<(), String> {
    let lock = lock_file(runs, session)?;
    lock.lock()
        .map_err(|err| format!("cannot lock the meta of session {session}: {err}"))?;
    let mut meta = read_unlocked(runs, session);
    change(&mut meta);
    write(runs, session, &meta)?;
    remove_dead_locks(runs, session);
    Ok(())
}

/// Remove `<x>.lock` files whose `<x>.json` is missing or untouched for `LOCK_MAX_AGE`; never the lock in use.
fn remove_dead_locks(runs: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(runs) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(session) = name.strip_suffix(".lock").filter(|s| *s != keep) else {
            continue;
        };
        let age = std::fs::metadata(meta_file(runs, session))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok());
        if age.is_none_or(|age| age > LOCK_MAX_AGE) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Name the task the starting run works on, for the sidebars; no task removes an earlier run's name.
pub(super) fn note_task(runs: &Path, session: &str, task: Option<&str>) {
    let file = runs.join(format!("{session}.{}", crate::paths::RUN_TASK_EXT));
    // display only: a failure costs the log lines, never the turn
    let _ = match task {
        Some(task) => std::fs::write(file, task),
        None => std::fs::remove_file(file),
    };
}

/// A run is over: record what it left in the meta, and only then let go of its pid file (a wake that comes in
/// between sees the run as still busy instead of reading the old meta).
pub(super) fn finish_turn(
    runs: &Path,
    session: &str,
    pid_file: &Path,
    change: impl FnOnce(&mut Value),
) {
    if let Err(err) = update(runs, session, change) {
        // the run is over either way: a pid file that stayed would keep the session busy for ever
        crate::dispatcher::dispatcher::log(&format!(
            "claude meta of session {session} not updated: {err}"
        ));
    }
    let _ = std::fs::remove_file(pid_file);
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_meta_tests.rs"]
mod tests;
