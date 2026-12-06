//! Review fixes of the delivery budget: a lease re-dispatch spends nothing, a busy session backs off and ends, no raw
//! error text leaves the logs, a reclaimed claim counts once, and the retry base is clamped.
use super::super::lease_sweep::tests::{EXPIRED, NOW_MS, add_task, events, last_message, row};
use super::super::requester_tests::{dispatcher, dispatcher_in, register};
use super::super::*;
use super::busy_wait_ms;
use super::delivery_budget_tests::*;
use crate::hub::server::Hub;
use std::sync::Arc;

const SECRET: &str = "open /Users/me/.secret/token=abc123: denied";

fn leaks(text: &str) -> bool {
    ["secret", "abc123", "/Users"]
        .iter()
        .any(|bad| text.contains(bad))
}

fn all_events(d: &Dispatcher) -> String {
    d.conn
        .prepare("SELECT COALESCE(detail, '') FROM events")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
}

fn nudge_texts(d: &Dispatcher) -> String {
    d.conn
        .prepare("SELECT COALESCE(last_error, '') || COALESCE(reason, '') FROM nudges")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_redispatched_tasks_claim_is_counted_once_even_with_two_dispatchers_racing() {
    let dir =
        std::env::temp_dir().join(format!("a2a-budget-redispatch-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    {
        let mut d = dispatcher_in(&dir, vec![]);
        expired(&d, 0, 1);
        d.lease_sweep(NOW_MS).unwrap();
        assert_eq!(attempts(&d, "task-001"), 1);
    }
    let sends: Sends = Arc::default();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (dir, sends, barrier) = (dir.clone(), Arc::clone(&sends), barrier.clone());
            std::thread::spawn(move || {
                let mut d = dispatcher_in(&dir, vec![]);
                d.backends = vec![Box::new(Scripted {
                    sends,
                    script: script_of(vec![]),
                    create_error: None,
                })];
                let t = row(&d, "task-001");
                barrier.wait();
                let _ = d.nudge(&t, "assignee", "build", Some("/tmp"));
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let d = dispatcher_in(&dir, vec![]);
    assert_eq!(attempts(&d, "task-001"), 2, "one claim, one unit");
    assert_eq!(*sends.lock().unwrap(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_claim_that_expired_and_is_reclaimed_counts_once_per_claim() {
    let d = dispatcher(vec![]);
    submitted(&d);
    let t = row(&d, "task-001");
    let key = "task-001:m1:assignee";
    assert!(matches!(
        d.claim_counted(key, &t, "build", "assignee").unwrap(),
        Claim::Won
    ));
    assert_eq!(attempts(&d, "task-001"), 1);
    assert!(
        matches!(
            d.claim_counted(key, &t, "build", "assignee").unwrap(),
            Claim::Lost
        ),
        "a live claim cannot be claimed again"
    );
    assert_eq!(attempts(&d, "task-001"), 1);
    // the claimant died after counting but before sending: the claim runs out and is taken again
    d.conn
        .execute(
            "UPDATE nudges SET claim_expires_at = ?",
            ["2000-01-01T00:00:00.000Z"],
        )
        .unwrap();
    assert!(matches!(
        d.claim_counted(key, &t, "build", "assignee").unwrap(),
        Claim::Won
    ));
    assert_eq!(
        attempts(&d, "task-001"),
        2,
        "one unit per claim, never two for one claim"
    );
}

#[test]
fn the_busy_wait_grows_from_5s_to_a_60s_cap() {
    for (elapsed_ms, wait_ms) in [
        (0, 5_000),
        (4_999, 5_000),
        (5_000, 10_000),
        (15_000, 20_000),
        (35_000, 40_000),
        (75_000, 60_000),
        (10_000_000, 60_000),
    ] {
        assert_eq!(
            busy_wait_ms(elapsed_ms),
            wait_ms,
            "after {elapsed_ms} ms of busy"
        );
    }
}

#[test]
fn a_busy_session_backs_off_writes_one_event_and_never_touches_the_budget() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, vec![Ok(false), Ok(false), Ok(false), Ok(false)]);
    submitted(&d);
    d.tick().unwrap();
    let wait = wait_ms(&d);
    assert!((3_000..=5_100).contains(&wait), "first wait {wait} ms");
    // ticks before the wait is over do nothing at all
    for _ in 0..3 {
        d.tick().unwrap();
    }
    assert_eq!(
        events(&d, "task-001", "nudge_released"),
        1,
        "one busy event, not one per tick"
    );
    for _ in 0..3 {
        make_due(&d);
        d.tick().unwrap();
    }
    assert_eq!(
        events(&d, "task-001", "nudge_released"),
        1,
        "still one event for the whole streak"
    );
    assert_eq!(
        attempts(&d, "task-001"),
        0,
        "a busy release never changes the count"
    );
}

#[test]
fn a_session_busy_for_half_an_hour_ends_as_a_dead_letter_the_requester_decides_on() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![Ok(false), Ok(false)]);
    submitted(&d);
    d.tick().unwrap();
    d.conn
        .execute(
            "UPDATE nudges SET pending_since = ? WHERE kind = 'assignee'",
            [db::iso_ago_ms(31 * 60_000)],
        )
        .unwrap();
    make_due(&d);
    d.tick().unwrap();
    let (status, last_error, _) = assignee_nudge(&d);
    assert_eq!(
        (status.as_str(), last_error.as_deref()),
        ("dead", Some("session busy"))
    );
    let t = row(&d, "task-001");
    assert_eq!(t.state, "input-required");
    assert!(
        last_message(&t).contains("session busy"),
        "{}",
        last_message(&t)
    );
    assert_eq!(events(&d, "task-001", "dead_letter"), 1);
    assert_eq!(*sends.lock().unwrap(), 2);
    d.tick().unwrap();
    assert_eq!(*sends.lock().unwrap(), 2, "it does not loop on");
    assert_eq!(
        crate::launcher::pending_status::block(&d.conn)["delivery_retries"],
        0,
        "a finished busy streak is not 'retries in progress'"
    );
}

#[test]
fn a_streak_in_progress_shows_as_one_delivery_retry() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, vec![Ok(false)]);
    submitted(&d);
    d.tick().unwrap();
    assert_eq!(
        crate::launcher::pending_status::block(&d.conn)["delivery_retries"],
        1
    );
}

#[test]
fn no_raw_error_text_reaches_events_messages_or_rows_when_a_session_cannot_be_opened() {
    let mut d = dispatcher(vec![]);
    let sends: Sends = Arc::default();
    d.backends = vec![Box::new(Scripted {
        sends: Arc::clone(&sends),
        script: script_of(vec![]),
        create_error: Some(SECRET.to_string()),
    })];
    submitted(&d);
    d.tick().unwrap();
    d.tick().unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "input-required", "the requester is told");
    assert!(!leaks(&last_message(&t)), "{}", last_message(&t));
    assert!(!leaks(&all_events(&d)), "{}", all_events(&d));
    assert!(!leaks(&nudge_texts(&d)), "{}", nudge_texts(&d));
}

#[test]
fn no_raw_error_text_reaches_events_or_rows_when_a_requester_delivery_fails() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    scripted(&mut d, (0..10).map(|_| Err(SECRET.to_string())).collect());
    register(&d, "orchestrator", "tab-orch");
    add_task(&d, "task-001", "completed", None, 0);
    d.conn
        .execute("UPDATE tasks SET updated_at = ?", [db::now()])
        .unwrap();
    for _ in 0..8 {
        d.tick().unwrap();
        make_due(&d);
    }
    assert!(!leaks(&all_events(&d)), "{}", all_events(&d));
    assert!(!leaks(&nudge_texts(&d)), "{}", nudge_texts(&d));
    assert!(!leaks(&last_message(&row(&d, "task-001"))));
}

#[test]
fn the_dead_letter_event_is_written_even_when_the_message_cannot_be_posted() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, vec![]);
    submitted(&d);
    set_attempts(&d, "task-001", 3);
    d.conn
        .execute("UPDATE tasks SET history = '{}' WHERE id = 'task-001'", [])
        .unwrap();
    for _ in 0..8 {
        d.conn
            .execute(
                "UPDATE nudges SET claim_expires_at = '2000-01-01T00:00:00.000Z'",
                [],
            )
            .unwrap();
        let _ = d.tick();
    }
    assert_eq!(
        events(&d, "task-001", "dead_letter"),
        1,
        "once, however often it is retried"
    );
    assert_eq!(assignee_nudge(&d).0, "dead", "ended by the claim limit");
    assert!(events(&d, "task-001", "message_dropped") >= 1);
    assert_eq!(
        row(&d, "task-001").state,
        "submitted",
        "the message really was not posted"
    );
}

#[test]
fn the_retry_base_is_clamped_and_time_arithmetic_never_panics() {
    assert_eq!(clamp_retry_base(0), 0, "0 stays allowed for tests");
    assert_eq!(clamp_retry_base(5_000), 5_000);
    assert_eq!(clamp_retry_base(u64::MAX), MAX_RETRY_BASE_MS);
    assert!(retry_delay_ms(1, u64::MAX) <= MAX_RETRY_BASE_MS as i64);
    assert!(retry_delay_ms(i64::MAX, u64::MAX) > 0);
    for ms in [i64::MAX, i64::MIN, 0, -1, 4_000_000_000_000_000] {
        assert!(!nudges::iso_after_ms(ms).is_empty(), "{ms}");
    }
}

#[test]
fn a_huge_retry_base_cannot_push_the_next_attempt_out_of_range() {
    let mut d = dispatcher(vec![]);
    d.cfg.retry_base_ms = u64::MAX;
    scripted(&mut d, failing(3));
    submitted(&d);
    d.tick().unwrap();
    let wait = wait_ms(&d);
    assert!(
        wait > 0 && wait <= (MAX_RETRY_BASE_MS as i64) + 1_000,
        "{wait}"
    );
}

#[test]
fn a_lease_that_expires_with_the_budget_spent_fails_and_sends_nothing() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![]);
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    set_attempts(&d, "task-001", 3);
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, "task-001").state, "failed");
    assert_eq!(*sends.lock().unwrap(), 0);
}

fn busy_events(d: &Dispatcher, id: &str, agent: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE task_id = ? AND kind = 'nudge_released' AND detail = 'busy' AND agent = ?",
            [id, agent],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn a_busy_streak_row_whose_dead_letter_cannot_be_posted_is_ended_by_the_streak_age() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, (0..30).map(|_| Ok(false)).collect());
    submitted(&d);
    d.tick().unwrap(); // the streak starts
    d.conn
        .execute("UPDATE tasks SET history = '{}' WHERE id = 'task-001'", [])
        .unwrap();
    d.conn
        .execute(
            "UPDATE nudges SET pending_since = ? WHERE kind = 'assignee'",
            [db::iso_ago_ms(31 * 60_000)],
        )
        .unwrap();
    for _ in 0..4 {
        d.conn
            .execute("UPDATE nudges SET status = 'claimed', claim_expires_at = '2000-01-01T00:00:00.000Z'", [])
            .unwrap();
        let _ = d.tick(); // the dead letter cannot be posted: the row is reclaimed
    }
    assert_eq!(assignee_nudge(&d).0, "claimed", "still being retried");
    d.conn
        .execute(
            "UPDATE nudges SET pending_since = ?",
            [db::iso_ago_ms(40 * 60_000)],
        )
        .unwrap();
    d.conn
        .execute(
            "UPDATE nudges SET status = 'claimed', claim_expires_at = '2000-01-01T00:00:00.000Z'",
            [],
        )
        .unwrap();
    let _ = d.tick();
    assert_eq!(
        assignee_nudge(&d).0,
        "dead",
        "a streak row cannot be reclaimed for ever"
    );
    assert!(events(&d, "task-001", "message_dropped") >= 1);
}

#[test]
fn a_busy_requester_nudge_backs_off_and_writes_one_event() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    scripted(&mut d, (0..20).map(|_| Ok(false)).collect());
    register(&d, "orchestrator", "tab-orch");
    add_task(&d, "task-001", "completed", None, 0);
    d.conn
        .execute("UPDATE tasks SET updated_at = ?", [db::now()])
        .unwrap();
    d.tick().unwrap();
    let claimed = events(&d, "task-001", "nudge_claimed");
    for _ in 0..5 {
        d.tick().unwrap(); // not due yet: nothing is claimed or written
    }
    assert_eq!(
        events(&d, "task-001", "nudge_claimed"),
        claimed,
        "no claim per tick"
    );
    assert_eq!(busy_events(&d, "task-001", "orchestrator"), 1);
    // the wait grows with the streak: 20 s into it the next wait is 20 s
    d.conn
        .execute(
            "UPDATE nudges SET created_at = ?, next_attempt_at = ? WHERE kind = 'requester'",
            [
                db::iso_ago_ms(20_000),
                "2000-01-01T00:00:00.000Z".to_string(),
            ],
        )
        .unwrap();
    d.tick().unwrap();
    let next: String = d
        .conn
        .query_row(
            "SELECT next_attempt_at FROM nudges WHERE kind = 'requester'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let wait = db::parse_ms(&next) - db::parse_ms(&db::now());
    assert!((19_000..=20_100).contains(&wait), "{wait} ms");
    assert_eq!(
        busy_events(&d, "task-001", "orchestrator"),
        1,
        "one event per 10 minutes"
    );
    assert_eq!(
        events(&d, "task-001", "nudge_dead"),
        0,
        "no give-up for a requester wake"
    );
}

#[test]
fn a_requesters_busy_event_does_not_hide_the_assignees() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    scripted(&mut d, vec![Ok(false), Ok(false)]);
    register(&d, "orchestrator", "tab-orch");
    add_task(&d, "task-001", "completed", None, 0);
    d.conn
        .execute("UPDATE tasks SET updated_at = ?", [db::now()])
        .unwrap();
    d.tick().unwrap(); // the requester's wake finds its session busy
    assert_eq!(busy_events(&d, "task-001", "orchestrator"), 1);
    // the requester answers: the task goes back to the assignee, whose session is busy too
    d.conn
        .execute(
            "UPDATE tasks SET state = 'submitted', claimed_by = NULL, status_message = ?, updated_at = ? WHERE id = 'task-001'",
            [r#"{"messageId":"m-reply","role":"user","parts":[{"text":"again"}]}"#.to_string(), db::now()],
        )
        .unwrap();
    d.tick().unwrap();
    assert_eq!(
        busy_events(&d, "task-001", "build"),
        1,
        "its own event, not suppressed"
    );
}

#[test]
fn the_one_lease_retry_is_for_the_whole_task_and_a_requester_reply_does_not_renew_it() {
    let dir = std::env::temp_dir().join(format!("a2a-budget-lease-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let mut d = dispatcher_in(&dir, vec![]);
    add_task(&d, "task-001", "input-required", None, 1); // already used its lease retry
    d.conn
        .execute(
            "UPDATE tasks SET claimed_by = NULL WHERE id = 'task-001'",
            [],
        )
        .unwrap();
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    let reply = serde_json::json!({"from": "orchestrator", "taskId": "task-001", "text": "go on"});
    hub.call("send_message", reply.as_object().unwrap())
        .unwrap()
        .unwrap();
    let claim = serde_json::json!({"id": "task-001", "agent": "build"});
    hub.call("claim_task", claim.as_object().unwrap())
        .unwrap()
        .unwrap();
    let retried: i64 = d
        .conn
        .query_row(
            "SELECT lease_retried FROM tasks WHERE id = 'task-001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        retried, 1,
        "a reply renews the delivery budget, not the lease retry"
    );
    d.conn
        .execute(
            "UPDATE tasks SET lease_expires_at = ? WHERE id = 'task-001'",
            [EXPIRED],
        )
        .unwrap();
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed", "the next expiry fails at once");
    assert!(last_message(&t).contains("lease expired"));
    let _ = std::fs::remove_dir_all(&dir);
}
