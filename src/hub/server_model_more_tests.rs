//! More of the normalized model: deliveries, usage, standing requirements, optional dependencies, waits and agent
//! versions. See `server_model_tests` for the principle: whatever a writer puts in a task's history, artifacts, reports,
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
fn a_delivery_and_its_acknowledgment_leave_an_attempt_and_a_receipt_and_usage_is_a_row() {
    let hub = hub("delivery");
    let id = send(&hub, "build", "x");
    hub.conn.execute("INSERT INTO nudges (key, task_id, context_id, target, kind, status, attempts, created_at, updated_at) VALUES ('k', ?, 'ctx', 'orchestrator', 'requester', 'claimed', 1, 't1', 't1')", [&id]).unwrap();
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM nudges WHERE id IS NOT NULL AND target_agent_id IS NOT NULL AND subscription_id IS NOT NULL AND message_id IS NOT NULL"
        ),
        1
    );
    hub.conn.execute("UPDATE nudges SET status = 'pending', last_error = 'busy', updated_at = 't2' WHERE key = 'k'", []).unwrap();
    hub.conn
        .execute(
            "UPDATE nudges SET status = 'claimed', updated_at = 't3' WHERE key = 'k'",
            [],
        )
        .unwrap();
    hub.conn.execute("UPDATE nudges SET status = 'delivered', delivered_at = 't4', updated_at = 't4' WHERE key = 'k'", []).unwrap();
    let attempts: Vec<(i64, String)> = hub
        .conn
        .prepare("SELECT attempt, status FROM delivery_attempts ORDER BY attempt")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(
        attempts,
        [(1, "released".to_string()), (2, "delivered".to_string())]
    );
    assert_eq!(
        count(&hub, "SELECT COUNT(*) FROM message_receipts"),
        0,
        "delivered is not received"
    );
    crate::hub::recover_ops::acknowledge(
        &hub.conn,
        &id,
        crate::hub::recover_ops::Seen::Read,
        Some("accepted"),
    )
    .unwrap();
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM message_receipts WHERE acknowledged_at IS NOT NULL AND processed_at IS NOT NULL"
        ),
        1
    );
    db::record_usage(
        &hub.conn,
        &id,
        "ctx",
        "build",
        100,
        20,
        Some(0.25),
        Some("m-1"),
        r#"{"session":"ses-1","cost_source":"estimate"}"#,
    );
    db::record_usage(
        &hub.conn,
        &id,
        "ctx",
        "build",
        10,
        2,
        Some(0.5),
        Some("m-1"),
        r#"{"session":"ses-1","cost_source":"opencode"}"#,
    );
    let usage: Vec<(Option<i64>, Option<i64>)> = hub
        .conn
        .prepare(
            "SELECT estimated_cost_microusd, actual_cost_microusd FROM model_usage ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(
        usage,
        [(Some(250_000), None), (None, Some(500_000))],
        "an estimate is never stored as a billed cost"
    );
}

#[test]
fn standing_requirements_apply_by_scope_and_an_optional_dependency_does_not_have_to_succeed() {
    let hub = hub("scopes");
    for (scope, extra, text) in [
        ("workspace", json!({"directory": "/p"}), "W: run the linter"),
        ("agent", json!({"to": "build"}), "A: small commits"),
        (
            "context",
            json!({"contextId": "ctx"}),
            "C: American English",
        ),
    ] {
        let mut v =
            json!({"from": "orchestrator", "requirement": true, "scope": scope, "text": text});
        for (k, value) in extra.as_object().unwrap() {
            v[k] = value.clone();
        }
        call(&hub, "send_message", v);
    }
    let id = call(&hub, "send_message", json!({"from": "orchestrator", "to": "build", "text": "x", "contextId": "ctx", "directory": "/p"}))["id"].as_str().unwrap().to_string();
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "T: no new files", "requirement": true}),
    );
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "requirement": true, "scope": "context", "contextId": "ctx", "text": "C: expired", "expiresAt": "2000-01-01T00:00:00.000Z"}),
    );
    let view = call(&hub, "get_task", json!({"id": id, "view": "requirements"}));
    let applied: Vec<&str> = view["added"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["text"].as_str())
        .collect();
    assert_eq!(
        applied,
        [
            "W: run the linter",
            "C: American English",
            "A: small commits",
            "T: no new files"
        ],
        "widest first, the task's own last"
    );
    assert_eq!(
        view["superseded"][0]["text"], "C: expired",
        "an expired requirement is kept and no longer applies"
    );
    let elsewhere = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "mentor", "text": "y", "directory": "/other"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        call(
            &hub,
            "get_task",
            json!({"id": elsewhere, "view": "requirements"})
        )["added"],
        json!([]),
        "another folder, agent and context: none of them apply"
    );
    assert!(
        try_call(
            &hub,
            "send_message",
            json!({"from": "orchestrator", "requirement": true, "scope": "workspace", "text": "x"})
        )
        .unwrap_err()
        .contains("needs 'directory'")
    );
    // an optional dependency that fails does not stop the task; a required one that is not done still does
    let optional = send(&hub, "mentor", "nice to have");
    let waiting = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "after", "contextId": "ctx", "optionalBlockedBy": [optional]}),
    );
    assert_eq!(waiting["dependencyState"], "waiting");
    call(
        &hub,
        "update_task",
        json!({"id": optional, "agent": "mentor", "state": "failed", "text": "could not"}),
    );
    let ready: i64 = hub
        .conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM tasks WHERE id = ? AND {}",
                server_deps::READY_SQL
            ),
            [waiting["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        ready, 1,
        "released once the optional dependency has ended, even failed"
    );
    assert_eq!(
        text(&hub, "SELECT dependency_type FROM task_deps"),
        "optional"
    );
}

#[test]
fn bounded_waits_return_what_happened_or_that_nothing_did_and_agents_have_versions() {
    let hub = hub("waits");
    let id = send(&hub, "build", "x");
    let asked = call(
        &hub,
        "ask_question",
        json!({"agent": "build", "question": "A or B?"}),
    );
    let waited = call(
        &hub,
        "wait_for_answer",
        json!({"questionId": asked["questionId"], "timeoutSecs": 0}),
    );
    assert_eq!(
        (waited["timedOut"].clone(), waited["state"].clone()),
        (json!(true), json!("open")),
        "a timeout is an answer, not an error"
    );
    let tasks = call(
        &hub,
        "wait_for_tasks",
        json!({"agent": "orchestrator", "taskIds": [id], "timeoutSecs": 0}),
    );
    assert_eq!(
        tasks["ready"][0]["state"], "input-required",
        "a task that asks needs its requester now"
    );
    call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": asked["questionId"], "answer": "A"}),
    );
    assert_eq!(
        call(
            &hub,
            "wait_for_answer",
            json!({"questionId": asked["questionId"]})
        )["answer"],
        "A"
    );
    let running = call(
        &hub,
        "wait_for_tasks",
        json!({"agent": "orchestrator", "contextId": "ctx", "timeoutSecs": 0}),
    );
    assert_eq!(
        (
            running["timedOut"].clone(),
            running["pending"][0]["id"].clone()
        ),
        (json!(true), json!(id))
    );
    assert!(
        try_call(
            &hub,
            "wait_for_tasks",
            json!({"agent": "build", "taskIds": [id]})
        )
        .unwrap_err()
        .contains("was not sent by")
    );
    call(
        &hub,
        "register_agent",
        json!({"name": "build", "description": "builder", "skills": ["rust", "sqlite"]}),
    );
    call(
        &hub,
        "register_agent",
        json!({"name": "build", "description": "builder", "skills": ["rust", "sqlite"]}),
    );
    call(
        &hub,
        "register_agent",
        json!({"name": "build", "description": "builder v2", "skills": ["rust"]}),
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM agent_versions v JOIN agents a ON a.id = v.agent_id WHERE a.name = 'build'"
        ),
        2,
        "a new version only when the configuration changed"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM agents a JOIN agent_versions v ON v.id = a.current_version_id WHERE a.name = 'build' AND v.version = 2"
        ),
        1
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM agent_skills"), 3);
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM skills"), 2);
}
