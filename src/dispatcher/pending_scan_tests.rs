//! Pending requester results are found by their own scan, whatever the age of their task: delivered when a session
//! appears, ended with an explicit event when a newer result replaced them or nobody took them for too long, and the
//! session count agrees with the backend the result is delivered through.
use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::requester_tests::{dispatcher, dispatcher_with_claude, register};
use super::super::*;
use super::PENDING_SCAN_LIMIT;

const DUE: &str = "2000-01-01T00:00:00.000Z";
const MESSAGE: &str = r#"{"messageId":"m1","role":"agent","parts":[{"text":"done"}]}"#;

fn finished_with_message(d: &Dispatcher, message: &str) {
    add_task(d, "task-001", "completed", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?, status_message = ?",
            rusqlite::params![db::now(), message],
        )
        .unwrap();
}

fn age_task(d: &Dispatcher, days: i64) {
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?",
            [db::iso_ago_ms(days * 86_400_000)],
        )
        .unwrap();
}

fn row_state(d: &Dispatcher) -> (String, Option<String>) {
    d.conn
        .query_row(
            "SELECT status, reason FROM nudges WHERE key LIKE '%:requester'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

fn make_due_and_old(d: &Dispatcher, days: i64) {
    d.conn
        .execute(
            "UPDATE nudges SET next_attempt_at = ?, pending_since = ?",
            rusqlite::params![DUE, db::iso_ago_ms(days * 86_400_000)],
        )
        .unwrap();
}

fn claude_session(d: &Dispatcher, session: &str) {
    d.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, backend, created_at) VALUES ('orchestrator','/tmp',?,'claude','t')",
            [session],
        )
        .unwrap();
}

#[test]
fn a_session_of_another_backend_is_not_counted_and_does_not_make_two() {
    let mut d = dispatcher(vec![("tab-open", "orchestrator")]);
    register(&d, "orchestrator", "tab-open");
    claude_session(&d, "tab-claude");
    finished_with_message(&d, MESSAGE);
    assert_eq!(
        d.requester_session_count(&row(&d, "task-001"), Some("/tmp"))
            .unwrap(),
        1,
        "only the opencode session counts for an opencode result"
    );
    d.tick().unwrap();
    assert_eq!(row_state(&d).0, "delivered");
}

#[test]
fn a_session_of_the_task_backend_is_sent_through_the_frozen_backend() {
    let (mut d, sent) = dispatcher_with_claude();
    register(&d, "orchestrator", "tab-open");
    claude_session(&d, "tab-claude");
    finished_with_message(&d, MESSAGE);
    d.tick().unwrap();
    assert_eq!(row_state(&d).0, "delivered");
    assert_eq!(*sent.opencode.lock().unwrap(), ["opencode:tab-open"]);
    assert!(sent.claude.lock().unwrap().is_empty());
}

#[test]
fn a_lone_session_of_another_backend_is_sent_through_its_own_backend() {
    let (mut d, sent) = dispatcher_with_claude();
    claude_session(&d, "tab-claude");
    finished_with_message(&d, MESSAGE);
    assert_eq!(
        d.requester_session_count(&row(&d, "task-001"), Some("/tmp"))
            .unwrap(),
        0,
        "the task's own backend has no session; the cross-backend fallback delivers"
    );
    d.tick().unwrap();
    assert_eq!(row_state(&d).0, "delivered");
    assert_eq!(
        *sent.claude.lock().unwrap(),
        ["claude:tab-claude"],
        "the chosen Claude session is prompted through the Claude backend"
    );
    assert!(
        sent.opencode.lock().unwrap().is_empty(),
        "the task's frozen opencode backend must not send to a Claude session"
    );
}

#[test]
fn a_pending_result_for_a_three_day_old_task_is_still_delivered() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    finished_with_message(&d, MESSAGE);
    d.tick().unwrap();
    assert_eq!(row_state(&d).0, "pending");
    age_task(&d, 3);
    make_due_and_old(&d, 3);
    register(&d, "orchestrator", "tab-orch");
    d.tick().unwrap();
    assert_eq!(row_state(&d).0, "delivered");
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 1);
}

#[test]
fn a_row_whose_task_got_a_newer_result_ends_once_with_an_event() {
    let mut d = dispatcher(vec![]);
    finished_with_message(&d, MESSAGE);
    d.tick().unwrap();
    d.conn
        .execute(
            "UPDATE tasks SET status_message = ?",
            [r#"{"messageId":"m2","role":"agent","parts":[{"text":"again"}]}"#],
        )
        .unwrap();
    age_task(&d, 3);
    make_due_and_old(&d, 1);
    d.tick().unwrap();
    d.tick().unwrap();
    let (status, reason) = row_state(&d);
    assert_eq!(status, "dead");
    assert_eq!(reason.as_deref(), Some("superseded by a newer result"));
    assert_eq!(events(&d, "task-001", "pending_superseded"), 1);
}

#[test]
fn a_row_nobody_took_for_the_maximum_age_ends_with_an_event_and_a_reason() {
    let mut d = dispatcher(vec![]);
    finished_with_message(&d, MESSAGE);
    d.tick().unwrap();
    age_task(&d, 8);
    make_due_and_old(&d, 8);
    d.tick().unwrap();
    d.tick().unwrap();
    let (status, reason) = row_state(&d);
    assert_eq!(status, "dead");
    assert_eq!(
        reason.as_deref(),
        Some("no orchestrator session for 7 days; result stays in the hub")
    );
    assert_eq!(events(&d, "task-001", "pending_expired"), 1);
}

#[test]
fn the_scan_is_bounded_and_oldest_first() {
    let d = dispatcher(vec![]);
    for (i, id) in ["task-aaa1", "task-bbb2", "task-ccc3"]
        .into_iter()
        .enumerate()
    {
        add_task(&d, id, "completed", None, 0);
        d.conn
            .execute(
                "INSERT INTO nudges (key, task_id, context_id, target, kind, status, next_attempt_at, pending_since, created_at, updated_at) VALUES (?, ?, 'ctx', 'orchestrator', 'requester', 'pending', ?, ?, 't', 't')",
                rusqlite::params![
                    format!("{id}:m:requester"),
                    id,
                    DUE,
                    db::iso_ago_ms(((3 - i) as i64) * 1000)
                ],
            )
            .unwrap();
    }
    let rows = d.due_pending_rows(2).unwrap();
    let keys: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(keys, ["task-aaa1:m:requester", "task-bbb2:m:requester"]);
    let all = d.due_pending_rows(PENDING_SCAN_LIMIT).unwrap();
    assert_eq!(
        all.len(),
        3,
        "under the per-tick limit every due row is seen"
    );
}

#[test]
fn the_note_of_an_exhausted_nudge_is_history_only_and_wakes_nobody() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-001", "submitted", None, 0);
    let t = row(&d, "task-001");
    let key = format!("{}:{}:assignee", t.id, status_message_id(&t));
    d.conn
        .execute(
            "INSERT INTO nudges (key, task_id, context_id, target, kind, status, attempts, claimed_by, claim_expires_at, created_at, updated_at) VALUES (?, ?, 'ctx', 'build', 'assignee', 'claimed', 5, 'x', ?, 't', 't')",
            rusqlite::params![key, t.id, DUE],
        )
        .unwrap();
    let before = t.status_message.clone();
    d.nudge(&t, "assignee", "build", Some("/tmp")).unwrap();
    let after = row(&d, "task-001");
    assert_eq!(after.status_message, before, "no new status message");
    assert_eq!(after.state, "submitted");
    assert!(
        after.history.contains("could not be posted"),
        "the note is in the history"
    );
    let nudges: i64 = d
        .conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = 'task-001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(nudges, 1, "the note created no new wake-up");
    assert_eq!(events(&d, "task-001", "message_dropped"), 1);
}
