//! Questions cost the user's attention, so the hub counts them: a task may ask a bounded number of times, every
//! answer is kept, an answer given once in a context is shown again instead of being asked for again, and a worker's
//! tab can never register as a second orchestrator.
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-questions-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn try_call(hub: &Hub, tool: &str, v: Value) -> Result<Value, String> {
    hub.call(tool, v.as_object().unwrap()).expect("tool exists")
}

fn call(hub: &Hub, tool: &str, v: Value) -> Value {
    try_call(hub, tool, v).unwrap()
}

fn send(hub: &Hub, extra: Value) -> String {
    let mut v =
        json!({"from": "orchestrator", "to": "build", "text": "do it", "contextId": "ctx-q"});
    for (key, value) in extra.as_object().unwrap() {
        v[key] = value.clone();
    }
    call(hub, "send_message", v)["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn ask(hub: &Hub, id: &str, text: &str) -> Result<Value, String> {
    try_call(
        hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "input-required", "text": text}),
    )
}

fn reply(hub: &Hub, id: &str, text: &str) {
    call(
        hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": id, "text": text}),
    );
}

fn questions(hub: &Hub, id: &str) -> Vec<(String, String, Option<String>)> {
    let mut st = hub
        .conn
        .prepare("SELECT question, state, answer FROM task_questions WHERE task_id = ? ORDER BY id")
        .unwrap();
    st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .flatten()
        .collect()
}

#[test]
fn a_question_is_recorded_and_the_requesters_free_text_reply_answers_it() {
    let hub = hub("ledger");
    let id = send(&hub, json!({}));
    ask(
        &hub,
        &id,
        "BLOCKERS: which port?\n1) 3001 (default)\n2) 8080",
    )
    .unwrap();
    assert_eq!(questions(&hub, &id)[0].1, "open");
    reply(&hub, &id, "use 3001, the proxy already points there");
    let rows = questions(&hub, &id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "answered");
    assert_eq!(
        rows[0].2.as_deref(),
        Some("use 3001, the proxy already points there"),
        "the answer is the user's own words, not an option number"
    );
}

#[test]
fn the_third_question_of_a_task_is_refused_with_what_to_do_instead() {
    let hub = hub("budget");
    let id = send(&hub, json!({}));
    for round in ["first?", "second?"] {
        ask(&hub, &id, round).unwrap();
        reply(&hub, &id, "go on");
    }
    let refused = ask(&hub, &id, "third?").unwrap_err();
    for needed in ["question budget spent", "ASSUMED:", "state failed"] {
        assert!(refused.contains(needed), "{refused}");
    }
    assert_eq!(
        questions(&hub, &id).len(),
        2,
        "the refused one is not stored"
    );
    let state: String = hub
        .conn
        .query_row("SELECT state FROM tasks WHERE id = ?", [&id], |r| r.get(0))
        .unwrap();
    assert_eq!(
        state, "submitted",
        "a refused question leaves the task as it was"
    );
}

#[test]
fn a_trivial_task_may_ask_only_once() {
    let hub = hub("trivial");
    let id = send(&hub, json!({"size": "trivial"}));
    ask(&hub, &id, "really?").unwrap();
    reply(&hub, &id, "yes");
    assert!(ask(&hub, &id, "sure?").unwrap_err().contains("limit 1"));
}

#[test]
fn an_unknown_size_is_refused_and_a_known_one_is_stored() {
    let hub = hub("size");
    let refused = try_call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "x", "size": "tiny"}),
    )
    .unwrap_err();
    assert!(refused.contains("invalid size 'tiny'"), "{refused}");
    let id = send(&hub, json!({"size": "small"}));
    let size: Option<String> = hub
        .conn
        .query_row("SELECT size FROM tasks WHERE id = ?", [&id], |r| r.get(0))
        .unwrap();
    assert_eq!(size.as_deref(), Some("small"));
}

#[test]
fn an_unanswered_question_is_closed_when_the_task_ends() {
    let hub = hub("close");
    let id = send(&hub, json!({}));
    ask(&hub, &id, "which?").unwrap();
    call(
        &hub,
        "cancel_task",
        json!({"id": id, "agent": "orchestrator", "reason": "not needed"}),
    );
    assert_eq!(questions(&hub, &id)[0].1, "closed");
}

#[test]
fn a_blocking_notice_repeats_what_was_already_answered_in_the_context() {
    let hub = hub("memory");
    let first = send(&hub, json!({}));
    ask(&hub, &first, "npm or pnpm?").unwrap();
    reply(&hub, &first, "pnpm, always");
    let second = send(&hub, json!({}));
    ask(&hub, &second, "which package manager?").unwrap();
    let inbox = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester", "peek": true}),
    );
    let notice = inbox["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(second))
        .expect("the second task asks");
    assert_eq!(
        notice["answeredBefore"],
        json!([{"question": "npm or pnpm?", "answer": "pnpm, always"}])
    );
}

#[test]
fn a_workers_session_is_never_registered_as_a_second_orchestrator() {
    let hub = hub("foreign");
    db::ensure_agent(&hub.conn, "build").unwrap();
    hub.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, created_at) VALUES ('build', '/p', 'ses_worker', ?)",
            [now()],
        )
        .unwrap();
    let card = call(
        &hub,
        "register_agent",
        json!({"name": "orchestrator", "directory": "/p", "sessionId": "ses_worker"}),
    );
    let note = card["note"].as_str().expect("the caller is told");
    assert!(note.contains("belongs to agent \"build\""), "{note}");
    let rows: i64 = hub
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE agent = 'orchestrator'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0, "no orchestrator row for the worker's tab");
    let own = call(
        &hub,
        "register_agent",
        json!({"name": "orchestrator", "directory": "/p", "sessionId": "ses_mine"}),
    );
    assert!(own.get("note").is_none(), "{own}");
}
