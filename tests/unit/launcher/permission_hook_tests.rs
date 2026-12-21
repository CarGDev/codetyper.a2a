use super::*;

fn db_with_task(name: &str) -> (std::path::PathBuf, Connection) {
    let dir = std::env::temp_dir().join(format!("a2a-permhook-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("hub.db");
    let conn = db::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('build','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('task-1','c','orchestrator','build','working','t','t');",
    )
    .unwrap();
    (path, conn)
}

fn request(session: &str) -> String {
    serde_json::json!({ "session_id": session, "hook_event_name": "PermissionRequest", "tool_name": "Bash",
        "tool_input": { "command": "curl -H 'Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz0123456789' https://x" } })
    .to_string()
}

#[test]
fn a_permission_request_of_a_working_session_becomes_one_question_for_a_person() {
    let (path, conn) = db_with_task("known");
    executions::bind_session(&conn, "task-1", "ses-claude", Some("claude")).unwrap();
    let id = handle(&request("ses-claude"), &path).expect("recorded");
    assert_eq!(
        handle(&request("ses-claude"), &path),
        Some(id),
        "the same request again is the same question"
    );
    let (mechanism, authority, context, state): (String, String, String, String) = conn
        .query_row("SELECT q.mechanism, q.authority, q.context, t.state FROM task_questions q JOIN tasks t ON t.id = q.task_id", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap();
    assert_eq!(
        (mechanism.as_str(), authority.as_str(), state.as_str()),
        ("permission", "human", "input-required")
    );
    assert!(
        context.contains("curl") && !context.contains("ghp_abc"),
        "the call is shown, a credential in it is not: {context}"
    );
}

#[test]
fn a_headless_task_conversation_is_found_and_an_unknown_session_records_nothing() {
    let (path, conn) = db_with_task("headless");
    let conversation = crate::dispatcher::claude_conversation_ids("build", "task-1").remove(0);
    assert!(
        handle(&request(&conversation), &path).is_some(),
        "the task's own headless conversation"
    );
    let (other, conn2) = db_with_task("unknown");
    assert_eq!(
        handle(&request("the-orchestrators-own-session"), &other),
        None
    );
    assert_eq!(handle("not json", &other), None);
    let questions: i64 = conn2
        .query_row("SELECT COUNT(*) FROM task_questions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(questions, 0);
    drop(conn);
}
