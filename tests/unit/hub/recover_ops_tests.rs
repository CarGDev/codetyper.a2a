use super::*;
use crate::hub::db::open;

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-recover-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('build','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');",
    )
    .unwrap();
    conn
}

/// A task the dispatcher itself failed with `text`.
fn failed_by_dispatcher(conn: &Connection, id: &str, text: &str) {
    let message = json!({ "messageId": id, "from": "dispatcher", "parts": [{ "text": text }] });
    conn.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, status_message, history, created_at, updated_at, dispatch_attempts)
         VALUES (?, 'c', 'orchestrator', 'build', 'failed', ?, ?, ?, ?, 3)",
        params![id, message.to_string(), json!([message]).to_string(), now(), now()],
    )
    .unwrap();
}

fn state(conn: &Connection, id: &str) -> (String, Option<String>, i64) {
    conn.query_row(
        "SELECT state, not_before, dispatch_attempts FROM tasks WHERE id = ?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

#[test]
fn a_delivery_that_never_reached_anybody_is_retried_later_within_the_budget() {
    let conn = db("dead-letter");
    failed_by_dispatcher(
        &conn,
        "t1",
        "dead_letter: could not deliver to build after 3 delivery attempts",
    );
    let policy = Policy::default();
    assert_eq!(recover_observed(&conn, &policy).unwrap(), 1);
    let (task_state, not_before, attempts) = state(&conn, "t1");
    assert_eq!(
        (task_state.as_str(), attempts),
        ("submitted", 0),
        "reopened with a fresh delivery budget"
    );
    assert!(not_before.unwrap() > now(), "after a wait, not at once");
    assert_eq!(
        recover_observed(&conn, &policy).unwrap(),
        0,
        "one decision per failure"
    );
    assert_eq!(executions::used(&conn, "t1").unwrap(), (1, 0));
    for _ in 0..5 {
        conn.execute("UPDATE tasks SET state='failed', updated_at=?, status_message=json_set(status_message, '$.from', 'dispatcher') WHERE id='t1'", [now()]).unwrap();
        let message = json!({ "from": "dispatcher", "parts": [{ "text": "dead_letter: again" }] });
        conn.execute(
            "UPDATE tasks SET status_message=?, updated_at=? WHERE id='t1'",
            params![message.to_string(), iso_ago_ms(-1000)],
        )
        .unwrap();
        recover_observed(&conn, &policy).unwrap();
    }
    assert_eq!(
        executions::used(&conn, "t1").unwrap().0,
        policy.max_retries,
        "the budget ends it"
    );
    assert_eq!(state(&conn, "t1").0, "failed");
}

#[test]
fn a_silent_worker_or_an_agents_own_failure_text_is_left_with_the_requester() {
    let conn = db("left");
    failed_by_dispatcher(
        &conn,
        "t-lease",
        "lease expired: build did not renew within 60s after one retry.",
    );
    failed_by_dispatcher(&conn, "t-other", "something else went wrong");
    conn.execute("UPDATE tasks SET status_message = json_set(status_message, '$.from', 'build') WHERE id = 't-other'", []).unwrap();
    assert_eq!(
        recover_observed(&conn, &Policy::default()).unwrap(),
        1,
        "only the dispatcher's own message is classified"
    );
    assert_eq!(
        state(&conn, "t-lease").0,
        "failed",
        "a turn that started may have changed things: nothing is retried"
    );
    let why: String = conn
        .query_row(
            "SELECT detail FROM events WHERE kind = 'recovery_decision' AND task_id = 't-lease'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        why.contains("notify_requester") && why.contains("LEASE_EXPIRED"),
        "{why}"
    );
}

#[test]
fn a_reopened_task_keeps_everything_and_a_finished_one_is_never_reopened() {
    let conn = db("reopen");
    failed_by_dispatcher(&conn, "t1", "no_session: could not open a session");
    conn.execute("UPDATE tasks SET artifacts = '[{\"name\":\"partial\"}]', parent_task_id = NULL, from_session = 'ses-o' WHERE id = 't1'", []).unwrap();
    let row = db::task_by_id(&conn, "t1").unwrap().unwrap();
    let request = Reopen {
        to: "build",
        kind: executions::RETRY,
        why: "test",
        by: "orchestrator",
        after_secs: 0,
    };
    reopen(&conn, &row, &request).unwrap();
    let after = db::task_by_id(&conn, "t1").unwrap().unwrap();
    assert_eq!(
        (
            after.from_agent.as_str(),
            after.from_session.as_deref(),
            after.artifacts.as_str()
        ),
        ("orchestrator", Some("ses-o"), "[{\"name\":\"partial\"}]")
    );
    assert_eq!(
        serde_json::from_str::<Value>(&after.history)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2,
        "history grows, nothing is dropped"
    );
    assert!(
        reopen(&conn, &row, &request)
            .unwrap_err()
            .contains("changed while"),
        "a stale read cannot reopen it twice"
    );
    for (to, error) in [
        ("orchestrator", "cannot be the assignee"),
        ("any", "cannot be the assignee"),
    ] {
        assert!(
            reopen(
                &conn,
                &after,
                &Reopen {
                    to,
                    ..Reopen {
                        to: "",
                        kind: executions::REASSIGN,
                        why: "",
                        by: "",
                        after_secs: 0
                    }
                }
            )
            .unwrap_err()
            .contains(error)
        );
    }
    conn.execute("UPDATE tasks SET state = 'completed' WHERE id = 't1'", [])
        .unwrap();
    let finished = db::task_by_id(&conn, "t1").unwrap().unwrap();
    assert!(
        reopen(&conn, &finished, &request)
            .unwrap_err()
            .contains("cannot be retried or reassigned")
    );
}

#[test]
fn acknowledging_marks_the_task_seen_and_its_notifications_received() {
    let conn = db("ack");
    failed_by_dispatcher(&conn, "t1", "x");
    conn.execute("INSERT INTO nudges (key, task_id, context_id, target, kind, status, created_at, updated_at) VALUES ('k', 't1', 'c', 'orchestrator', 'requester', 'delivered', 't', 't')", []).unwrap();
    acknowledge(&conn, "t1", Seen::Read, None).unwrap();
    let (acked, resolved): (Option<String>, Option<String>) = conn
        .query_row("SELECT acknowledged_at, resolved_at FROM nudges", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(acked.is_some() && resolved.is_none());
    acknowledge(&conn, "t1", Seen::Acted, Some("retried")).unwrap();
    let (first, resolution): (Option<String>, Option<String>) = conn
        .query_row("SELECT acknowledged_at, resolution FROM nudges", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(
        (first, resolution.as_deref()),
        (acked, Some("retried")),
        "the first acknowledgment time is kept"
    );
}
