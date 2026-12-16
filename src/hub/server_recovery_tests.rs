//! Capability-aware dispatch, retry and reassignment, the fence against stale executions, and the whole workflow
//! end to end: a capability mismatch recovered by the hub, a requirement added on the way, a question that
//! survives the orchestrator going away, and a result that finds its requester.
use super::server_orchestration_tests::{call, count, hub, send, try_call};
use super::*;
use crate::hub::capabilities;

const BROWSER: [&str; 2] = ["browser.navigate", "browser.click"];

fn tools(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| t.to_string()).collect()
}

/// `web-tester` runs a session that reported the browser tools; `playwright-tester` runs one that has none.
pub(super) fn with_agents(hub: &Hub) {
    for agent in ["playwright-tester", "web-tester", "build", "orchestrator"] {
        db::ensure_agent(&hub.conn, agent).unwrap();
    }
    capabilities::store_declared(&hub.conn, "orchestrator", &[("playwright_*".into(), false)])
        .unwrap();
    capabilities::store_report(
        &hub.conn,
        "web-tester",
        "ses-web",
        None,
        &tools(&["playwright_browser_navigate", "playwright_browser_click"]),
    )
    .unwrap();
}

pub(super) fn browser_task(hub: &Hub, to: &str, extra: Value) -> Result<Value, String> {
    let mut v = json!({"from": "orchestrator", "to": to, "text": "Validate the checkout flow in a browser.", "contextId": "ctx",
        "requiredCapabilities": BROWSER});
    for (key, value) in extra.as_object().unwrap() {
        v[key] = value.clone();
    }
    try_call(hub, "send_message", v)
}

pub(super) fn capability_failure(agent: &str, effects: Value) -> Value {
    json!({"agent": agent, "outcome": "failed", "summary": "the Playwright MCP browser tools are not loaded in this session",
        "blockers": [{"code": "REQUIRED_CAPABILITY_UNAVAILABLE", "category": "tools", "description": "no browser tools",
                      "recoverable": true, "missingCapabilities": BROWSER}],
        "sideEffects": effects})
}

#[test]
fn a_known_incompatible_assignment_is_refused_before_anything_is_created() {
    let hub = hub("strict");
    with_agents(&hub);
    capabilities::store_report(
        &hub.conn,
        "playwright-tester",
        "ses-pw",
        None,
        &tools(&["bash", "read"]),
    )
    .unwrap();
    let refused = browser_task(&hub, "playwright-tester", json!({})).unwrap_err();
    assert!(
        refused.starts_with("REQUIRED_CAPABILITY_UNAVAILABLE"),
        "{refused}"
    );
    assert!(
        refused.contains("browser.navigate (unavailable)") && refused.contains("web-tester"),
        "{refused}"
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM tasks"), 0);
    let auto = browser_task(
        &hub,
        "playwright-tester",
        json!({"capabilityPolicy": "auto"}),
    )
    .unwrap();
    assert_eq!(
        auto["to"], "web-tester",
        "auto picks an agent known to have them"
    );
    assert_eq!(auto["capabilityCheck"][0]["status"], "verified");
    let preferred = browser_task(
        &hub,
        "playwright-tester",
        json!({"capabilityPolicy": "prefer"}),
    )
    .unwrap();
    assert_eq!(
        (
            preferred["to"].clone(),
            preferred["capabilityCheck"][0]["status"].clone()
        ),
        (json!("playwright-tester"), json!("unavailable"))
    );
    assert!(browser_task(&hub, "build", json!({"capabilityPolicy": "sometimes"})).is_err());
}

#[test]
fn discovery_says_what_it_knows_and_what_it_does_not() {
    let hub = hub("discover");
    with_agents(&hub);
    call(
        &hub,
        "register_agent",
        json!({"name": "build", "sessionId": "ses-b", "directory": "/p", "availableTools": ["bash"]}),
    );
    let listed = call(
        &hub,
        "list_agents",
        json!({"requiredCapabilities": BROWSER}),
    );
    let verdict = |name: &str| {
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["compatible"].clone())
    };
    assert_eq!(
        verdict("build"),
        Some(json!("no")),
        "its session reported its tools and the browser is not among them"
    );
    let unknown = browser_task(&hub, "playwright-tester", json!({})).unwrap();
    assert_eq!(
        unknown["capabilityCheck"][0]["status"], "unknown",
        "nothing known is said to be unknown, and is not refused"
    );
    let denied = try_call(
        &hub,
        "reassign_task",
        json!({"id": unknown["id"], "agent": "orchestrator", "to": "build"}),
    );
    assert!(
        denied
            .unwrap_err()
            .contains("REQUIRED_CAPABILITY_UNAVAILABLE"),
        "a reassignment checks the same list"
    );
}

#[test]
fn a_reported_capability_mismatch_is_reassigned_by_the_hub_with_everything_intact() {
    let hub = hub("mismatch");
    with_agents(&hub);
    let id = browser_task(&hub, "playwright-tester", json!({})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "Report in American English.", "requirement": true}),
    );
    let failed = call(
        &hub,
        "report_task_result",
        capability_failure("playwright-tester", json!({"occurred": false})),
    );
    assert_eq!(failed["recovery"]["action"], "reassign");
    assert_eq!(
        (
            failed["state"].clone(),
            failed["to"].clone(),
            failed["from"].clone()
        ),
        (
            json!("submitted"),
            json!("web-tester"),
            json!("orchestrator")
        )
    );
    assert_eq!(failed["id"], json!(id), "the logical task keeps its id");
    let now = call(&hub, "get_current_task", json!({"agent": "web-tester"}));
    assert_eq!(now["current"]["execution"]["attempt"], 2);
    assert_eq!(
        now["current"]["task"]["objective"],
        "Validate the checkout flow in a browser."
    );
    assert_eq!(
        now["current"]["requirements"]["added"][0]["text"],
        "Report in American English."
    );
    let attempts = call(&hub, "get_task", json!({"id": id, "view": "execution"}));
    assert_eq!(
        (
            attempts["attempts"][0]["state"].clone(),
            attempts["attempts"][0]["failureCode"].clone()
        ),
        (json!("failed"), json!("REQUIRED_CAPABILITY_UNAVAILABLE"))
    );
    let stale = try_call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "playwright-tester", "state": "completed", "text": "done after all"}),
    );
    assert!(
        stale.unwrap_err().contains("only the assignee"),
        "the replaced worker can no longer change the task"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE kind = 'recovery_decision'"
        ),
        1,
        "the decision is on the audit trail"
    );
    assert_eq!(
        count(&hub, "SELECT COUNT(*) FROM tasks"),
        1,
        "nothing was rebuilt as a new task"
    );
}

#[test]
fn recovery_stops_at_side_effects_missing_alternatives_and_spent_budgets() {
    let hub = hub("limits");
    with_agents(&hub);
    let id = browser_task(&hub, "playwright-tester", json!({})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let unknown = call(
        &hub,
        "report_task_result",
        capability_failure("playwright-tester", Value::Null),
    );
    assert_eq!(
        (
            unknown["state"].clone(),
            unknown["recovery"]["action"].clone()
        ),
        (json!("failed"), json!("notify_requester"))
    );
    assert!(
        unknown["recovery"]["reason"]
            .as_str()
            .unwrap()
            .contains("side effects")
    );
    let blind = try_call(
        &hub,
        "reassign_task",
        json!({"id": id, "agent": "orchestrator", "to": "web-tester"}),
    );
    assert!(
        blind.unwrap_err().contains("inspected=true"),
        "nobody retries over side effects nobody looked at"
    );
    call(
        &hub,
        "reassign_task",
        json!({"id": id, "agent": "orchestrator", "to": "web-tester", "inspected": true, "reason": "nothing was changed"}),
    );
    call(
        &hub,
        "report_task_result",
        capability_failure("web-tester", json!({"occurred": false})),
    );
    let state = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "summary", "agent": "orchestrator"}),
    );
    assert_eq!(
        state["task"]["state"], "failed",
        "no other agent has the capability: the requester is told"
    );
    hub.conn
        .execute(
            "UPDATE task_executions SET reason = 'reassign' WHERE task_id = ?",
            [&id],
        )
        .unwrap();
    let spent = try_call(
        &hub,
        "reassign_task",
        json!({"id": id, "agent": "orchestrator", "to": "web-tester"}),
    );
    assert!(spent.unwrap_err().contains("reassignment budget"));
    for _ in 0..3 {
        call(
            &hub,
            "retry_task",
            json!({"id": id, "agent": "orchestrator"}),
        );
        call(
            &hub,
            "report_task_result",
            json!({"agent": "web-tester", "taskId": id, "outcome": "failed", "summary": "still failing",
            "blockers": [{"code": "VALIDATION_FAILED", "description": "d"}], "sideEffects": {"occurred": false}}),
        );
    }
    assert!(
        try_call(
            &hub,
            "retry_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .unwrap_err()
        .contains("retry budget")
    );
    let actions = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "summary", "agent": "orchestrator"}),
    );
    assert_eq!(
        actions["availableActions"],
        json!([]),
        "spent budgets offer nothing more to try"
    );
}

#[test]
fn a_stale_execution_cannot_overwrite_the_attempt_that_replaced_it() {
    let hub = hub("stale");
    let id = send(&hub, "build", "x");
    let first =
        call(&hub, "get_current_task", json!({"agent": "build"}))["current"]["execution"]["id"]
            .as_str()
            .unwrap()
            .to_string();
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "working", "executionId": first}),
    );
    call(
        &hub,
        "retry_task",
        json!({"id": id, "agent": "orchestrator", "reason": "the session died"}),
    );
    let late = try_call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "taskId": id, "executionId": first, "outcome": "completed", "summary": "late"}),
    );
    assert!(late.unwrap_err().contains("stale execution"));
    assert!(
        try_call(
            &hub,
            "update_task",
            json!({"id": id, "agent": "build", "state": "completed", "executionId": first})
        )
        .unwrap_err()
        .contains("stale execution")
    );
    let current =
        call(&hub, "get_current_task", json!({"agent": "build"}))["current"]["execution"].clone();
    assert_eq!(current["attempt"], 2);
    let ok = call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "taskId": id, "executionId": current["id"], "outcome": "completed", "summary": "done"}),
    );
    assert_eq!(ok["state"], "completed");
    assert!(
        try_call(
            &hub,
            "retry_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .unwrap_err()
        .contains("cannot be retried"),
        "a completed task is final"
    );
    let conflict = send(&hub, "build", "y");
    assert!(
        try_call(
            &hub,
            "retry_task",
            json!({"id": conflict, "agent": "orchestrator", "expectedRevision": 99})
        )
        .unwrap_err()
        .contains("revision conflict")
    );
}

#[test]
fn two_workers_claiming_one_task_and_two_completions_stay_consistent() {
    let hub = hub("race");
    let id = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "any", "text": "x"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(try_call(&hub, "claim_task", json!({"id": id, "agent": "build"})).is_ok());
    assert!(
        try_call(&hub, "claim_task", json!({"id": id, "agent": "mentor"}))
            .unwrap_err()
            .contains("already claimed")
    );
    assert!(
        try_call(
            &hub,
            "report_task_result",
            json!({"agent": "mentor", "taskId": id, "outcome": "completed", "summary": "x"})
        )
        .is_err()
    );
    call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "taskId": id, "outcome": "completed", "summary": "x"}),
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM task_executions"), 1);
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE kind = 'state_change' AND detail = 'completed'"
        ),
        1
    );
}
