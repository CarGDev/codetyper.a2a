use super::*;
use crate::hub::db::open;

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-store-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('o','{}','t','t'), ('w','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('t1','c','o','w','working','t','t');
         INSERT INTO tasks (id, context_id, parent_task_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('t2','c','t1','w','o','submitted','t','t');",
    )
    .unwrap();
    conn
}

#[test]
fn a_transaction_commits_everything_or_nothing() {
    let conn = db("tx");
    let failed: Result<(), String> = transaction(&conn, || {
        conn.execute("UPDATE tasks SET state = 'failed' WHERE id = 't1'", [])
            .map_err(|e| e.to_string())?;
        events::record(
            &conn,
            Some("t1"),
            Some("c"),
            "state_change",
            Some("w"),
            Some("failed"),
        );
        Err("the last step failed".into())
    });
    assert_eq!(failed.unwrap_err(), "the last step failed");
    assert_eq!(
        tasks::find(&conn, "t1").unwrap().state,
        "working",
        "the state change is undone"
    );
    let events: i64 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(events, 0, "and so is the event that described it");
    transaction(&conn, || {
        conn.execute("UPDATE tasks SET state = 'failed' WHERE id = 't1'", [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(tasks::find(&conn, "t1").unwrap().state, "failed");
}

#[test]
fn a_busy_database_is_waited_for_a_bounded_time_and_then_reported() {
    let dir = std::env::temp_dir().join(format!("a2a-store-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let first = open(&dir.join("t.db")).unwrap();
    let second = open(&dir.join("t.db")).unwrap();
    second.busy_timeout(Duration::from_millis(20)).unwrap();
    first.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let refused = transaction(&second, || Ok(()));
    assert!(
        refused.is_err(),
        "another writer holds the lock: reported, not waited for for ever"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    first.execute_batch("COMMIT").unwrap();
    assert!(
        transaction(&second, || Ok(())).is_ok(),
        "and it works again once the lock is free"
    );
}

#[test]
fn an_append_is_refused_when_the_task_changed_since_it_was_read() {
    let conn = db("conflict");
    let read = tasks::find(&conn, "t1").unwrap();
    let message =
        serde_json::json!({ "messageId": "m1", "from": "w", "parts": [{ "text": "first" }] });
    tasks::append(
        &conn,
        &read,
        &message,
        &tasks::Change {
            state: Some("completed"),
            ..Default::default()
        },
    )
    .unwrap();
    let late = tasks::append(
        &conn,
        &read,
        &message,
        &tasks::Change {
            state: Some("failed"),
            ..Default::default()
        },
    );
    assert_eq!(
        late,
        Err(StoreError::Conflict {
            what: "task t1".into(),
            expected: read.version
        })
    );
    let now = tasks::find(&conn, "t1").unwrap();
    assert_eq!(
        (now.state.as_str(), now.version),
        ("completed", read.version + 1),
        "the stale writer changed nothing"
    );
    assert_eq!(
        tasks::find(&conn, "nope").err(),
        Some(StoreError::NotFound("task nope".into()))
    );
}

#[test]
fn an_event_that_must_exist_once_exists_once_and_a_trace_reads_as_a_chain() {
    let conn = db("events");
    assert!(events::record_once(
        &conn,
        "result:r1",
        "t1",
        "c",
        "task_result",
        "w",
        Some("completed")
    ));
    assert!(
        !events::record_once(
            &conn,
            "result:r1",
            "t1",
            "c",
            "task_result",
            "w",
            Some("completed")
        ),
        "a retry writes nothing"
    );
    events::record(
        &conn,
        Some("t1"),
        Some("c"),
        "state_change",
        Some("w"),
        Some("completed"),
    );
    let trace = events::workflow_trace(&conn, "t1").unwrap();
    let chain = trace["events"].as_array().unwrap();
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[1]["causedBy"], chain[0]["id"]);
    assert_eq!(
        trace["usage"]["estimatedCostMicroUsd"],
        serde_json::Value::Null,
        "no reported cost is unknown, not zero"
    );
}

#[test]
fn a_context_reads_as_a_tree_of_its_tasks() {
    let conn = db("tree");
    let tree = tasks::context_tree(&conn, "c").unwrap();
    assert_eq!(tree.len(), 1, "one root");
    assert_eq!(
        (tree[0]["id"].clone(), tree[0]["children"][0]["id"].clone()),
        (serde_json::json!("t1"), serde_json::json!("t2"))
    );
    assert_eq!(tasks::children(&conn, "t1").unwrap()[0]["id"], "t2");
}

/// SQL statements written directly in a file, by the calls that run them.
fn statements(path: &std::path::Path) -> usize {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    [
        ".execute(",
        ".execute_batch(",
        ".query_row(",
        ".prepare(",
        ".query_map(",
    ]
    .iter()
    .map(|call| text.matches(call).count())
    .sum()
}

fn sources(dir: &str) -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let mut found: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            name.ends_with(".rs") && !name.ends_with("tests.rs") && !name.contains("test_support")
        })
        .collect();
    found.sort();
    found
}

/// The transports and the domain layer hold no SQL of their own: they go through the persistence API.
#[test]
fn transports_and_domain_code_hold_no_sql() {
    let clean = [
        "src/hub/server_exec.rs",
        "src/hub/server_ask.rs",
        "src/hub/server_recover.rs",
        "src/hub/server_artifacts.rs",
        "src/hub/server_views.rs",
        "src/hub/server_wait.rs",
        "src/hub/server_catalog.rs",
        "src/hub/server_catalog_model.rs",
        "src/hub/server_catalog_orchestration.rs",
        "src/domain/mod.rs",
        "src/domain/commands.rs",
        "src/domain/queries.rs",
        "src/domain/verification.rs",
    ];
    for file in clean {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        assert_eq!(
            statements(&path),
            0,
            "{file} runs SQL itself; add what it needs to a repository in src/store"
        );
    }
}

/// The handlers and dispatcher stages that predate the persistence API still run SQL directly. This is the count
/// when the API was introduced; it may only go down. Lower the number when you move a statement into `store`.
#[test]
fn direct_sql_does_not_spread() {
    const LEGACY_HUB_HANDLERS: usize = 26;
    const LEGACY_DISPATCHER: usize = 64;
    let hub: usize = sources("src/hub")
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("server"))
        })
        .map(|p| statements(p))
        .sum();
    let dispatcher: usize = sources("src/dispatcher")
        .iter()
        .map(|p| statements(p))
        .sum();
    assert!(
        hub <= LEGACY_HUB_HANDLERS,
        "hub handlers run {hub} statements directly (limit {LEGACY_HUB_HANDLERS}): use src/store"
    );
    assert!(
        dispatcher <= LEGACY_DISPATCHER,
        "the dispatcher runs {dispatcher} statements directly (limit {LEGACY_DISPATCHER}): use src/store"
    );
}
