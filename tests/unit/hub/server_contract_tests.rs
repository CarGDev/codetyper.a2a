//! Task contracts, verification and checkpoints through the tools: a task with acceptance criteria is done only
//! when somebody other than its assignee says each criterion holds, and a new attempt resumes from what the last
//! one saved.
use super::server_orchestration_tests::{call, count, hub, try_call};
use super::*;

fn contracted(hub: &Hub) -> String {
    call(hub, "send_message", json!({"from": "orchestrator", "to": "build", "text": "add the endpoint", "contextId": "ctx",
        "acceptanceCriteria": ["the endpoint answers 200", {"text": "tests pass", "kind": "acceptance", "check": "cargo test api"}]}))["id"]
        .as_str().unwrap().to_string()
}

fn criteria(hub: &Hub, id: &str) -> Vec<Value> {
    call(hub, "get_task", json!({"id": id, "view": "criteria"}))["criteria"]
        .as_array()
        .unwrap()
        .clone()
}

fn done(hub: &Hub) -> Value {
    call(
        hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "completed", "summary": "done", "sideEffects": {"occurred": false}}),
    )
}

fn verdicts(hub: &Hub, id: &str, statuses: &[&str]) -> Value {
    let results: Vec<Value> = criteria(hub, id).iter().zip(statuses)
        .map(|(c, status)| json!({"criterionId": c["id"], "status": status, "evidence": format!("checked: {status}")})).collect();
    json!({"from": "orchestrator", "id": id, "results": results})
}

#[test]
fn a_completed_result_is_verified_before_the_task_counts_as_done() {
    let hub = hub("verify");
    let id = contracted(&hub);
    let reported = done(&hub);
    assert_eq!(
        reported["state"], "verifying",
        "the assignee saying so is not enough"
    );
    assert!(
        reported["verification"]
            .as_str()
            .unwrap()
            .contains("acceptance criteria")
    );
    assert_eq!(
        call(
            &hub,
            "get_task",
            json!({"id": id, "view": "summary", "agent": "orchestrator", "peek": true})
        )["availableActions"][0]["tool"],
        "verify_task"
    );
    assert_eq!(
        call(
            &hub,
            "inbox",
            json!({"agent": "orchestrator", "as": "requester", "peek": true})
        )["tasks"][0]["state"],
        "verifying"
    );
    let own = try_call(
        &hub,
        "verify_task",
        json!({"from": "build", "id": id, "results": []}),
    );
    assert!(
        own.unwrap_err().contains("only the requester"),
        "the assignee cannot verify its own work"
    );
    assert!(
        try_call(
            &hub,
            "update_task",
            json!({"id": id, "agent": "build", "state": "completed"})
        )
        .unwrap_err()
        .contains("waits for verification")
    );
    let partial = call(
        &hub,
        "verify_task",
        json!({"from": "orchestrator", "id": id, "results": [{"criterionId": criteria(&hub, &id)[0]["id"], "status": "passed", "evidence": "curl: 200"}]}),
    );
    assert_eq!(
        (partial["state"].clone(), partial["pending"].clone()),
        (json!("verifying"), json!(1)),
        "one criterion is still open"
    );
    let all = call(
        &hub,
        "verify_task",
        verdicts(&hub, &id, &["passed", "passed"]),
    );
    assert_eq!(all["state"], "completed");
    let settled = criteria(&hub, &id);
    assert_eq!(
        (
            settled[1]["verifiedBy"].clone(),
            settled[1]["verifiedHow"].clone()
        ),
        (json!("orchestrator"), json!("review"))
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE kind = 'task_verified'"
        ),
        2
    );
}

#[test]
fn the_legacy_update_path_cannot_skip_verification_and_a_task_without_criteria_completes_at_once() {
    let hub = hub("legacy");
    let id = contracted(&hub);
    let updated = call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "completed", "text": "STATUS: completed"}),
    );
    assert_eq!(updated["state"], "verifying");
    let plain = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "mentor", "text": "explain"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        call(
            &hub,
            "update_task",
            json!({"id": plain, "agent": "mentor", "state": "completed", "text": "done"})
        )["state"],
        "completed"
    );
    assert!(
        try_call(
            &hub,
            "verify_task",
            json!({"from": "orchestrator", "id": plain, "results": []})
        )
        .unwrap_err()
        .contains("not waiting for verification")
    );
    assert!(try_call(&hub, "send_message", json!({"from": "orchestrator", "to": "build", "text": "x", "acceptanceCriteria": [{"kind": "wish", "text": "x"}]})).unwrap_err().contains("kind 'wish'"));
}

#[test]
fn a_failed_criterion_sends_the_task_back_for_repair_a_bounded_number_of_times() {
    let hub = hub("repair");
    let id = contracted(&hub);
    for round in 1..=2 {
        done(&hub);
        let back = call(
            &hub,
            "verify_task",
            verdicts(&hub, &id, &["passed", "failed"]),
        );
        assert_eq!(
            (back["state"].clone(), back["repair"].clone()),
            (json!("submitted"), json!(round)),
            "sent back to the same assignee"
        );
        let me = call(&hub, "get_current_task", json!({"agent": "build"}));
        assert_eq!(
            me["current"]["execution"]["attempt"],
            round + 1,
            "a repair is a new attempt of the same task"
        );
        assert!(
            criteria(&hub, &id).iter().all(|c| c["status"] == "pending"),
            "everything is to be proved again"
        );
    }
    let note = call(&hub, "get_task", json!({"id": id, "full": true}))["status"]["message"]["parts"][0]["text"].as_str().unwrap().to_string();
    assert!(
        note.starts_with("repair_required")
            && note.contains("tests pass")
            && note.contains("checked: failed"),
        "{note}"
    );
    done(&hub);
    let ended = call(
        &hub,
        "verify_task",
        verdicts(&hub, &id, &["failed", "passed"]),
    );
    assert_eq!(ended["state"], "failed", "the repair budget ends it");
    let view = call(
        &hub,
        "get_task",
        json!({"id": id, "view": "summary", "agent": "orchestrator"}),
    );
    assert_eq!(view["result"]["failureCode"], "VALIDATION_FAILED");
    assert_eq!(view["verification"]["failed"], 1);
}

#[test]
fn a_waiver_is_a_reviewers_decision_and_the_harness_can_settle_a_command_check_itself() {
    let hub = hub("checks");
    let id = contracted(&hub);
    done(&hub);
    let ran = crate::domain::verification::run_checks(&hub.conn, &|command, _| {
        (command == "cargo test api", "exit 0: 12 passed".into())
    })
    .unwrap();
    assert_eq!(ran, 1, "only the criterion that has a command");
    let after = criteria(&hub, &id);
    assert_eq!(
        (
            after[1]["status"].clone(),
            after[1]["verifiedBy"].clone(),
            after[1]["verifiedHow"].clone()
        ),
        (json!("passed"), json!("harness"), json!("command"))
    );
    assert_eq!(
        after[0]["status"], "pending",
        "a criterion without a command waits for a reviewer"
    );
    let waived = call(
        &hub,
        "verify_task",
        json!({"from": "orchestrator", "id": id, "results": [{"criterionId": after[0]["id"], "status": "waived", "evidence": "out of scope for this change"}]}),
    );
    assert_eq!(waived["state"], "completed");
    assert_eq!(
        crate::domain::verification::run_checks(&hub.conn, &|_, _| (false, "never".into()))
            .unwrap(),
        0,
        "a finished task is not checked again"
    );
}

#[test]
fn a_checkpoint_survives_into_the_next_attempt_and_a_context_reads_as_a_tree_and_a_trace() {
    let hub = hub("checkpoint");
    let parent = contracted(&hub);
    let child = call(&hub, "send_message", json!({"from": "build", "to": "mentor", "text": "explain the API", "contextId": "ctx", "referenceTaskIds": [parent]}))["id"].as_str().unwrap().to_string();
    call(
        &hub,
        "create_checkpoint",
        json!({"agent": "build", "taskId": parent, "summary": "handler written; tests left",
        "completedSteps": ["route", "handler"], "remainingSteps": ["tests"], "evidence": ["commit abc123"]}),
    );
    call(
        &hub,
        "reassign_task",
        json!({"id": parent, "agent": "orchestrator", "to": "fixer", "reason": "build is busy"}),
    );
    let resumed = call(&hub, "get_current_task", json!({"agent": "fixer"}));
    assert_eq!(
        resumed["current"]["checkpoint"]["remainingSteps"],
        json!(["tests"]),
        "the replacement starts where the last attempt stopped"
    );
    assert_eq!(
        (
            resumed["current"]["checkpoint"]["by"].clone(),
            resumed["current"]["execution"]["attempt"].clone()
        ),
        (json!("build"), json!(2))
    );
    assert_eq!(
        resumed["current"]["requirements"]["acceptanceCriteria"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "the contract goes with the task"
    );
    assert!(
        try_call(
            &hub,
            "create_checkpoint",
            json!({"agent": "fixer", "summary": "x", "completedSteps": "all"})
        )
        .unwrap_err()
        .contains("must be a list")
    );
    let tree = call(&hub, "get_task", json!({"id": parent, "view": "tree"}));
    assert_eq!(
        (
            tree["tasks"][0]["id"].clone(),
            tree["tasks"][0]["children"][0]["id"].clone(),
            tree["tasks"][0]["attempts"].clone()
        ),
        (json!(parent), json!(child), json!(2))
    );
    let trace = call(&hub, "get_task", json!({"id": parent, "view": "trace"}));
    let kinds: Vec<&str> = trace["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "task_created",
            "checkpoint_created",
            "task_reassigned",
            "context_recovered"
        ]
    );
    let tools: Vec<&str> = trace["toolCalls"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["tool"].as_str())
        .collect();
    assert_eq!(
        tools,
        [
            "send_message",
            "create_checkpoint",
            "reassign_task",
            "get_task"
        ]
    );
}
