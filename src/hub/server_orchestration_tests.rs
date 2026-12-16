//! The operational guarantees of the orchestration tools: an agent never has to remember who it works for, a
//! result or a question always reaches the requester, nothing that matters is cut from a read, and a requirement
//! added later is as durable as the brief.
use super::*;

pub(super) fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-orch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

pub(super) fn try_call(hub: &Hub, tool: &str, v: Value) -> Result<Value, String> {
    hub.call(tool, v.as_object().unwrap()).expect("tool exists")
}

pub(super) fn call(hub: &Hub, tool: &str, v: Value) -> Value {
    try_call(hub, tool, v.clone()).unwrap_or_else(|e| panic!("{tool} {v}: {e}"))
}

pub(super) fn send(hub: &Hub, to: &str, text: &str) -> String {
    call(
        hub,
        "send_message",
        json!({"from": "orchestrator", "to": to, "text": text, "contextId": "ctx"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

pub(super) fn count(hub: &Hub, sql: &str) -> i64 {
    hub.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn done(hub: &Hub, agent: &str) -> Value {
    call(
        hub,
        "report_task_result",
        json!({"agent": agent, "outcome": "completed", "summary": "done", "sideEffects": {"occurred": false}}),
    )
}

#[test]
fn a_worker_that_forgot_everything_recovers_its_task_and_its_result_reaches_the_requester() {
    let hub = hub("forgot");
    let id = send(&hub, "build", "add the health endpoint");
    // the worker knows only its own name
    let me = call(&hub, "get_current_task", json!({"agent": "build"}));
    assert_eq!(me["current"]["task"]["id"], json!(id));
    assert_eq!(me["current"]["requester"], "orchestrator");
    assert_eq!(
        me["current"]["task"]["objective"],
        "add the health endpoint"
    );
    assert_eq!(me["current"]["execution"]["attempt"], 1);
    let ack = done(&hub, "build");
    assert_eq!(
        (
            ack["id"].clone(),
            ack["state"].clone(),
            ack["routedTo"].clone()
        ),
        (json!(id), json!("completed"), json!("orchestrator"))
    );
    let inbox = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester", "peek": true}),
    );
    assert_eq!(inbox["count"], 1);
    assert_eq!(inbox["tasks"][0]["id"], json!(id));
    assert!(
        inbox["tasks"][0]["eventId"]
            .as_str()
            .unwrap()
            .starts_with(&id)
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM task_executions WHERE state = 'completed'"
        ),
        1
    );
}

#[test]
fn reporting_the_same_completion_twice_is_one_completion() {
    let hub = hub("twice");
    let id = send(&hub, "build", "x");
    done(&hub, "build");
    let again = call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "taskId": id, "outcome": "completed", "summary": "done"}),
    );
    assert_eq!(again["duplicate"], true);
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM task_reports"), 1);
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE kind = 'task_result'"
        ),
        1
    );
    let other = try_call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "taskId": id, "outcome": "failed", "summary": "no",
        "blockers": [{"code": "VALIDATION_FAILED", "description": "d"}]}),
    );
    assert!(
        other.unwrap_err().contains("terminal"),
        "a finished task cannot be turned into a failure"
    );
}

#[test]
fn a_failure_reaches_the_requester_with_its_code_and_the_actions_it_may_take() {
    let hub = hub("failure");
    let id = send(&hub, "build", "x");
    call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "failed", "summary": "tests fail",
        "blockers": [{"code": "VALIDATION_FAILED", "description": "3 tests red"}], "sideEffects": {"occurred": true, "description": "edited src/a.rs"}}),
    );
    let view = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "summary", "agent": "orchestrator"}),
    );
    assert_eq!(view["task"]["state"], "failed");
    assert_eq!(view["routing"]["callerRole"], "requester");
    assert_eq!(view["result"]["failureCode"], "VALIDATION_FAILED");
    assert_eq!(view["result"]["blockers"][0]["description"], "3 tests red");
    let tools: Vec<&str> = view["availableActions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["tool"].as_str())
        .collect();
    assert_eq!(tools, ["retry_task", "reassign_task"]);
    assert!(
        view["availableActions"][0]["note"]
            .as_str()
            .unwrap()
            .contains("inspected=true"),
        "side effects were reported"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM tasks WHERE requester_seen_at IS NOT NULL"
        ),
        1,
        "reading its own task is receiving the notification"
    );
}

#[test]
fn several_open_tasks_are_never_guessed_between() {
    let hub = hub("several");
    let (first, second) = (send(&hub, "build", "one"), send(&hub, "build", "two"));
    let me = call(&hub, "get_current_task", json!({"agent": "build"}));
    assert_eq!(me["selectionRequired"], true);
    assert_eq!(me["tasks"].as_array().unwrap().len(), 2);
    let err = try_call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "completed", "summary": "x"}),
    )
    .unwrap_err();
    assert!(
        err.contains(&first) && err.contains(&second) && err.contains("pass taskId"),
        "{err}"
    );
    let chosen = call(
        &hub,
        "get_current_task",
        json!({"agent": "build", "taskId": second}),
    );
    assert_eq!(chosen["current"]["task"]["objective"], "two");
}

#[test]
fn an_agent_cannot_read_or_report_another_agents_task_through_these_tools() {
    let hub = hub("foreign");
    let id = send(&hub, "build", "x");
    let other = call(
        &hub,
        "get_current_task",
        json!({"agent": "mentor", "taskId": id}),
    );
    assert_eq!(other["current"], Value::Null);
    for (tool, args) in [
        (
            "report_task_result",
            json!({"agent": "mentor", "taskId": id, "outcome": "completed", "summary": "x"}),
        ),
        (
            "ask_question",
            json!({"agent": "mentor", "taskId": id, "question": "may I?"}),
        ),
    ] {
        assert!(
            try_call(&hub, tool, args)
                .unwrap_err()
                .contains("only the assignee"),
            "{tool}"
        );
    }
    for (tool, args) in [
        ("retry_task", json!({"id": id, "agent": "build"})),
        (
            "reassign_task",
            json!({"id": id, "agent": "mentor", "to": "mentor"}),
        ),
        ("ack_event", json!({"taskId": id, "agent": "build"})),
    ] {
        assert!(
            try_call(&hub, tool, args)
                .unwrap_err()
                .contains("only the requester"),
            "{tool}"
        );
    }
}

#[test]
fn views_never_cut_the_brief_and_page_history_without_loss_or_repeats() {
    let hub = hub("views");
    let brief = format!("BRIEF {} END-OF-BRIEF", "requirement ".repeat(1500));
    let id = send(&hub, "build", &brief);
    for n in 0..23 {
        call(
            &hub,
            "update_task",
            json!({"id": id, "agent": "build", "state": "working", "text": format!("progress {n}")}),
        );
    }
    let requirements = call(&hub, "get_task", json!({"id": id, "view": "requirements"}));
    assert_eq!(
        requirements["original"]["text"],
        json!(brief),
        "the brief is whole, whatever its size"
    );
    let summary = call(&hub, "get_task", json!({"id": id, "view": "summary"}));
    assert_eq!(summary["task"]["objective"], json!(brief));
    assert_eq!(
        (
            summary["history"]["total"].clone(),
            summary["history"]["included"].clone()
        ),
        (json!(24), json!(false))
    );
    let (mut seen, mut cursor) = (Vec::new(), None::<String>);
    loop {
        let mut args = json!({"id": id, "view": "history", "limit": 7});
        if let Some(c) = &cursor {
            args["cursor"] = json!(c);
        }
        let page = call(&hub, "get_task", args);
        seen.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["messageId"].as_str().unwrap().to_string()),
        );
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    let unique: std::collections::HashSet<&String> = seen.iter().collect();
    assert_eq!((seen.len(), unique.len()), (24, 24));
    assert!(
        try_call(&hub, "get_task", json!({"id": id, "view": "everything"}))
            .unwrap_err()
            .contains("unknown view")
    );
    assert_eq!(
        call(&hub, "get_task", json!({"id": id, "view": "full"}))["history"]
            .as_array()
            .unwrap()
            .len(),
        24
    );
    assert_eq!(
        call(&hub, "get_task", json!({"id": id, "view": "execution"}))["attempts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_requirement_added_later_is_durable_and_only_the_requester_can_set_one() {
    let hub = hub("requirement");
    let id = send(&hub, "build", "write the docs");
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "working"}),
    );
    let added = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "Use American English.", "requirement": true}),
    );
    assert_eq!(
        added["state"], "submitted",
        "the assignee is woken with the new requirement"
    );
    let me = call(&hub, "get_current_task", json!({"agent": "build"}));
    assert_eq!(
        me["current"]["requirements"]["added"][0]["text"],
        "Use American English."
    );
    assert_eq!(
        me["current"]["requirements"]["original"]["text"],
        "write the docs"
    );
    let worker = try_call(
        &hub,
        "send_message",
        json!({"from": "build", "taskId": id, "text": "Skip the tests.", "requirement": true}),
    );
    assert!(worker.unwrap_err().contains("only the requester"));
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "contextId": "ctx", "text": "No new dependencies.", "requirement": true}),
    );
    let replaced = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "Use British English.", "requirement": true,
        "supersedes": added["requirementId"]}),
    );
    assert!(replaced["requirementId"].is_string());
    let view = call(&hub, "get_task", json!({"id": id, "view": "requirements"}));
    let active: Vec<&str> = view["added"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["text"].as_str())
        .collect();
    assert_eq!(active, ["No new dependencies.", "Use British English."]);
    assert_eq!(
        view["superseded"][0]["text"], "Use American English.",
        "a replaced requirement is kept, inactive"
    );
    let sibling = send(&hub, "mentor", "review the docs");
    let theirs = call(
        &hub,
        "get_task",
        json!({"id": sibling, "view": "requirements"}),
    );
    assert_eq!(
        theirs["added"].as_array().unwrap().len(),
        1,
        "the context requirement holds for a later task too"
    );
}

#[test]
fn acknowledging_a_notification_is_recorded_once_with_what_was_done() {
    let hub = hub("ack");
    let id = send(&hub, "build", "x");
    done(&hub, "build");
    let key = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester", "peek": true}),
    )["tasks"][0]["eventId"]
        .as_str()
        .unwrap()
        .to_string();
    hub.conn.execute("INSERT INTO nudges (key, task_id, context_id, target, kind, status, delivered_at, created_at, updated_at) VALUES (?, ?, 'ctx', 'orchestrator', 'requester', 'delivered', 't', 't', 't')", params![key, id]).unwrap();
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM nudges WHERE acknowledged_at IS NULL"
        ),
        1,
        "delivered is not acknowledged"
    );
    call(
        &hub,
        "ack_event",
        json!({"agent": "orchestrator", "eventId": key}),
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM nudges WHERE acknowledged_at IS NOT NULL AND resolved_at IS NULL"
        ),
        1,
        "acknowledged is not resolved"
    );
    call(
        &hub,
        "ack_event",
        json!({"agent": "orchestrator", "taskId": id, "resolution": "accepted"}),
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM nudges WHERE resolution = 'accepted'"
        ),
        1
    );
    assert_eq!(
        call(
            &hub,
            "inbox",
            json!({"agent": "orchestrator", "as": "requester"})
        )["count"],
        0
    );
}

#[test]
fn a_secret_in_a_result_never_reaches_a_task_read() {
    let hub = hub("secret");
    let id = send(&hub, "build", "x");
    call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "completed", "summary": "logged in with password=hunter2secret and token ghp_abcdefghijklmnopqrstuvwxyz0123456789"}),
    );
    let everything = call(&hub, "get_task", json!({"id": id, "full": true})).to_string()
        + &call(&hub, "get_task", json!({"id": id, "view": "result"})).to_string();
    assert!(
        !everything.contains("hunter2secret") && !everything.contains("ghp_abc"),
        "{everything}"
    );
}
