use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::requester_tests::dispatcher;
use super::*;

const LONG_AGO: &str = "2000-01-01T00:00:00.000Z";

fn delivered_result(d: &Dispatcher, id: &str) -> String {
    add_task(d, id, "completed", None, 0);
    let key = format!("{id}:{}:requester", status_message_id(&row(d, id)));
    d.conn.execute(
        "INSERT INTO nudges (key, task_id, context_id, target, kind, status, delivered_at, created_at, updated_at)
         VALUES (?, ?, 'ctx', 'orchestrator', 'requester', 'delivered', ?, ?, ?)",
        params![key, id, LONG_AGO, LONG_AGO, LONG_AGO],
    ).unwrap();
    key
}

fn nudge(d: &Dispatcher, key: &str) -> (String, i64) {
    d.conn
        .query_row(
            "SELECT status, reminders FROM nudges WHERE key = ?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn an_unacknowledged_result_is_sent_again_a_bounded_number_of_times() {
    let mut d = dispatcher(vec![]);
    let key = delivered_result(&d, "task-ack");
    for round in 1..=DEFAULT_ACK_REMINDERS {
        d.remind_unacknowledged().unwrap();
        assert_eq!(
            nudge(&d, &key),
            ("pending".to_string(), round),
            "released for one more delivery"
        );
        d.conn
            .execute(
                "UPDATE nudges SET status = 'delivered', delivered_at = ? WHERE key = ?",
                params![LONG_AGO, key],
            )
            .unwrap();
    }
    d.remind_unacknowledged().unwrap();
    d.remind_unacknowledged().unwrap();
    assert_eq!(
        nudge(&d, &key).0,
        "delivered",
        "no reminder after the last one"
    );
    assert_eq!(
        events(&d, "task-ack", "notification_reminder"),
        DEFAULT_ACK_REMINDERS
    );
    assert_eq!(
        events(&d, "task-ack", "notification_unacknowledged"),
        1,
        "said once, and the result stays in the inbox"
    );
}

#[test]
fn an_acknowledged_fresh_or_outdated_notification_is_never_sent_again() {
    let mut d = dispatcher(vec![]);
    let acknowledged = delivered_result(&d, "task-acked");
    crate::hub::recover_ops::acknowledge(
        &d.conn,
        "task-acked",
        crate::hub::recover_ops::Seen::Read,
        None,
    )
    .unwrap();
    let fresh = delivered_result(&d, "task-fresh");
    d.conn
        .execute(
            "UPDATE nudges SET delivered_at = ? WHERE key = ?",
            params![now(), fresh],
        )
        .unwrap();
    let outdated = delivered_result(&d, "task-old");
    d.conn
        .execute(
            "UPDATE nudges SET key = 'task-old:an-earlier-message:requester' WHERE key = ?",
            [&outdated],
        )
        .unwrap();
    d.remind_unacknowledged().unwrap();
    for key in [
        acknowledged.as_str(),
        fresh.as_str(),
        "task-old:an-earlier-message:requester",
    ] {
        assert_eq!(nudge(&d, key), ("delivered".to_string(), 0), "{key}");
    }
}

#[test]
fn a_handover_binds_the_execution_and_settles_an_answered_question() {
    let d = dispatcher(vec![]);
    add_task(&d, "task-h", "submitted", None, 0);
    d.conn.execute("INSERT INTO task_questions (task_id, context_id, asked_by, question, state, answer, asked_at) VALUES ('task-h', 'ctx', 'build', 'q?', 'answered', 'a', 't')", []).unwrap();
    d.note_handover(&row(&d, "task-h"), "ses-1", "opencode");
    let bound: String = d
        .conn
        .query_row(
            "SELECT session_id FROM task_executions WHERE task_id = 'task-h'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bound, "ses-1");
    let resolution: String = d
        .conn
        .query_row(
            "SELECT resolution FROM task_questions WHERE task_id = 'task-h'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        resolution, "delivered",
        "answered is not resolved until the answer reached the asker"
    );
    assert_eq!(events(&d, "task-h", "question_resolved"), 1);
}

#[test]
fn the_facts_of_a_prompt_come_from_the_hubs_tables() {
    let d = dispatcher(vec![]);
    add_task(&d, "task-f", "failed", None, 0);
    let message = json!({ "messageId": "m", "from": "dispatcher", "parts": [{ "text": "dead_letter: could not deliver" }] });
    d.conn
        .execute(
            "UPDATE tasks SET status_message = ? WHERE id = 'task-f'",
            [message.to_string()],
        )
        .unwrap();
    let facts = d.event_facts(&row(&d, "task-f"));
    assert_eq!(facts.failure_code.as_deref(), Some("SESSION_DISCONNECTED"));
    assert_eq!(
        (
            facts.attempt,
            facts.can_retry,
            facts.can_reassign,
            facts.checkpoint
        ),
        (1, true, true, false)
    );
    let retry = json!({ "messageId": "m2", "from": "dispatcher", "parts": [{ "text": "lease expired: build did not renew within 60s; the task is sent to it once more." }] });
    d.conn
        .execute(
            "UPDATE tasks SET state = 'submitted', status_message = ? WHERE id = 'task-f'",
            [retry.to_string()],
        )
        .unwrap();
    assert!(
        d.event_facts(&row(&d, "task-f")).checkpoint,
        "a silent turn is followed by a checkpoint"
    );
    let forged = json!({ "messageId": "m3", "from": "build", "parts": [{ "text": "lease expired: pretend" }] });
    d.conn
        .execute(
            "UPDATE tasks SET status_message = ? WHERE id = 'task-f'",
            [forged.to_string()],
        )
        .unwrap();
    assert!(
        !d.event_facts(&row(&d, "task-f")).checkpoint,
        "an agent's own message is never read as the dispatcher's"
    );
}

#[test]
fn a_retry_that_must_wait_is_not_delivered_before_its_time() {
    let mut d = dispatcher(vec![("build", "ses_b")]);
    add_task(&d, "task-wait", "submitted", None, 0);
    d.conn.execute("UPDATE tasks SET claimed_by = NULL, not_before = '2099-01-01T00:00:00.000Z' WHERE id = 'task-wait'", []).unwrap();
    d.tick().unwrap();
    let nudges: i64 = d
        .conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = 'task-wait'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(nudges, 0, "the backoff is the hub's, not the model's");
    d.conn
        .execute(
            "UPDATE tasks SET not_before = ? WHERE id = 'task-wait'",
            [LONG_AGO],
        )
        .unwrap();
    d.tick().unwrap();
    let nudges: i64 = d
        .conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = 'task-wait'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(nudges, 1);
}

#[test]
fn a_result_that_finished_while_no_dispatcher_ran_is_still_delivered_after_a_restart() {
    let d = dispatcher(vec![]);
    for id in ["task-unread", "task-read", "task-ancient"] {
        add_task(&d, id, "completed", None, 0);
    }
    let fresh = now();
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?1 WHERE id IN ('task-unread', 'task-read')",
            [&fresh],
        )
        .unwrap();
    d.conn
        .execute(
            "UPDATE tasks SET requester_seen_at = ?1 WHERE id = 'task-read'",
            [&fresh],
        )
        .unwrap();
    d.baseline().unwrap();
    let handled = |id: &str| -> i64 {
        d.conn
            .query_row(
                "SELECT COUNT(*) FROM nudges WHERE task_id = ? AND kind = 'baseline'",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(
        handled("task-unread"),
        0,
        "unread and recent: the requester is still woken for it"
    );
    assert_eq!(handled("task-read"), 1, "already read: never sent again");
    assert_eq!(handled("task-ancient"), 1, "old results never wake anyone");
}

fn open_question(d: &Dispatcher, task: &str, asked_at: &str) -> i64 {
    add_task(d, task, "input-required", None, 0);
    d.conn.execute("INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at, authority) VALUES (?, 'ctx', 'build', 'A or B?', ?, 'requester')", params![task, asked_at]).unwrap();
    d.conn.last_insert_rowid()
}

#[test]
fn an_unanswered_question_is_escalated_to_the_user_once_and_its_requester_is_woken_again() {
    let mut d = dispatcher(vec![]);
    let old = open_question(&d, "task-old-q", LONG_AGO);
    let fresh = open_question(&d, "task-new-q", &now());
    let key = format!(
        "task-old-q:{}:requester",
        status_message_id(&row(&d, "task-old-q"))
    );
    d.conn.execute("INSERT INTO nudges (key, task_id, context_id, target, kind, status, delivered_at, created_at, updated_at) VALUES (?, 'task-old-q', 'ctx', 'orchestrator', 'requester', 'delivered', ?, ?, ?)", params![key, LONG_AGO, LONG_AGO, LONG_AGO]).unwrap();
    d.follow_up_questions().unwrap();
    d.follow_up_questions().unwrap();
    let authority = |id: i64| -> String {
        d.conn
            .query_row(
                "SELECT authority FROM task_questions WHERE id = ?",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(
        (authority(old).as_str(), authority(fresh).as_str()),
        ("human", "requester")
    );
    assert_eq!(
        events(&d, "task-old-q", "question_escalated"),
        1,
        "escalated once, not every tick"
    );
    assert_eq!(
        nudge(&d, &key).0,
        "pending",
        "the requester hears that the user must decide now"
    );
    assert_eq!(
        row(&d, "task-old-q").state,
        "input-required",
        "escalating does not end the wait"
    );
}

#[test]
fn a_question_past_its_own_deadline_expires_and_its_task_fails_saying_so() {
    let mut d = dispatcher(vec![]);
    let expired = open_question(&d, "task-exp", &now());
    d.conn
        .execute(
            "UPDATE task_questions SET expires_at = ? WHERE id = ?",
            params![LONG_AGO, expired],
        )
        .unwrap();
    let waiting = open_question(&d, "task-wait-q", &now());
    d.follow_up_questions().unwrap();
    let failed = row(&d, "task-exp");
    assert_eq!(failed.state, "failed");
    assert!(failed.status_message.unwrap().contains("question_expired"));
    let (state, resolution): (String, String) = d
        .conn
        .query_row(
            "SELECT state, resolution FROM task_questions WHERE id = ?",
            [expired],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((state.as_str(), resolution.as_str()), ("closed", "expired"));
    assert_eq!(
        d.event_facts(&row(&d, "task-exp")).failure_code.as_deref(),
        Some("USER_DECISION_REQUIRED")
    );
    assert_eq!(
        row(&d, "task-wait-q").state,
        "input-required",
        "without a deadline a question waits as long as it takes"
    );
    let still: String = d
        .conn
        .query_row(
            "SELECT state FROM task_questions WHERE id = ?",
            [waiting],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(still, "open");
}
