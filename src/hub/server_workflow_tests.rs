//! The mandatory workflow, end to end at the hub: a capability mismatch recovered without rebuilding the task, a
//! requirement added on the way, a question that outlives the orchestrator's process, and a result that finds its
//! requester.
use super::server_orchestration_tests::{call, hub, send};
use super::server_recovery_tests::{browser_task, capability_failure, with_agents};
use super::*;

/// The mandatory scenario, steps numbered as in the specification.
#[test]
fn the_whole_workflow_survives_a_mismatch_a_new_requirement_and_an_absent_orchestrator() {
    let hub = hub("e2e");
    with_agents(&hub);
    // 1-2: a parent task, and browser testing delegated under it
    let parent = send(&hub, "build", "Ship the checkout page.");
    let child = browser_task(
        &hub,
        "playwright-tester",
        json!({"referenceTaskIds": [parent]}),
    )
    .unwrap();
    let id = child["id"].as_str().unwrap().to_string();
    // 3: the hub checked the capabilities and says what it does not know
    assert_eq!(child["capabilityCheck"][0]["status"], "unknown");
    // 4-7: the worker lacks them; the hub records the failure and reassigns the same task
    let failed = call(
        &hub,
        "report_task_result",
        capability_failure("playwright-tester", json!({"occurred": false})),
    );
    assert_eq!(
        (failed["recovery"]["action"].clone(), failed["to"].clone()),
        (json!("reassign"), json!("web-tester"))
    );
    // 8: the user adds a requirement while the work is under way
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": "Write the test report in American English.", "requirement": true}),
    );
    // 9-11: the replacement worker asks a blocking question; the hub decides who may answer
    call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "web-tester", "state": "working"}),
    );
    let asked = call(
        &hub,
        "ask_question",
        json!({"agent": "web-tester", "question": "Test against staging or production?",
        "options": [{"id": "staging", "label": "Staging"}, {"id": "production", "label": "Production"}], "recommendedOptionId": "staging"}),
    );
    assert_eq!(
        (asked["state"].clone(), asked["authority"].clone()),
        (json!("input-required"), json!("requester"))
    );
    // 12-14: the orchestrator is gone and comes back as a new process on the same database
    let dir = std::env::temp_dir().join(format!("a2a-orch-e2e-{}", std::process::id()));
    drop(hub);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    let back = call(&hub, "get_current_task", json!({"agent": "orchestrator"}));
    assert!(
        back["delegated"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!(id) && t["state"] == "input-required"),
        "the question waited"
    );
    let pending = call(&hub, "get_questions", json!({"agent": "orchestrator"}));
    assert_eq!(
        pending["questions"][0]["question"],
        "Test against staging or production?"
    );
    // 15-16: the answer is stored and the asking execution is reopened with it
    let answered = call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": pending["questions"][0]["id"], "optionId": "staging"}),
    );
    assert_eq!(answered["state"], "submitted");
    // 17: the worker, with no memory of any of this, gets the answer and the requirement from the hub
    let resumed = call(&hub, "get_current_task", json!({"agent": "web-tester"}));
    assert_eq!(
        resumed["current"]["requirements"]["added"][0]["text"],
        "Write the test report in American English."
    );
    assert_eq!(resumed["current"]["execution"]["attempt"], 2);
    // 18-19: a structured result with an artifact
    let done = call(
        &hub,
        "report_task_result",
        json!({"agent": "web-tester", "outcome": "completed", "summary": "checkout works on staging",
        "evidence": [{"type": "browser", "description": "12 steps passed", "passed": true}],
        "artifacts": [{"name": "checkout-report.md"}], "sideEffects": {"occurred": false}}),
    );
    // 20: routed to the original requester, who never changed
    assert_eq!(
        (done["state"].clone(), done["routedTo"].clone()),
        (json!("completed"), json!("orchestrator"))
    );
    let inbox = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester"}),
    );
    assert!(
        inbox["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!(id) && t["state"] == "completed")
    );
    // 21-22: the parent finds its child finished
    let family = call(
        &hub,
        "get_task",
        json!({"id": parent, "view": "dependencies"}),
    );
    assert_eq!(
        family["children"],
        json!([{ "id": id, "state": "completed", "to": "web-tester" }])
    );
    // 23: every step is on the record
    let kinds: Vec<String> = hub
        .conn
        .prepare("SELECT kind FROM events WHERE task_id = ? ORDER BY id")
        .unwrap()
        .query_map([&id], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    for kind in [
        "task_created",
        "task_result",
        "recovery_decision",
        "task_reassigned",
        "requirement_added",
        "question_created",
        "question_answered",
    ] {
        assert!(
            kinds.iter().any(|k| k == kind),
            "{kind} missing in {kinds:?}"
        );
    }
    assert_eq!(
        call(&hub, "get_task", json!({"id": id, "view": "execution"}))["attempts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        call(&hub, "get_task", json!({"id": id, "view": "result"}))["report"]["artifacts"][0]["name"],
        "checkout-report.md"
    );
}
