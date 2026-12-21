//! The normalized model next to the JSON columns: whatever a writer puts in a task's history, artifacts, reports,
//! nudges or events is also there as rows, complete, and nothing a reader gets back differs from what was written.
use super::server_orchestration_tests::{call, count, hub, send, try_call};
use super::*;

fn text(hub: &Hub, sql: &str) -> String {
    hub.conn
        .query_row(sql, [], |r| r.get::<_, Option<String>>(0))
        .unwrap()
        .unwrap_or_else(|| "NULL".into())
}

#[test]
fn every_message_of_every_writer_is_a_row_and_reads_back_as_it_was_written() {
    let hub = hub("messages");
    let id = send(&hub, "build", "the brief");
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "working", "text": "started",
        "parts": [{"data": {"progress": 0.5, "nested": {"kept": true}}}, {"url": "file:///x.png", "filename": "x.png", "mediaType": "image/png"}]}),
    );
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "one more thing"}),
    );
    // a writer that knows nothing about the model: the dispatcher appends to the JSON column directly
    let direct = json!({"messageId": "sys-1", "role": "agent", "from": "dispatcher", "dispatcherReason": "lease-sweep", "parts": [{"text": "lease expired"}], "timestamp": "2026-01-01T00:00:00.000Z"});
    let mut history = parse(&hub.row(&id).unwrap().history);
    history.as_array_mut().unwrap().push(direct);
    hub.conn
        .execute(
            "UPDATE tasks SET history = ? WHERE id = ?",
            params![history.to_string(), id],
        )
        .unwrap();
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM messages"), 4);
    assert_eq!(
        text(
            &hub,
            "SELECT kind || '|' || sender_name FROM messages WHERE id = 'sys-1'"
        ),
        "system|dispatcher"
    );
    let stored = hub.row(&id).unwrap();
    let from_json = parse(&stored.history);
    let from_rows = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "history", "limit": 50}),
    );
    for (written, read) in from_json
        .as_array()
        .unwrap()
        .iter()
        .zip(from_rows["items"].as_array().unwrap())
    {
        for key in ["messageId", "role", "from", "parts", "taskId"] {
            assert_eq!(written[key], read[key], "{key}");
        }
    }
    assert_eq!(
        from_rows["items"][3]["dispatcherReason"], "lease-sweep",
        "a field without a column of its own is kept"
    );
    let one = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "message", "messageId": "sys-1"}),
    );
    assert_eq!(one["parts"][0]["text"], "lease expired");
    assert!(
        try_call(
            &hub,
            "get_task",
            json!({"id": id, "view": "message", "messageId": "nope"})
        )
        .is_err()
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM tasks t JOIN messages m ON m.id = t.request_message_id AND m.sequence = 0 JOIN messages l ON l.id = t.status_message_id"
        ),
        1,
        "the task points at its first and its latest message"
    );
}

#[test]
fn a_task_brings_its_workspace_context_owner_subscription_and_sessions() {
    let hub = hub("workspace");
    let id = call(&hub, "send_message", json!({"from": "orchestrator", "to": "build", "text": "x", "contextId": "ctx-w",
        "directory": "/projects/shop", "sessionId": "ses-orch", "idempotencyKey": "k-1", "deadlineAt": "2099-01-01T00:00:00.000Z"}))["id"].as_str().unwrap().to_string();
    assert_eq!(
        text(&hub, "SELECT name || '|' || directory FROM workspaces"),
        "shop|/projects/shop"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM contexts c JOIN workspaces w ON w.id = c.workspace_id JOIN agents a ON a.id = c.owner_agent_id WHERE c.id = 'ctx-w' AND a.name = 'orchestrator' AND c.root_task_id IS NOT NULL"
        ),
        1
    );
    assert_eq!(
        text(
            &hub,
            "SELECT event_kind || '|' || preferred_session_id FROM task_subscriptions"
        ),
        "lifecycle|ses-orch",
        "the requester subscribes to its task"
    );
    assert_eq!(
        text(
            &hub,
            "SELECT role || '|' || session_id FROM context_sessions"
        ),
        "requester|ses-orch"
    );
    crate::hub::executions::bind_session(&hub.conn, &id, "ses-worker", Some("opencode")).unwrap();
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM context_sessions WHERE role = 'assignee' AND session_id = 'ses-worker'"
        ),
        1
    );
    let again = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "x", "idempotencyKey": "k-1"}),
    );
    assert_eq!(
        (again["id"].clone(), again["duplicate"].clone()),
        (json!(id), json!(true)),
        "the same request twice is one task"
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM tasks"), 1);
    assert_eq!(
        text(&hub, "SELECT title || '|' || deadline_at FROM tasks"),
        "x|2099-01-01T00:00:00.000Z"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM task_executions WHERE lease_token IS NOT NULL"
        ),
        1,
        "each attempt has its own token"
    );
}

#[test]
fn a_report_an_artifact_a_decision_and_a_summary_are_rows_a_later_session_can_read() {
    let hub = hub("records");
    let id = send(&hub, "build", "x");
    call(
        &hub,
        "publish_artifact",
        json!({"agent": "build", "name": "notes", "text": "first draft"}),
    );
    let second = call(
        &hub,
        "publish_artifact",
        json!({"agent": "build", "name": "notes", "text": "second draft", "changeSummary": "rewrote the intro"}),
    );
    assert_eq!(second["version"], 2);
    assert_eq!(
        call(
            &hub,
            "get_artifact",
            json!({"taskId": id, "name": "notes", "version": 1})
        )["parts"][0]["text"],
        "first draft"
    );
    let current = call(&hub, "get_artifact", json!({"taskId": id, "name": "notes"}));
    assert_eq!(
        (
            current["parts"][0]["text"].clone(),
            current["version"]["changeSummary"].clone()
        ),
        (json!("second draft"), json!("rewrote the intro"))
    );
    assert_eq!(
        call(&hub, "get_artifact", json!({"taskId": id}))["artifacts"][0]["versions"],
        2
    );
    assert!(
        try_call(
            &hub,
            "publish_artifact",
            json!({"agent": "mentor", "taskId": id, "name": "x", "text": "y"})
        )
        .unwrap_err()
        .contains("only the assignee")
    );
    let asked = call(
        &hub,
        "ask_question",
        json!({"agent": "build", "question": "Staging or production?"}),
    );
    call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": asked["questionId"], "answer": "staging"}),
    );
    call(
        &hub,
        "create_checkpoint",
        json!({"agent": "build", "summary": "half done; the parser is left"}),
    );
    call(
        &hub,
        "create_checkpoint",
        json!({"agent": "build", "summary": "parser done; tests left"}),
    );
    let me = call(&hub, "get_current_task", json!({"agent": "build"}));
    assert_eq!(
        me["current"]["decisions"][0]["decision"], "staging",
        "an answer is a recorded decision of the context"
    );
    assert_eq!(
        (
            me["current"]["checkpoint"]["summary"].clone(),
            me["current"]["checkpoint"]["sequence"].clone()
        ),
        (json!("parser done; tests left"), json!(2))
    );
    assert_eq!(me["current"]["artifacts"][0]["name"], "notes");
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM task_questions WHERE question_message_id IS NOT NULL AND answer_message_id IS NOT NULL"
        ),
        1
    );
    call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "failed", "summary": "tests red",
        "files": [{"path": "src/a.rs", "operation": "modified", "lineStart": 3}], "evidence": [{"type": "test", "description": "2 failed", "passed": false}],
        "blockers": [{"code": "VALIDATION_FAILED", "description": "red", "recoverable": false}], "sideEffects": {"occurred": true}}),
    );
    assert_eq!(
        text(
            &hub,
            "SELECT path || '|' || change_type FROM task_report_files"
        ),
        "src/a.rs|modified"
    );
    assert_eq!(
        text(
            &hub,
            "SELECT kind || '|' || passed || '|' || verified FROM task_report_evidence"
        ),
        "test|0|0",
        "evidence stays unverified"
    );
    assert_eq!(
        text(&hub, "SELECT code FROM task_report_blockers"),
        "VALIDATION_FAILED"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM artifacts WHERE name = 'task-result'"
        ),
        1,
        "the result itself is a versioned artifact"
    );
}

#[test]
fn events_carry_an_identity_and_a_cause_and_tool_calls_are_recorded_without_their_text() {
    let hub = hub("events");
    let id = send(&hub, "build", "the secret brief text");
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "completed", "text": "done with password=hunter2"}),
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE event_uuid IS NULL OR recorded_at IS NULL OR correlation_id IS NULL"
        ),
        0
    );
    assert_eq!(
        count(&hub, "SELECT COUNT(DISTINCT event_uuid) FROM events"),
        count(&hub, "SELECT COUNT(*) FROM events")
    );
    let chain: (i64, i64) = hub.conn.query_row(
        "SELECT e.causation_event_id, (SELECT id FROM events WHERE kind = 'task_created') FROM events e WHERE e.kind = 'state_change'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(
        chain.0, chain.1,
        "an event names the event of the same task that came before it"
    );
    let tools: Vec<(String, String, String)> = hub
        .conn
        .prepare(
            "SELECT tool_name, state, arguments FROM tool_executions ORDER BY started_at, rowid",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(
        tools.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
        ["send_message", "update_task"]
    );
    let recorded = format!("{tools:?}");
    assert!(
        !recorded.contains("secret brief") && !recorded.contains("hunter2"),
        "{recorded}"
    );
    assert!(
        try_call(
            &hub,
            "update_task",
            json!({"id": id, "agent": "build", "state": "working"})
        )
        .is_err()
    );
    assert_eq!(
        text(
            &hub,
            "SELECT state FROM tool_executions ORDER BY started_at DESC, rowid DESC LIMIT 1"
        ),
        "failed",
        "a refused call is on the record too"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM tool_executions WHERE execution_id IS NOT NULL AND duration_ms >= 0"
        ),
        3
    );
}
