//! The v6 -> v7 upgrade: lease columns on `tasks`, a backup first, a grandfathered lease for
//! `working` rows, and the same result however many processes open the file.
use super::*;
use crate::hub::db::{self, open};

fn temp_db(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-mig-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (dir.clone(), dir.join("t.db"))
}

fn add_task(conn: &Connection, id: &str, state: &str) {
    conn.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at) \
         VALUES (?, 'c', 'a', 'b', ?, '[]', '[]', 't', 't')",
        rusqlite::params![id, state],
    )
    .unwrap();
}

/// A fresh database turned into what a v6 binary left behind: no lease columns, version 6, with one
/// task per interesting state.
fn make_v6(path: &Path) {
    drop(open(path).unwrap());
    let conn = Connection::open(path).unwrap();
    crate::hub::migrations_v10::strip_for_tests(&conn);
    conn.execute_batch(
        "DROP TABLE IF EXISTS task_questions; ALTER TABLE tasks DROP COLUMN size;
         DROP INDEX idx_deps_dep; DROP INDEX idx_tasks_release; DROP INDEX idx_nudges_pending;
         DROP TABLE task_deps;
         ALTER TABLE tasks DROP COLUMN dispatch_attempts; ALTER TABLE tasks DROP COLUMN released_at;
         ALTER TABLE nudges DROP COLUMN pending_since; ALTER TABLE nudges DROP COLUMN reopen_attempts;
         ALTER TABLE nudges DROP COLUMN reason;
         DROP INDEX idx_tasks_lease;
         ALTER TABLE tasks DROP COLUMN lease_expires_at;
         ALTER TABLE tasks DROP COLUMN lease_retried;
         PRAGMA user_version = 6;",
    )
    .unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    for (id, state) in [
        ("t-working", "working"),
        ("t-submitted", "submitted"),
        ("t-input", "input-required"),
        ("t-done", "completed"),
    ] {
        add_task(&conn, id, state);
    }
}

fn lease_of(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row(
        "SELECT lease_expires_at FROM tasks WHERE id = ?",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

fn columns(conn: &Connection, table: &str) -> Vec<(String, String, i64, Option<String>)> {
    let mut st = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .unwrap();
    st.query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .flatten()
        .collect()
}

fn index_names(conn: &Connection) -> Vec<String> {
    let mut st = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='index' AND name LIKE 'idx_%' ORDER BY name",
        )
        .unwrap();
    st.query_map([], |r| r.get(0)).unwrap().flatten().collect()
}

#[test]
fn a_fresh_database_is_v8_with_lease_columns_and_index() {
    let (dir, path) = temp_db("fresh");
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    let cols = columns(&conn, "tasks");
    let lease = cols.iter().find(|c| c.0 == "lease_expires_at").unwrap();
    assert_eq!((lease.1.as_str(), lease.2), ("TEXT", 0), "nullable text");
    let retried = cols.iter().find(|c| c.0 == "lease_retried").unwrap();
    assert_eq!(
        (retried.1.as_str(), retried.2, retried.3.as_deref()),
        ("INTEGER", 1, Some("0"))
    );
    assert!(index_names(&conn).contains(&"idx_tasks_lease".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_v6_database_keeps_every_row_and_gets_a_valid_backup() {
    let (dir, path) = temp_db("v6");
    make_v6(&path);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 4);
    let retried: i64 = conn
        .query_row("SELECT SUM(lease_retried) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(retried, 0);
    let backup = Connection::open(dir.join("t.db.bak-v6")).unwrap();
    assert_eq!(
        user_version(&backup).unwrap(),
        6,
        "the backup is the v6 file"
    );
    let saved: i64 = backup
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(saved, 4);
    assert!(
        !columns(&backup, "tasks")
            .iter()
            .any(|c| c.0 == "lease_expires_at")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_working_rows_are_grandfathered_for_one_lease_period() {
    let (dir, path) = temp_db("grandfather");
    make_v6(&path);
    let before = db::now();
    let conn = open(&path).unwrap();
    let granted = lease_of(&conn, "t-working").expect("a working row gets a lease");
    // the same length a claim gets: grandfathered tasks are not treated differently from claimed ones
    let secs = crate::hub::lease_ops::lease_secs() as i64;
    let min = db::iso_ago_ms(-(secs - 5) * 1000);
    let max = db::iso_ago_ms(-(secs + 5) * 1000);
    assert!(
        granted > min && granted < max,
        "{granted} not in ({min}, {max}) from {before}"
    );
    for id in ["t-submitted", "t-input", "t-done"] {
        assert_eq!(lease_of(&conn, id), None, "{id}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every table and index definition, whitespace-normalised, by name.
fn shape(conn: &Connection) -> std::collections::BTreeMap<String, String> {
    let mut st = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL")
        .unwrap();
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .flatten()
        .map(|(name, sql)| {
            let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
            (
                name,
                flat.replace(" ,", ",")
                    .replace("( ", "(")
                    .replace(" )", ")"),
            )
        })
        .collect()
}

#[test]
fn an_upgraded_database_has_the_same_shape_as_a_fresh_one() {
    let (dir, path) = temp_db("shape-up");
    make_v6(&path);
    let upgraded = open(&path).unwrap();
    let (fresh_dir, fresh_path) = temp_db("shape-fresh");
    let fresh = open(&fresh_path).unwrap();
    let (up, fr) = (shape(&upgraded), shape(&fresh));
    assert!(
        fr.len() > 20,
        "tables and indexes were compared: {}",
        fr.len()
    );
    assert_eq!(up, fr);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&fresh_dir);
}

fn backup_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("t.db.bak") || n.contains(".tmp"))
        .collect();
    names.sort();
    names
}

#[test]
fn the_backup_holds_rows_that_were_only_in_the_wal() {
    let (dir, path) = temp_db("wal");
    make_v6(&path);
    let keeper = Connection::open(&path).unwrap();
    keeper
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
        .unwrap();
    keeper
        .execute_batch("PRAGMA wal_autocheckpoint = 0; PRAGMA foreign_keys = OFF")
        .unwrap();
    add_task(&keeper, "t-wal", "completed");
    let wal = std::fs::metadata(dir.join("t.db-wal")).unwrap().len();
    assert!(wal > 0, "the new row is only in the write-ahead log");
    drop(open(&path).unwrap());
    let backup = Connection::open(dir.join("t.db.bak-v6")).unwrap();
    let saved: i64 = backup
        .query_row("SELECT COUNT(*) FROM tasks WHERE id = 't-wal'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(saved, 1, "a committed row must be in the backup");
    assert_eq!(user_version(&backup).unwrap(), 6);
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failing_backup_aborts_the_migration_and_leaves_the_old_version() {
    let (dir, path) = temp_db("nobackup");
    make_v6(&path);
    let conn = Connection::open(&path).unwrap();
    let err = migrate_with(&conn, &path, &|_, _| Err("disk full".into())).unwrap_err();
    assert!(err.contains("disk full"), "{err}");
    assert_eq!(user_version(&conn).unwrap(), 6);
    assert!(
        !columns(&conn, "tasks")
            .iter()
            .any(|c| c.0 == "lease_expires_at")
    );
    assert_eq!(backup_files(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_publish_failure_aborts_the_migration_and_leaves_the_old_version_and_no_files() {
    let (dir, path) = temp_db("publish-fails");
    make_v6(&path);
    let conn = Connection::open(&path).unwrap();
    let err = migrate_full(&conn, &path, &backup::snapshot_into, &|_, _| {
        Err("cannot publish: read-only".into())
    })
    .unwrap_err();
    assert!(err.contains("read-only"), "{err}");
    assert_eq!(user_version(&conn).unwrap(), 6);
    assert!(
        !columns(&conn, "tasks")
            .iter()
            .any(|c| c.0 == "lease_expires_at")
    );
    assert_eq!(backup_files(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_backup_that_another_process_already_took_is_kept_and_the_migration_goes_on() {
    let (dir, path) = temp_db("existing-backup");
    make_v6(&path);
    std::fs::write(dir.join("t.db.bak-v6"), "older backup").unwrap();
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        std::fs::read_to_string(dir.join("t.db.bak-v6")).unwrap(),
        "older backup"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_v1_database_with_a_working_task_reaches_v8_with_a_lease() {
    let (dir, path) = temp_db("v1");
    std::fs::create_dir_all(&dir).unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TABLE agents (name TEXT PRIMARY KEY, card TEXT, updated_at TEXT);
         CREATE TABLE tasks (id TEXT PRIMARY KEY, context_id TEXT, from_agent TEXT, to_agent TEXT, state TEXT, status_message TEXT,
           history TEXT, artifacts TEXT, created_at TEXT, updated_at TEXT, requester_seen_at TEXT, directory TEXT, from_directory TEXT, from_session TEXT);
         CREATE TABLE sessions (agent TEXT, directory TEXT, session_id TEXT, tmux_target TEXT, status TEXT, created_at TEXT);
         CREATE TABLE nudges (key TEXT, task_id TEXT, context_id TEXT, target TEXT, kind TEXT, created_at TEXT);
         CREATE TABLE hop_allow (context_id TEXT, grants INTEGER, notified_level INTEGER, last_continue_msg TEXT);
         CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT, task_id TEXT, context_id TEXT, kind TEXT, agent TEXT, detail TEXT,
           tokens_in INTEGER, tokens_out INTEGER, cost_usd REAL);
         INSERT INTO agents VALUES ('build', '{}', 't');
         INSERT INTO tasks VALUES ('t-working', 'c1', 'build', 'build', 'working', NULL, '[]', '[]', 't', 't', NULL, NULL, NULL, NULL);
         INSERT INTO tasks VALUES ('t-done', 'c1', 'build', 'build', 'completed', NULL, '[]', '[]', 't', 't', NULL, NULL, NULL, NULL);",
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(
        lease_of(&conn, "t-working").is_some(),
        "a legacy working row is grandfathered"
    );
    assert_eq!(lease_of(&conn, "t-done"), None);
    assert!(dir.join("t.db.bak-v1").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn several_processes_opening_a_v6_file_at_once_migrate_it_once() {
    let (dir, path) = temp_db("race");
    make_v6(&path);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let p = path.clone();
            std::thread::spawn(move || open(&p).map(|c| user_version(&c).unwrap()))
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert!(
        results.iter().all(|r| matches!(r, Ok(SCHEMA_VERSION))),
        "{results:?}"
    );
    assert_eq!(
        backup_files(&dir),
        ["t.db.bak-v6"],
        "exactly one backup, no temporary files left"
    );
    let conn = open(&path).unwrap();
    let first = lease_of(&conn, "t-working");
    assert!(first.is_some());
    drop(open(&path).unwrap());
    assert_eq!(
        lease_of(&conn, "t-working"),
        first,
        "grandfathered once, not on every open"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_v7_database_is_not_migrated_again() {
    let (dir, path) = temp_db("v7");
    make_v6(&path);
    drop(open(&path).unwrap());
    let backup = dir.join("t.db.bak-v6");
    std::fs::remove_file(&backup).unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute(
        "UPDATE tasks SET lease_expires_at = 'sentinel', lease_retried = 1 WHERE id = 't-working'",
        [],
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    assert_eq!(lease_of(&conn, "t-working").as_deref(), Some("sentinel"));
    assert!(!backup.exists(), "no second backup, no second migration");
    let _ = std::fs::remove_dir_all(&dir);
}
