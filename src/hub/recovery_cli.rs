//! `codetypera2a backup` and `codetypera2a restore`: disaster recovery for the hub database. A backup is a
//! consistent snapshot of the whole file (the write-ahead log included) that is checked before it is reported as
//! good; a restore puts a snapshot back and keeps what it replaces. Restoring is destructive (everything written
//! after the snapshot is no longer in the live file), so it is a dry run unless `--yes` is given, and it refuses
//! while a dispatcher of this home is running.
use super::backup::snapshot_into;
use super::migrations::SCHEMA_VERSION;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: codetypera2a backup [--to <dir>]
       codetypera2a restore <file> [--yes]
  backup    write a checked snapshot of the hub database (hub-<UTC time>-v<schema>.db) next to it, or into <dir>
  restore   put a snapshot back. Dry run unless --yes. The file it replaces is kept as <db>.replaced-<UTC time>
            (with its -wal and -shm). Stop the dispatcher and every hub first (`oc stop`); it refuses otherwise";

fn stamp() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string()
}

/// `(integrity ok, schema version)` of a database file, read without changing it.
fn inspect(path: &Path) -> Result<(bool, i64), String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("{} cannot be opened: {e}", path.display()))?;
    let verdict: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| format!("{} is not a readable database: {e}", path.display()))?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok((verdict == "ok", version))
}

/// Write a checked snapshot of `db` into `dir`. Returns the snapshot's path.
pub fn backup_to(db: &Path, dir: &Path) -> Result<PathBuf, String> {
    if !db.is_file() {
        return Err(format!("there is no hub database at {}", db.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("{}: {e}", db.display()))?;
    conn.busy_timeout(std::time::Duration::from_millis(8000))
        .map_err(|e| e.to_string())?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let target = dir.join(format!("hub-{}-v{version}.db", stamp()));
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    snapshot_into(&conn, &target)?;
    crate::paths::ensure_private_file(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    match inspect(&target)? {
        (true, _) => Ok(target),
        (false, _) => {
            let _ = std::fs::remove_file(&target);
            Err("the snapshot failed its integrity check and was removed; the live database was not touched".into())
        }
    }
}

/// What a restore of `snapshot` over `db` would do, or why it must not be done.
pub fn plan_restore(
    db: &Path,
    snapshot: &Path,
    dispatchers_running: usize,
) -> Result<String, String> {
    let (sound, version) = inspect(snapshot)?;
    if !sound {
        return Err(format!(
            "{} fails its integrity check; it is not restored",
            snapshot.display()
        ));
    }
    if version > SCHEMA_VERSION {
        return Err(format!(
            "{} is schema v{version}; this build knows v{SCHEMA_VERSION}. Use the binary that wrote it",
            snapshot.display()
        ));
    }
    if dispatchers_running > 0 {
        return Err(format!(
            "{dispatchers_running} dispatcher(s) of this home are running: stop them and every hub first (`oc stop`)"
        ));
    }
    Ok(format!(
        "restore {} (schema v{version}) over {}; the current file is kept as {}.replaced-<time>. Everything written after the snapshot leaves the live database",
        snapshot.display(),
        db.display(),
        db.display()
    ))
}

/// Put `snapshot` in place of `db`, keeping the replaced file and its WAL files. Returns where they were kept.
pub fn restore(db: &Path, snapshot: &Path) -> Result<PathBuf, String> {
    let kept = PathBuf::from(format!("{}.replaced-{}", db.display(), stamp()));
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{suffix}", db.display()));
        if from.exists() {
            std::fs::rename(&from, format!("{}{suffix}", kept.display()))
                .map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }
    std::fs::copy(snapshot, db).map_err(|e| format!("copy to {}: {e}", db.display()))?;
    crate::paths::ensure_private_file(db).map_err(|e| format!("{}: {e}", db.display()))?;
    match inspect(db)? {
        (true, _) => Ok(kept),
        (false, _) => Err(format!(
            "the restored file fails its integrity check; the previous one is at {}",
            kept.display()
        )),
    }
}

pub fn run_backup(args: &[String]) -> i32 {
    let db = crate::paths::db_path();
    let dir = match args {
        [] => db.parent().map(Path::to_path_buf).unwrap_or_default(),
        [flag, dir] if flag == "--to" => PathBuf::from(dir),
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match backup_to(&db, &dir) {
        Ok(target) => {
            println!("backup written and checked: {}", target.display());
            0
        }
        Err(err) => {
            eprintln!("backup: {err}");
            1
        }
    }
}

pub fn run_restore(args: &[String]) -> i32 {
    let (files, flags): (Vec<&String>, Vec<&String>) =
        args.iter().partition(|a| !a.starts_with("--"));
    let ([file], true) = (files.as_slice(), flags.iter().all(|f| *f == "--yes")) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let (db, snapshot) = (crate::paths::db_path(), PathBuf::from(file));
    let running = crate::dispatcher::dispatcher::registered().len();
    let plan = match plan_restore(&db, &snapshot, running) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("restore: {err}");
            return 1;
        }
    };
    if flags.is_empty() {
        println!("dry run: would {plan}\nrun again with --yes to do it");
        return 0;
    }
    match restore(&db, &snapshot) {
        Ok(kept) => {
            println!("restored. The replaced database is at {}", kept.display());
            0
        }
        Err(err) => {
            eprintln!("restore: {err}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::db::open;

    fn home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("a2a-dr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn agents(db: &Path) -> i64 {
        open(db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM agents", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn a_backup_is_a_checked_snapshot_and_a_restore_brings_it_back_keeping_what_it_replaces() {
        let dir = home("roundtrip");
        let db = dir.join("hub.db");
        crate::hub::db::ensure_agent(&open(&db).unwrap(), "before").unwrap();
        let snapshot = backup_to(&db, &dir.join("backups")).unwrap();
        assert_eq!(inspect(&snapshot).unwrap(), (true, SCHEMA_VERSION));
        crate::hub::db::ensure_agent(&open(&db).unwrap(), "after").unwrap();
        assert_eq!(agents(&db), 2);
        assert!(
            plan_restore(&db, &snapshot, 1)
                .unwrap_err()
                .contains("stop them"),
            "never under a running dispatcher"
        );
        assert!(
            plan_restore(&db, &snapshot, 0)
                .unwrap()
                .contains("schema v")
        );
        let kept = restore(&db, &snapshot).unwrap();
        assert_eq!(agents(&db), 1, "the state of the snapshot is back");
        assert_eq!(
            agents(&kept),
            2,
            "what was replaced is still there to go back to"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_sound_database_or_is_from_a_newer_build_is_never_restored() {
        let dir = home("refuse");
        let db = dir.join("hub.db");
        drop(open(&db).unwrap());
        let junk = dir.join("junk.db");
        std::fs::write(&junk, b"this is not a database").unwrap();
        assert!(plan_restore(&db, &junk, 0).is_err());
        let newer = backup_to(&db, &dir).unwrap();
        Connection::open(&newer)
            .unwrap()
            .execute_batch("PRAGMA user_version = 9999")
            .unwrap();
        assert!(
            plan_restore(&db, &newer, 0)
                .unwrap_err()
                .contains("this build knows")
        );
        assert!(
            backup_to(&dir.join("missing.db"), &dir)
                .unwrap_err()
                .contains("no hub database")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
