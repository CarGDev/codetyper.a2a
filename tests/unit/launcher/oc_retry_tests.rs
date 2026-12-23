use crate::hub::db;

fn temp_db_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "a2a-oc-retry-{}-{:?}.db",
        std::process::id(),
        std::thread::current().id()
    ))
}

fn seeded() -> (rusqlite::Connection, String) {
    let path = temp_db_path();
    let _ = std::fs::remove_file(&path);
    let d = db::open(&path).expect("open db");
    let ts = "2026-01-01T00:00:00.000Z";

    // Create agents
    for a in ["orchestrator", "worker"] {
        d.execute(
            "INSERT INTO agents (name, card, created_at, updated_at) VALUES (?, '{}', ?, ?)",
            [a, ts, ts],
        )
        .expect("insert agent");
    }

    // Create context
    d.execute(
        "INSERT INTO contexts (id, state, created_at, updated_at) VALUES ('ctx1', 'working', ?, ?)",
        [ts, ts],
    )
    .expect("insert context");

    (d, ts.to_string())
}

#[test]
fn retry_exact_id_submitted_state() {
    let (d, ts) = seeded();
    let task_id = "exact-task-abc123defgh";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
        [task_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(task_id))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "submitted");
    assert_eq!(tasks[0].from_agent, "orchestrator");
}

#[test]
fn retry_prefix_8chars_working_state() {
    let (d, ts) = seeded();
    let full_id = "prefix-xyzworking-full";
    let prefix = "prefix-x"; // 8 chars

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'working', '[]', ?, ?)",
        [full_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(prefix))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, full_id);
    assert_eq!(tasks[0].state, "working");
}

#[test]
fn retry_input_required_state() {
    let (d, ts) = seeded();
    let task_id = "input-req-task-12345678";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'input-required', '[]', ?, ?)",
        [task_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(task_id))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "input-required");
}

#[test]
fn retry_auth_required_state() {
    let (d, ts) = seeded();
    let task_id = "auth-req-task-123456789";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'auth-required', '[]', ?, ?)",
        [task_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(task_id))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, "auth-required");
}

#[test]
fn retry_no_match_against_completed_task() {
    let (d, ts) = seeded();
    let completed_id = "completed-task-12345678";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at, completed_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'completed', '[]', ?, ?, ?)",
        [completed_id, &ts, &ts, &ts],
    )
    .expect("insert task");

    // Query with OPEN_STATES should not match completed tasks
    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(completed_id))
    .collect();

    assert_eq!(tasks.len(), 0);
}

#[test]
fn retry_no_match_against_canceled_task() {
    let (d, ts) = seeded();
    let canceled_id = "canceled-task-123456789";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at, completed_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'canceled', '[]', ?, ?, ?)",
        [canceled_id, &ts, &ts, &ts],
    )
    .expect("insert task");

    // Query with OPEN_STATES should not match canceled tasks
    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(canceled_id))
    .collect();

    assert_eq!(tasks.len(), 0);
}

#[test]
fn retry_prefix_ambiguous_multiple_matches() {
    let (d, ts) = seeded();

    // Insert 3 tasks with same prefix
    for i in 1..=3 {
        let id = format!("same-prefix-task{}", i);
        d.execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
             VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
            [&id, &ts, &ts],
        )
        .expect("insert task");
    }

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with("same-prefix"))
    .collect();

    assert_eq!(tasks.len(), 3);
}

#[test]
fn retry_exact_id_single_match() {
    let (d, ts) = seeded();
    let exact_id = "unique-exact-id-only-one";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
        [exact_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .filter(|t| t.id.starts_with(exact_id))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, exact_id);
    assert_eq!(tasks[0].to_agent, "worker");
    assert_eq!(tasks[0].context_id, "ctx1");
}

#[test]
fn retry_task_has_from_agent_set() {
    let (d, ts) = seeded();
    let task_id = "has-agent-task-123456789";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
        [task_id, &ts, &ts],
    )
    .expect("insert task");

    let task = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query tasks")
    .into_iter()
    .find(|t| t.id == task_id)
    .expect("find task");

    assert_eq!(task.from_agent, "orchestrator");
}

#[test]
fn retry_query_uses_state_filter() {
    let (d, ts) = seeded();

    // Insert tasks in different states
    let submitted_id = "submitted-task-12345678";
    let completed_id = "completed-task-12345678";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
        [submitted_id, &ts, &ts],
    )
    .expect("insert submitted");

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at, completed_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'completed', '[]', ?, ?, ?)",
        [completed_id, &ts, &ts, &ts],
    )
    .expect("insert completed");

    // Query with OPEN_STATES filter should only return submitted
    let open_tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query")
    .into_iter()
    .collect();

    assert_eq!(open_tasks.len(), 1);
    assert_eq!(open_tasks[0].state, "submitted");
}

#[test]
fn retry_prefix_8_char_boundary() {
    let (d, ts) = seeded();
    let full_id = "12345678901234567890"; // Long ID
    let prefix_8 = "12345678"; // Exactly 8 chars

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) 
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', ?, ?)",
        [full_id, &ts, &ts],
    )
    .expect("insert task");

    let tasks: Vec<_> = db::tasks(
        &d,
        "WHERE state IN ('submitted','working','input-required','auth-required')",
        &[],
    )
    .expect("query")
    .into_iter()
    .filter(|t| t.id.starts_with(prefix_8))
    .collect();

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, full_id);
}
