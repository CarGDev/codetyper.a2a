//! Unit tests for the hub database: events, usage, openers and the schema upgrades.
use super::super::migrations::{SCHEMA_VERSION, table_exists, user_version};
use super::*;

#[test]
fn record_event_stores_a_row_and_never_panics_without_a_table() {
    let dir = std::env::temp_dir().join(format!("a2a-db-ev-{}", std::process::id()));
    let conn = open(&dir.join("t.db")).unwrap();
    record_event(
        &conn,
        Some("t1"),
        Some("c1"),
        "task_created",
        Some("a"),
        Some("b"),
    );
    let (k, d, tin): (String, String, Option<i64>) = conn
        .query_row(
            "SELECT kind, detail, tokens_in FROM events WHERE task_id='t1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((k.as_str(), d.as_str(), tin), ("task_created", "b", None));
    conn.execute("DROP TABLE events", []).unwrap();
    record_event(&conn, None, None, "x", None, None); // swallowed
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn db_overrides_do_not_restrict_external_parents_or_reject_relative_paths() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("a2a-db-perms-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    let external = root.join("external.db");
    open(&external).unwrap();
    assert_eq!(
        std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let relative = format!("a2a-relative-{}.db", std::process::id());
    drop(open(Path::new(&relative)).unwrap());
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{relative}{suffix}"));
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn read_compat_opener_rejects_writes() {
    let dir = std::env::temp_dir().join(format!("a2a-db-read-only-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("hub.db");
    drop(open(&path).unwrap());
    let (conn, warning) = open_read_compat(&path).unwrap();
    assert!(warning.is_none());
    assert!(
        conn.execute("CREATE TABLE should_not_write (id INTEGER)", [])
            .is_err()
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn temp_db(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-db-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("t.db");
    (dir, path)
}

/// What a binary of schema 2 writes: no `model` column in the INSERT.
fn insert_old_style(conn: &Connection, kind: &str, detail: Option<&str>) {
    conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, cost_usd) VALUES (?,?,?,?,?,?,?,?,?)",
        rusqlite::params![now(), "t1", "c1", kind, "build", detail, 10, 2, 0.5],
    )
    .unwrap();
}

fn model_of(conn: &Connection, detail: &str) -> Option<String> {
    conn.query_row("SELECT model FROM events WHERE detail = ?", [detail], |r| {
        r.get(0)
    })
    .unwrap()
}

fn event_columns(conn: &Connection) -> Vec<String> {
    let mut st = conn.prepare("PRAGMA table_info(events)").unwrap();
    st.query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .flatten()
        .collect()
}

/// Turn a freshly created database into the schema-4 shape: no lease columns, no cache columns, no
/// `sessions.backend`, version 4.
fn downgrade_to_v4(path: &Path) {
    let conn = Connection::open(path).unwrap();
    crate::hub::migrations::strip_v10_for_tests(&conn);
    conn.execute_batch("DROP INDEX idx_tasks_lease; ALTER TABLE tasks DROP COLUMN lease_expires_at; ALTER TABLE tasks DROP COLUMN lease_retried;").unwrap();
    conn.execute_batch("ALTER TABLE events DROP COLUMN tokens_cache_read; ALTER TABLE events DROP COLUMN tokens_cache_write; ALTER TABLE sessions DROP COLUMN backend; PRAGMA user_version = 4;").unwrap();
}

/// Turn a freshly created database into the schema-3 shape: no `source`, `ref`, ingest table, version 3.
fn downgrade_to_v3(path: &Path) {
    downgrade_to_v4(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "DROP INDEX idx_events_source_model; DROP INDEX idx_events_source_ref; DROP TABLE ingest_offsets;
         ALTER TABLE events DROP COLUMN source; ALTER TABLE events DROP COLUMN ref; PRAGMA user_version = 3;",
    )
    .unwrap();
}

/// Turn a freshly created database into the schema-2 shape: no `model`, no index, version 2.
fn downgrade_to_v2(path: &Path) {
    downgrade_to_v3(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("DROP INDEX idx_events_model; ALTER TABLE events DROP COLUMN model; PRAGMA user_version = 2;").unwrap();
}

#[test]
fn a_fresh_database_has_the_model_column_index_and_version() {
    let (dir, path) = temp_db("fresh");
    let conn = open(&path).unwrap();
    let version = user_version(&conn).unwrap();
    let columns = event_columns(&conn);
    let index = exists(
        &conn,
        "SELECT 1 FROM sqlite_master WHERE type='index' AND name = ?",
        &["idx_events_model"],
    );
    insert_old_style(&conn, "usage", Some("old")); // an older binary's INSERT still works
    let old_model = model_of(&conn, "old");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(version, SCHEMA_VERSION);
    assert!(columns.contains(&"model".to_string()), "{columns:?}");
    assert!(index);
    assert_eq!(old_model, None);
}

#[test]
fn record_usage_stores_the_model_in_its_column() {
    let (dir, path) = temp_db("usage");
    let conn = open(&path).unwrap();
    record_usage(
        &conn,
        "t1",
        "c1",
        "build",
        10,
        2,
        Some(0.5),
        Some("openai/gpt-5.6-luna"),
        "{}",
    );
    record_usage(&conn, "t2", "c1", "build", 10, 2, None, None, "{}");
    let models: Vec<Option<String>> = conn
        .prepare("SELECT model FROM events WHERE kind = 'usage' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(models, vec![Some("openai/gpt-5.6-luna".to_string()), None]);
}

#[test]
fn a_v2_database_gets_the_column_backfilled_from_detail_and_a_backup() {
    let (dir, path) = temp_db("v2");
    drop(open(&path).unwrap());
    downgrade_to_v2(&path);
    let raw = Connection::open(&path).unwrap();
    insert_old_style(&raw, "usage", Some(r#"{"model":"a/known"}"#));
    insert_old_style(&raw, "usage", Some(r#"{"cost":1}"#));
    insert_old_style(&raw, "usage", Some("not json"));
    insert_old_style(&raw, "usage", Some(r#"{"model":""}"#));
    insert_old_style(&raw, "usage", Some(r#"{"model":7}"#));
    insert_old_style(&raw, "nudge_delivered", Some(r#"{"model":"a/not-usage"}"#));
    drop(raw);

    let conn = open(&path).unwrap();
    let got = [
        model_of(&conn, r#"{"model":"a/known"}"#),
        model_of(&conn, r#"{"cost":1}"#),
        model_of(&conn, "not json"),
        model_of(&conn, r#"{"model":""}"#),
        model_of(&conn, r#"{"model":7}"#),
        model_of(&conn, r#"{"model":"a/not-usage"}"#),
    ];
    let index = exists(
        &conn,
        "SELECT 1 FROM sqlite_master WHERE type='index' AND name = ?",
        &["idx_events_model"],
    );
    let (version, rows) = (
        user_version(&conn).unwrap(),
        conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))
            .unwrap(),
    );
    let backup = path.with_extension("db.bak-v2").exists();
    drop(conn);
    let again = open(&path).unwrap(); // idempotent
    let (version2, rows2) = (
        user_version(&again).unwrap(),
        again
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))
            .unwrap(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        [Some("a/known".to_string()), None, None, None, None, None]
    );
    assert!(index && backup);
    assert_eq!(
        (version, rows, version2, rows2),
        (SCHEMA_VERSION, 6, SCHEMA_VERSION, 6)
    );
}

#[test]
fn a_v3_database_gets_source_and_ref_keeps_its_rows_and_is_backed_up_once() {
    let (dir, path) = temp_db("v3");
    drop(open(&path).unwrap());
    downgrade_to_v3(&path);
    let raw = Connection::open(&path).unwrap();
    insert_old_style(&raw, "usage", Some("kept"));
    drop(raw);
    let conn = open(&path).unwrap();
    let (version, columns) = (user_version(&conn).unwrap(), event_columns(&conn));
    let source: Option<String> = conn
        .query_row("SELECT source FROM events WHERE detail = 'kept'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let indexes = ["idx_events_source_model", "idx_events_source_ref"].map(|i| {
        exists(
            &conn,
            "SELECT 1 FROM sqlite_master WHERE type='index' AND name = ?",
            &[i],
        )
    });
    let offsets = table_exists(&conn, "ingest_offsets");
    let backups = (
        path.with_extension("db.bak-v3").exists(),
        path.with_extension("db.bak-v2").exists(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(version, SCHEMA_VERSION);
    assert!(
        columns.contains(&"source".to_string()) && columns.contains(&"ref".to_string()),
        "{columns:?}"
    );
    assert_eq!(
        source, None,
        "NULL source is read as opencode, not backfilled"
    );
    assert_eq!(indexes, [true, true]);
    assert!(offsets);
    assert_eq!(backups, (true, false));
}

#[test]
fn a_v4_database_gets_the_session_backend_column_keeps_its_rows_and_is_backed_up_once() {
    let (dir, path) = temp_db("v4");
    drop(open(&path).unwrap());
    downgrade_to_v4(&path);
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('mentor','{}','t','t');
         INSERT INTO sessions (agent, directory, session_id, created_at) VALUES ('mentor','/p','ses_old','t');",
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    let version = user_version(&conn).unwrap();
    let backend: Option<String> = conn
        .query_row(
            "SELECT backend FROM sessions WHERE session_id = 'ses_old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let backups = (
        path.with_extension("db.bak-v4").exists(),
        path.with_extension("db.bak-v3").exists(),
    );
    drop(conn);
    let again = open(&path).unwrap(); // second open: no-op
    let version2 = user_version(&again).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((version, version2), (SCHEMA_VERSION, SCHEMA_VERSION));
    assert_eq!(
        backend, None,
        "NULL backend is read as opencode, not backfilled"
    );
    assert_eq!(backups, (true, false));
}

#[test]
fn a_v2_database_goes_through_v3_to_v4_in_one_open() {
    let (dir, path) = temp_db("v2to4");
    drop(open(&path).unwrap());
    downgrade_to_v2(&path);
    let conn = open(&path).unwrap();
    let (version, columns) = (user_version(&conn).unwrap(), event_columns(&conn));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(version, SCHEMA_VERSION);
    assert!(
        ["model", "source", "ref"]
            .iter()
            .all(|c| columns.contains(&c.to_string())),
        "{columns:?}"
    );
}

fn sourced<'a>(reference: &'a str, tokens_in: i64) -> SourcedUsage<'a> {
    SourcedUsage {
        source: "claude-code",
        reference,
        ts: "2026-10-24T00:00:00.000Z",
        session: "s1",
        tokens_in,
        tokens_out: 1,
        cache_read: None,
        cache_write: None,
        cost_usd: None,
        model: "claude-sonnet-5-5",
        detail: "{}",
    }
}

#[test]
fn record_usage_from_is_unique_per_source_and_reference() {
    let (dir, path) = temp_db("sourced");
    let conn = open(&path).unwrap();
    let (first, again, other) = (
        record_usage_from(&conn, &sourced("m1", 5)),
        record_usage_from(&conn, &sourced("m1", 9)),
        record_usage_from(
            &conn,
            &SourcedUsage {
                source: "other",
                ..sourced("m1", 5)
            },
        ),
    );
    record_usage(&conn, "t", "c", "build", 1, 1, None, None, "{}"); // NULL ref rows never collide
    record_usage(&conn, "t", "c", "build", 1, 1, None, None, "{}");
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((first, again, other, rows), (true, false, true, 4));
}

#[test]
fn sourced_usage_attributes_only_one_trusted_claude_session() {
    let (dir, path) = temp_db("sourced-agent");
    let conn = open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES
            ('alice', '{}', 'now', 'now'), ('bob', '{}', 'now', 'now'), ('', '{}', 'now', 'now');
         INSERT INTO sessions (agent, directory, session_id, created_at, backend)
            VALUES ('alice', '/tmp/project', 'unique', 'now', 'claude'),
                   ('alice', '/tmp/project', 'duplicate-same', 'now', 'claude'),
                   ('alice', '/tmp/project-alt', 'duplicate-same', 'now', 'claude'),
                   ('', '/tmp/project', 'duplicate-same', 'now', 'claude'),
                   ('alice', '/tmp/project', 'ambiguous', 'now', 'claude'),
                   ('bob', '/tmp/project', 'ambiguous', 'now', 'claude'),
                   ('bob', '/tmp/project', 'opencode', 'now', 'opencode'),
                   ('', '/tmp/project', 'empty-agent', 'now', 'claude');",
    )
    .unwrap();
    for (reference, session) in [
        ("unique", "unique"),
        ("duplicate-same", "duplicate-same"),
        ("missing", "missing"),
        ("ambiguous", "ambiguous"),
        ("non-claude", "opencode"),
        ("empty-agent", "empty-agent"),
    ] {
        let inserted = record_usage_from(
            &conn,
            &SourcedUsage {
                session,
                reference,
                ..sourced(reference, 1)
            },
        );
        assert!(inserted);
    }
    let mut rows = conn
        .prepare("SELECT ref, agent FROM events WHERE source = 'claude-code' ORDER BY ref")
        .unwrap();
    let rows: Vec<(String, Option<String>)> = rows
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(rows.len(), 6);
    assert_eq!(
        rows.iter().find(|(reference, _)| reference == "unique"),
        Some(&("unique".into(), Some("alice".into())))
    );
    assert_eq!(
        rows.iter()
            .find(|(reference, _)| reference == "duplicate-same"),
        Some(&("duplicate-same".into(), Some("alice".into())))
    );
    assert!(
        rows.iter()
            .filter(|(reference, _)| reference != "unique" && reference != "duplicate-same")
            .all(|(_, agent)| agent.is_none())
    );
}

#[test]
fn several_processes_opening_a_v2_file_at_once_migrate_it_once() {
    let (dir, path) = temp_db("race");
    drop(open(&path).unwrap());
    downgrade_to_v2(&path);
    let raw = Connection::open(&path).unwrap();
    insert_old_style(&raw, "usage", Some(r#"{"model":"a/known"}"#));
    drop(raw);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let p = path.clone();
            std::thread::spawn(move || open(&p).map(|c| user_version(&c).unwrap()))
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let conn = open(&path).unwrap();
    let model = model_of(&conn, r#"{"model":"a/known"}"#);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        results.iter().all(|r| matches!(r, Ok(SCHEMA_VERSION))),
        "{results:?}"
    );
    assert_eq!(model.as_deref(), Some("a/known"));
}

#[test]
fn a_v1_database_is_upgraded_through_v2_to_v3_with_its_model_backfilled() {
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
         INSERT INTO agents VALUES ('build', '{}', '2026-01-01T00:00:00.000Z');
         INSERT INTO tasks VALUES ('t1', 'c1', 'build', 'build', 'completed', NULL, '[]', '[]', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:01.000Z', NULL, NULL, NULL, NULL);
         INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, cost_usd)
           VALUES ('2026-01-01T00:00:01.000Z', 't1', 'c1', 'usage', 'build', '{\"model\":\"a/legacy\"}', 5, 1, NULL);",
    )
    .unwrap();
    drop(raw);
    let conn = open(&path).unwrap();
    let (version, model, tasks) = (
        user_version(&conn).unwrap(),
        model_of(&conn, r#"{"model":"a/legacy"}"#),
        conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
    );
    let (bak1, bak2) = (
        path.with_extension("db.bak-v1").exists(),
        path.with_extension("db.bak-v2").exists(),
    );
    let legacy = Connection::open(path.with_extension("db.bak-v1")).unwrap();
    let legacy_shape = (
        user_version(&legacy).unwrap(),
        table_exists(&legacy, "tasks"),
        table_exists(&legacy, "contexts"),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        legacy_shape,
        (0, true, false),
        "the backup is the original v1 file"
    );
    assert_eq!(
        (version, tasks, bak1, bak2),
        (SCHEMA_VERSION, 1, true, false)
    );
    assert_eq!(model.as_deref(), Some("a/legacy"));
}
