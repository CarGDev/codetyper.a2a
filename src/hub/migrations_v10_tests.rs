//! The v9 -> v10 upgrade: additive, repeatable, and nothing that was there before is lost or changed.
use super::*;
use crate::hub::db::open;
use crate::hub::migrations_v10;
use std::collections::BTreeMap;

fn temp_db(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-mig10-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (dir.clone(), dir.join("t.db"))
}

const V10_TABLES: [&str; 4] = [
    "task_executions",
    "task_reports",
    "instructions",
    "agent_capabilities",
];
const V10_COLUMNS: [(&str, &str); 20] = [
    ("tasks", "current_execution_id"),
    ("tasks", "not_before"),
    ("tasks", "required_capabilities"),
    ("tasks", "capability_policy"),
    ("task_questions", "execution_id"),
    ("task_questions", "category"),
    ("task_questions", "authority"),
    ("task_questions", "options"),
    ("task_questions", "recommended"),
    ("task_questions", "context"),
    ("task_questions", "mechanism"),
    ("task_questions", "native_id"),
    ("task_questions", "dedup_key"),
    ("task_questions", "resolution"),
    ("task_questions", "delivered_at"),
    ("nudges", "acknowledged_at"),
    ("nudges", "resolved_at"),
    ("nudges", "resolution"),
    ("nudges", "reminders"),
    ("events", "execution_id"),
];

/// What a v9 binary left behind: no v10 object, version 9, and rows in every table an upgrade could touch.
fn make_v9(path: &Path) {
    drop(open(path).unwrap());
    let conn = Connection::open(path).unwrap();
    migrations_v10::strip_for_tests(&conn);
    conn.execute_batch(
        "PRAGMA user_version = 9;
         INSERT INTO agents (name, card, created_at, updated_at) VALUES ('a', '{}', 't', 't'), ('b', '{}', 't', 't');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c', 't', 't');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, from_session)
           VALUES ('t-open', 'c', 'a', 'b', 'input-required', '[{\"messageId\":\"m1\",\"parts\":[{\"text\":\"brief\"}]}]', '[{\"name\":\"kept\"}]', 't', 't', 'ses-a');
         INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at) VALUES ('t-open', 'c', 'b', 'which one?', 't');
         INSERT INTO nudges (key, task_id, context_id, target, kind, status, created_at, updated_at)
           VALUES ('t-open:m1:requester', 't-open', 'c', 'a', 'requester', 'pending', 't', 't');
         INSERT INTO events (ts, task_id, context_id, kind, agent) VALUES ('t', 't-open', 'c', 'task_created', 'a');",
    )
    .unwrap();
}

fn shape(conn: &Connection) -> BTreeMap<String, String> {
    let mut st = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL")
        .unwrap();
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .flatten()
        .map(|(name, sql)| (name, sql.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect()
}

fn text(conn: &Connection, sql: &str) -> String {
    conn.query_row(sql, [], |r| r.get::<_, Option<String>>(0))
        .unwrap()
        .unwrap_or_else(|| "NULL".into())
}

#[test]
fn a_v9_database_upgrades_and_keeps_its_task_question_nudge_and_event() {
    let (dir, path) = temp_db("rows");
    make_v9(&path);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    for table in V10_TABLES {
        assert!(table_exists(&conn, table), "{table}");
    }
    for (table, column) in V10_COLUMNS {
        assert!(has_column(&conn, table, column), "{table}.{column}");
    }
    assert_eq!(
        text(
            &conn,
            "SELECT state || '|' || from_session || '|' || artifacts FROM tasks WHERE id='t-open'"
        ),
        "input-required|ses-a|[{\"name\":\"kept\"}]"
    );
    assert_eq!(
        text(
            &conn,
            "SELECT question || '|' || state || '|' || mechanism FROM task_questions"
        ),
        "which one?|open|a2a",
        "a pending question survives, as an a2a question"
    );
    assert_eq!(
        text(
            &conn,
            "SELECT status || '|' || reminders FROM nudges WHERE key='t-open:m1:requester'"
        ),
        "pending|0",
        "a pending notification survives"
    );
    assert_eq!(
        text(&conn, "SELECT kind FROM events WHERE task_id='t-open'"),
        "task_created"
    );
    assert!(
        backup::backup_path(&path, 9).is_file(),
        "the v9 file is kept before it is changed"
    );
    assert_eq!(
        text(
            &conn,
            "SELECT CAST(COUNT(*) AS TEXT) FROM pragma_foreign_key_check"
        ),
        "0",
        "no dangling reference"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_a_v9_file_held_as_json_is_also_there_as_rows_after_the_upgrade() {
    let (dir, path) = temp_db("model");
    make_v9(&path);
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "UPDATE tasks SET directory = '/work/shop', artifacts = '[{\"artifactId\":\"a1\",\"name\":\"kept\",\"parts\":[{\"text\":\"body\"}]}]',
               history = '[{\"messageId\":\"m1\",\"role\":\"user\",\"from\":\"a\",\"parts\":[{\"text\":\"brief\"},{\"data\":{\"k\":1}}],\"extra\":\"kept\"},{\"role\":\"agent\",\"from\":\"b\",\"parts\":[{\"text\":\"no id\"}]}]',
               status_message = 'not json';
             UPDATE task_questions SET state = 'answered', answer = 'the first one', answered_by = 'a';
             UPDATE nudges SET status = 'delivered', delivered_at = 't';
             INSERT INTO sessions (agent, directory, session_id, created_at) VALUES ('b', '/work/shop', 'ses-b', 't');
             INSERT INTO events (ts, task_id, context_id, kind, agent, model, tokens_in, tokens_out, cost_usd, detail)
               VALUES ('t', 't-open', 'c', 'usage', 'b', 'm-1', 10, 2, 0.5, '{\"session\":\"ses-b\",\"cost_source\":\"opencode\"}');",
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    let one = |sql: &str| text(&conn, sql);
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM messages WHERE task_id = 't-open'"),
        "2",
        "every message, with or without an id"
    );
    assert_eq!(
        one("SELECT json_extract(metadata, '$.extra') FROM messages WHERE id = 'm1'"),
        "kept",
        "an unknown field is not dropped"
    );
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM message_parts WHERE message_id = 'm1'"),
        "2"
    );
    assert_eq!(
        one(
            "SELECT CAST(json_extract(content, '$.data.k') AS TEXT) FROM message_parts WHERE message_id = 'm1' AND kind = 'data'"
        ),
        "1"
    );
    assert_eq!(
        one("SELECT id FROM messages WHERE task_id = 't-open' AND sequence = 1"),
        "t-open:1"
    );
    assert_eq!(
        one("SELECT request_message_id FROM tasks WHERE id = 't-open'"),
        "m1"
    );
    assert_eq!(
        one("SELECT status_message_id FROM tasks WHERE id = 't-open'"),
        "NULL",
        "a status message that is not JSON is left alone, not fatal"
    );
    assert_eq!(
        one("SELECT name FROM workspaces WHERE directory = '/work/shop'"),
        "shop"
    );
    assert_eq!(
        one(
            "SELECT CAST(COUNT(*) AS TEXT) FROM sessions s JOIN workspaces w ON w.id = s.workspace_id"
        ),
        "1"
    );
    assert_eq!(
        one(
            "SELECT CAST(COUNT(*) AS TEXT) FROM contexts WHERE workspace_id IS NOT NULL AND owner_agent_id IS NOT NULL AND root_task_id = 't-open'"
        ),
        "1"
    );
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM agents WHERE id IS NULL"),
        "0"
    );
    assert_eq!(
        one(
            "SELECT a.name FROM task_subscriptions s JOIN agents a ON a.id = s.subscriber_agent_id"
        ),
        "a"
    );
    assert_eq!(
        one(
            "SELECT v.id || '|' || v.version || '|' || p.text FROM artifacts a JOIN artifact_versions v ON v.artifact_id = a.id JOIN artifact_parts p ON p.artifact_version_id = v.id WHERE a.name = 'kept'"
        ),
        "a1|1|body"
    );
    assert_eq!(
        one("SELECT description FROM decisions"),
        "the first one",
        "an answer given before the upgrade is a decision"
    );
    assert_eq!(
        one(
            "SELECT CAST(COUNT(*) AS TEXT) FROM nudges WHERE id IS NOT NULL AND target_agent_id IS NOT NULL"
        ),
        "1"
    );
    assert_eq!(one("SELECT status FROM delivery_attempts"), "delivered");
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE event_uuid IS NULL"),
        "0"
    );
    assert_eq!(
        one("SELECT CAST(actual_cost_microusd AS TEXT) || '|' || session_id FROM model_usage"),
        "500000|ses-b"
    );
    assert_eq!(
        one("SELECT history FROM tasks WHERE id = 't-open'")
            .matches("messageId")
            .count(),
        1,
        "the JSON columns are untouched"
    );
    let again = shape(&conn);
    upgrade_v9_to_v10(&conn).unwrap();
    assert_eq!(shape(&conn), again);
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM messages"),
        "2",
        "filling in again adds nothing"
    );
    assert_eq!(
        one("SELECT CAST(COUNT(*) AS TEXT) FROM artifact_versions"),
        "1"
    );
    assert_eq!(one("SELECT CAST(COUNT(*) AS TEXT) FROM decisions"), "1");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_upgraded_database_has_the_shape_of_a_fresh_one_and_the_upgrade_can_run_again() {
    let (dir, path) = temp_db("shape");
    make_v9(&path);
    let conn = open(&path).unwrap();
    let upgraded = shape(&conn);
    assert_eq!(upgraded, shape(&open(&dir.join("fresh.db")).unwrap()));
    upgrade_v9_to_v10(&conn).unwrap();
    assert_eq!(shape(&conn), upgraded);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_old_task_gets_its_execution_on_first_use_and_the_trigger_keeps_it_in_step() {
    let (dir, path) = temp_db("lazy");
    make_v9(&path);
    let conn = open(&path).unwrap();
    assert_eq!(
        text(
            &conn,
            "SELECT current_execution_id FROM tasks WHERE id='t-open'"
        ),
        "NULL"
    );
    let first = crate::hub::executions::ensure_current(&conn, "t-open").unwrap();
    assert_eq!(
        (first.attempt, first.state.as_str()),
        (1, "waiting_for_input")
    );
    for (task_state, execution_state) in [
        ("submitted", "queued"),
        ("working", "running"),
        ("failed", "failed"),
    ] {
        conn.execute(
            "UPDATE tasks SET state = ?, updated_at = 't2' WHERE id = 't-open'",
            [task_state],
        )
        .unwrap();
        assert_eq!(
            text(
                &conn,
                "SELECT state FROM task_executions WHERE task_id='t-open'"
            ),
            execution_state
        );
    }
    conn.execute("UPDATE tasks SET state = 'working' WHERE id = 't-open'", [])
        .unwrap();
    assert_eq!(
        text(
            &conn,
            "SELECT state FROM task_executions WHERE task_id='t-open'"
        ),
        "failed",
        "an ended attempt is never revived"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalid_rows_are_refused_and_new_rows_go_with_their_task() {
    let (dir, path) = temp_db("rules");
    make_v9(&path);
    let conn = open(&path).unwrap();
    crate::hub::executions::ensure_current(&conn, "t-open").unwrap();
    assert!(
        conn.execute("UPDATE task_executions SET state = 'maybe'", [])
            .is_err(),
        "unknown execution state"
    );
    assert!(conn.execute("INSERT INTO task_executions (id, task_id, attempt, agent, created_at) VALUES ('x', 'no-such-task', 1, 'b', 't')", []).is_err(), "an execution needs its task");
    assert!(conn.execute("INSERT INTO task_reports (id, task_id, agent, outcome, summary, payload, created_at) VALUES ('r', 't-open', 'b', 'failed', 's', 'not json', 't')", []).is_err(), "a report payload must be JSON");
    assert!(conn.execute("INSERT INTO agent_capabilities (agent, capability, status, updated_at) VALUES ('b', 'x', 'guessed', 't')", []).is_err(), "unknown capability status");
    conn.execute("INSERT INTO instructions (id, context_id, task_id, scope, content, created_by, created_at, updated_at) VALUES ('i', 'c', 't-open', 'task', 'x', 'a', 't', 't')", []).unwrap();
    conn.execute_batch("DELETE FROM nudges; DELETE FROM tasks WHERE id = 't-open'")
        .unwrap();
    for table in ["task_executions", "instructions", "task_questions"] {
        assert_eq!(
            text(
                &conn,
                &format!("SELECT CAST(COUNT(*) AS TEXT) FROM {table}")
            ),
            "0",
            "{table}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
