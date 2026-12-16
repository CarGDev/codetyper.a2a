//! The question lifecycle through the tools: stored whole, deduplicated, answered only by who may decide,
//! delivered back to the execution that asked, and never resumed after its task ended.
use super::server_orchestration_tests::{call, count, hub, send, try_call};
use super::*;

fn ask(hub: &Hub, extra: Value) -> Result<Value, String> {
    let mut v = json!({"agent": "build", "question": "Reuse the existing service or create a new one?",
        "options": [{"id": "reuse", "label": "Reuse it"}, {"id": "new", "label": "Create a new one", "consequences": "more code"}],
        "recommendedOptionId": "reuse", "category": "technical_decision"});
    for (key, value) in extra.as_object().unwrap() {
        v[key] = value.clone();
    }
    try_call(hub, "ask_question", v)
}

#[test]
fn a_question_is_stored_whole_parks_the_task_and_its_answer_reopens_it() {
    let hub = hub("ask");
    let id = send(&hub, "build", "x");
    let asked = ask(&hub, json!({})).unwrap();
    assert_eq!(
        (
            asked["state"].clone(),
            asked["authority"].clone(),
            asked["routedTo"].clone()
        ),
        (
            json!("input-required"),
            json!("requester"),
            json!("orchestrator")
        )
    );
    assert_eq!(
        ask(&hub, json!({})).unwrap()["duplicate"],
        true,
        "asking again is the same question"
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM task_questions"), 1);
    let notice = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester"}),
    );
    let shown = notice["tasks"][0]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        shown.contains("[reuse] Reuse it (recommended)")
            && shown.contains("consequences: more code"),
        "{shown}"
    );
    let open = call(&hub, "get_questions", json!({"agent": "orchestrator"}));
    let qid = open["questions"][0]["id"].clone();
    assert_eq!(open["questions"][0]["options"].as_array().unwrap().len(), 2);
    assert!(
        try_call(
            &hub,
            "answer_question",
            json!({"from": "mentor", "questionId": qid, "answer": "new"})
        )
        .unwrap_err()
        .contains("only the requester")
    );
    assert!(
        try_call(
            &hub,
            "answer_question",
            json!({"from": "orchestrator", "questionId": qid, "optionId": "both"})
        )
        .unwrap_err()
        .contains("not an option")
    );
    let answered = call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "optionId": "reuse", "answer": "keep the interface"}),
    );
    assert_eq!(
        answered["state"], "submitted",
        "the asking execution is woken with the answer"
    );
    let task = call(&hub, "get_task", json!({"id": id, "full": true}));
    assert_eq!(
        task["status"]["message"]["parts"][0]["text"],
        "[reuse] Reuse it\nkeep the interface"
    );
    let same = call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "optionId": "reuse", "answer": "keep the interface"}),
    );
    assert_eq!(same["duplicate"], true);
    assert!(
        try_call(
            &hub,
            "answer_question",
            json!({"from": "orchestrator", "questionId": qid, "optionId": "new"})
        )
        .unwrap_err()
        .contains("cannot be changed")
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM task_questions WHERE state = 'answered'"
        ),
        1
    );
    assert_eq!(questions::mark_delivered(&hub.conn, &id).unwrap(), 1);
    assert_eq!(
        call(&hub, "get_questions", json!({"questionId": qid}))["questions"][0]["resolution"],
        "delivered"
    );
    // the worker lost its context while it waited: the hub still knows what it is doing
    assert_eq!(
        call(&hub, "get_current_task", json!({"agent": "build"}))["current"]["task"]["id"],
        json!(id)
    );
}

#[test]
fn a_decision_that_belongs_to_a_person_cannot_be_settled_by_an_agent() {
    let hub = hub("authority");
    send(&hub, "build", "x");
    let asked = ask(
        &hub,
        json!({"category": "scope_change", "question": "Switch to scripted browser automation?"}),
    )
    .unwrap();
    assert_eq!(asked["authority"], "human");
    let qid = asked["questionId"].clone();
    let alone = try_call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "optionId": "reuse"}),
    );
    assert!(alone.unwrap_err().contains("needs a person's decision"));
    call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "optionId": "reuse", "userConfirmed": true}),
    );
    let audit: String = hub
        .conn
        .query_row(
            "SELECT detail FROM events WHERE kind = 'question_answered'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(audit.contains("\"userConfirmed\":true"), "{audit}");
}

#[test]
fn escalation_cancellation_and_late_answers() {
    let hub = hub("lifecycle");
    let id = send(&hub, "build", "x");
    let qid = ask(&hub, json!({})).unwrap()["questionId"].clone();
    let escalated = call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "action": "escalate", "reason": "not mine to decide"}),
    );
    assert_eq!(escalated["authority"], "human");
    assert!(
        try_call(
            &hub,
            "answer_question",
            json!({"from": "orchestrator", "questionId": qid, "optionId": "new"})
        )
        .is_err(),
        "escalated: needs the user"
    );
    call(
        &hub,
        "cancel_task",
        json!({"id": id, "agent": "orchestrator"}),
    );
    let late = try_call(
        &hub,
        "answer_question",
        json!({"from": "orchestrator", "questionId": qid, "optionId": "new", "userConfirmed": true}),
    );
    assert!(
        late.is_err(),
        "a canceled task is not resumed by a late answer"
    );
    assert_eq!(
        call(&hub, "get_task", json!({"id": id}))["status"]["state"],
        "canceled"
    );
    let second = send(&hub, "build", "y");
    let q2 = ask(&hub, json!({"taskId": second})).unwrap()["questionId"].clone();
    let canceled = call(
        &hub,
        "answer_question",
        json!({"from": "build", "questionId": q2, "action": "cancel", "reason": "found it in the code"}),
    );
    assert_eq!(canceled["resolution"], "canceled");
    assert_eq!(
        call(&hub, "get_questions", json!({"agent": "orchestrator"}))["count"],
        0
    );
}

#[test]
fn a_blocker_in_a_result_becomes_a_question_and_a_permission_one_needs_a_person() {
    let hub = hub("blocker");
    let id = send(&hub, "build", "x");
    let reported = call(
        &hub,
        "report_task_result",
        json!({"agent": "build", "outcome": "blocked", "summary": "cannot write outside the repo",
        "blockers": [{"code": "PERMISSION_DENIED", "description": "May I write to /etc/hosts?", "requiresUserDecision": true}]}),
    );
    assert_eq!(reported["state"], "input-required");
    let q = call(&hub, "get_questions", json!({"taskId": id}));
    assert_eq!(
        (
            q["questions"][0]["mechanism"].clone(),
            q["questions"][0]["authority"].clone()
        ),
        (json!("blocker"), json!("human"))
    );
    assert_eq!(
        reported["recovery"],
        Value::Null,
        "a decision is never recovered automatically"
    );
}

#[test]
fn a_question_is_cleaned_before_it_is_stored_and_its_events_name_the_execution() {
    let hub = hub("clean");
    let id = send(&hub, "build", "x");
    try_call(&hub, "ask_question", json!({"agent": "build", "question": "Should I use password=hunter2secret for the \u{1b}[31mdatabase?"})).unwrap();
    let stored = call(&hub, "get_task", json!({"id": id, "view": "questions"})).to_string();
    assert!(
        !stored.contains("hunter2secret") && !stored.contains("\\u001b"),
        "{stored}"
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM events WHERE kind = 'question_created' AND execution_id IS NOT NULL"
        ),
        1
    );
}
