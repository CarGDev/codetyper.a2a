//! The v7 -> v8 upgrade: pending-delivery columns on `nudges`, retry/release columns on `tasks`, the `task_deps`
//! table, backfills, a backup first, and the refusal to open a database written by a newer binary.
use super::*;
use crate::hub::db::{self, open};
use std::collections::BTreeMap;

fn temp_db(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-mig8-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (dir.clone(), dir.join("t.db"))
}

/// What a v7 binary left behind: a fresh database without any v8 object, version 7, and three tasks
/// (one that used its lease retry, one that did not, one finished).
fn make_v7(path: &Path) {
    drop(open(path).unwrap());
    let conn = Connection::open(path).unwrap();
    crate::hub::migrations_v10::strip_for_tests(&conn);
    conn.execute_batch(
        "DROP TABLE IF EXISTS task_questions; ALTER TABLE tasks DROP COLUMN size;
         DROP INDEX IF EXISTS idx_deps_dep; DROP INDEX IF EXISTS idx_tasks_release; DROP INDEX IF EXISTS idx_nudges_pending;
         DROP TABLE IF EXISTS task_deps;
         ALTER TABLE tasks DROP COLUMN dispatch_attempts; ALTER TABLE tasks DROP COLUMN released_at;
         ALTER TABLE nudges DROP COLUMN pending_since; ALTER TABLE nudges DROP COLUMN reopen_attempts;
         ALTER TABLE nudges DROP COLUMN reason;
         PRAGMA user_version = 7;
         PRAGMA foreign_keys = OFF;",
    )
    .unwrap();
    for (id, state, retried, created) in [
        ("t-retried", "working", 1, "2026-01-01T00:00:00.000Z"),
        ("t-fresh", "submitted", 0, "2026-01-02T00:00:00.000Z"),
        ("t-done", "completed", 0, "2026-01-03T00:00:00.000Z"),
    ] {
        conn.execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, lease_retried) \
             VALUES (?, 'c', 'a', 'b', ?, '[]', '[]', ?, 't', ?)",
            rusqlite::params![id, state, created, retried],
        )
        .unwrap();
    }
}

fn scalar(conn: &Connection, sql: &str) -> String {
    conn.query_row(sql, [], |r| r.get::<_, rusqlite::types::Value>(0))
        .map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            other => format!("{other:?}"),
        })
        .unwrap()
}

fn shape(conn: &Connection) -> BTreeMap<String, String> {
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
fn a_v7_database_upgrades_to_v8_and_keeps_every_row() {
    let (dir, path) = temp_db("rows");
    make_v7(&path);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM tasks"), "3");
    assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM task_deps"), "0");
    assert_eq!(scalar(&conn, "PRAGMA integrity_check"), "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_v7_backup_holds_the_v7_file_and_wal_only_rows() {
    let (dir, path) = temp_db("backup");
    make_v7(&path);
    let keeper = Connection::open(&path).unwrap();
    keeper
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
        .unwrap();
    keeper
        .execute_batch("PRAGMA wal_autocheckpoint = 0; PRAGMA foreign_keys = OFF")
        .unwrap();
    keeper
        .execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, history, artifacts, created_at, updated_at) VALUES ('t-wal','c','a','b','[]','[]','t','t')",
            [],
        )
        .unwrap();
    drop(open(&path).unwrap());
    let backup = Connection::open(dir.join("t.db.bak-v7")).unwrap();
    assert_eq!(user_version(&backup).unwrap(), 7);
    assert_eq!(
        scalar(&backup, "SELECT COUNT(*) FROM tasks WHERE id = 't-wal'"),
        "1"
    );
    assert!(!has_column(&backup, "tasks", "dispatch_attempts"));
    drop(keeper);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_backfill_turns_a_used_lease_retry_into_two_attempts_and_marks_every_task_released() {
    let (dir, path) = temp_db("backfill");
    make_v7(&path);
    let conn = open(&path).unwrap();
    let attempts = |id: &str| {
        scalar(
            &conn,
            &format!("SELECT dispatch_attempts FROM tasks WHERE id = '{id}'"),
        )
    };
    assert_eq!(attempts("t-retried"), "2");
    assert_eq!(attempts("t-fresh"), "0");
    assert_eq!(attempts("t-done"), "0");
    for (id, created) in [
        ("t-retried", "2026-01-01T00:00:00.000Z"),
        ("t-fresh", "2026-01-02T00:00:00.000Z"),
        ("t-done", "2026-01-03T00:00:00.000Z"),
    ] {
        assert_eq!(
            scalar(
                &conn,
                &format!("SELECT released_at FROM tasks WHERE id = '{id}'")
            ),
            created
        );
    }
    assert_eq!(
        scalar(
            &conn,
            "SELECT lease_retried FROM tasks WHERE id = 't-retried'"
        ),
        "1",
        "the old column is kept"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_columns_have_the_agreed_types_and_defaults() {
    let (dir, path) = temp_db("columns");
    let conn = open(&path).unwrap();
    let col = |table: &str, name: &str| {
        let mut st = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        st.query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })
        .unwrap()
        .flatten()
        .find(|c| c.0 == name)
        .unwrap_or_else(|| panic!("{table}.{name} is missing"))
    };
    assert_eq!(
        col("tasks", "dispatch_attempts"),
        (
            "dispatch_attempts".into(),
            "INTEGER".into(),
            1,
            Some("0".into())
        )
    );
    assert_eq!(col("tasks", "released_at").1, "TEXT");
    assert_eq!(col("tasks", "released_at").2, 0);
    assert_eq!(
        col("nudges", "reopen_attempts"),
        (
            "reopen_attempts".into(),
            "INTEGER".into(),
            1,
            Some("0".into())
        )
    );
    assert_eq!(col("nudges", "pending_since").2, 0);
    assert_eq!(col("nudges", "reason").2, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_upgraded_database_has_the_same_shape_as_a_fresh_one_including_v8_objects() {
    let (dir, path) = temp_db("shape-up");
    make_v7(&path);
    let upgraded = shape(&open(&path).unwrap());
    let (fresh_dir, fresh_path) = temp_db("shape-fresh");
    let fresh = shape(&open(&fresh_path).unwrap());
    for name in [
        "task_deps",
        "idx_deps_dep",
        "idx_tasks_release",
        "idx_nudges_pending",
    ] {
        assert!(fresh.contains_key(name), "{name} is in a fresh database");
    }
    assert_eq!(upgraded, fresh);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&fresh_dir);
}

#[test]
fn deleting_a_task_removes_its_dependencies_and_the_pair_is_unique() {
    let (dir, path) = temp_db("cascade");
    let conn = open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, status, created_at, updated_at) VALUES ('a','{}','active','t','t');
         INSERT INTO contexts (id, state, created_at, updated_at) VALUES ('c','active','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, history, artifacts, created_at, updated_at) VALUES ('t1','c','a','a','[]','[]','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, history, artifacts, created_at, updated_at) VALUES ('t2','c','a','a','[]','[]','t','t');
         INSERT INTO task_deps (task_id, depends_on, created_at) VALUES ('t2','t1','t');",
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES ('t2','t1','t')",
            []
        )
        .is_err(),
        "the same pair twice"
    );
    assert!(
        conn.execute(
            "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES ('t2','nope','t')",
            []
        )
        .is_err(),
        "a dependency on a task that does not exist"
    );
    conn.execute("DELETE FROM tasks WHERE id = 't1'", [])
        .unwrap();
    assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM task_deps"), "0");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn several_processes_opening_a_v7_file_at_once_migrate_it_once_with_one_backup() {
    let (dir, path) = temp_db("race");
    make_v7(&path);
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
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("t.db.bak") || n.contains(".tmp"))
        .collect();
    names.sort();
    assert_eq!(names, ["t.db.bak-v7"]);
    let conn = open(&path).unwrap();
    assert_eq!(
        scalar(
            &conn,
            "SELECT dispatch_attempts FROM tasks WHERE id = 't-retried'"
        ),
        "2"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_v8_database_is_not_migrated_or_backfilled_again() {
    let (dir, path) = temp_db("again");
    make_v7(&path);
    drop(open(&path).unwrap());
    std::fs::remove_file(dir.join("t.db.bak-v7")).unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute(
        "UPDATE tasks SET dispatch_attempts = 1, released_at = NULL WHERE id = 't-retried'",
        [],
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    assert_eq!(
        scalar(
            &conn,
            "SELECT dispatch_attempts FROM tasks WHERE id = 't-retried'"
        ),
        "1"
    );
    assert_eq!(
        scalar(
            &conn,
            "SELECT COUNT(*) FROM tasks WHERE released_at IS NULL"
        ),
        "1"
    );
    assert!(!dir.join("t.db.bak-v7").exists(), "no second backup");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failing_backup_leaves_a_v7_database_at_v7() {
    let (dir, path) = temp_db("nobackup");
    make_v7(&path);
    let conn = Connection::open(&path).unwrap();
    let err = migrate_with(&conn, &path, &|_, _| Err("disk full".into())).unwrap_err();
    assert!(err.contains("disk full"), "{err}");
    assert_eq!(user_version(&conn).unwrap(), 7);
    assert!(!has_column(&conn, "tasks", "dispatch_attempts"));
    assert!(!table_exists(&conn, "task_deps"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_legacy_v1_file_reaches_v8_with_released_tasks() {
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
         INSERT INTO tasks VALUES ('t-old', 'c1', 'build', 'build', 'submitted', NULL, '[]', '[]', 'made', 't', NULL, NULL, NULL, NULL);",
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        scalar(&conn, "SELECT released_at FROM tasks WHERE id = 't-old'"),
        "made"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_database_from_a_newer_binary_is_refused_and_left_untouched() {
    let (dir, path) = temp_db("newer");
    drop(open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    let err = db::open(&path).unwrap_err();
    assert!(
        err.contains("newer") && err.contains("99"),
        "a clear error: {err}"
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 99);
    assert!(!dir.join("t.db.bak-v8").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
