//! A result for a requester with no session stays pending, is retried with backoff and is delivered exactly once.
use super::super::lease_sweep::tests::{LIVE, add_task, events, requester_nudges, row};
use super::super::pending::{GiveUpReason, HoldReason, Step, backoff_ms};
use super::super::requester_tests::{dispatcher, dispatcher_in, register};
use super::super::*;
use super::{Outcome, outcome_for};
use crate::hub::server::Hub;

const DUE: &str = "2000-01-01T00:00:00.000Z";

fn nudge_cols(d: &Dispatcher) -> (String, Option<String>, Option<String>, i64, Option<String>) {
    d.conn
        .query_row(
            "SELECT status, pending_since, reason, attempts, next_attempt_at FROM nudges WHERE key LIKE '%:requester'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
}

fn make_due(d: &Dispatcher) {
    d.conn
        .execute("UPDATE nudges SET next_attempt_at = ?", [DUE])
        .unwrap();
}

fn notes(d: &Dispatcher, id: &str) -> usize {
    let t = row(d, id);
    serde_json::from_str::<Value>(&t.history)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["dispatcherReason"] == "pending-requester" && m["from"] == "dispatcher")
        .count()
}

fn finished(d: &Dispatcher) {
    add_task(d, "task-001", "completed", None, 0);
    d.conn
        .execute("UPDATE tasks SET updated_at = ?", [db::now()])
        .unwrap();
}

#[test]
fn a_missing_requester_session_leaves_the_result_pending_with_one_note() {
    let mut d = dispatcher(vec![]);
    finished(&d);
    let before = row(&d, "task-001").status_message;
    d.tick().unwrap();
    let (status, since, reason, attempts, next) = nudge_cols(&d);
    assert_eq!(status, "pending", "not dead");
    assert!(since.is_some(), "pending_since is set");
    assert_eq!(reason.as_deref(), Some("reopen disabled"));
    assert_eq!(attempts, 1);
    let wait = db::parse_ms(&next.unwrap()) - db::parse_ms(&db::now());
    assert!(
        (10_000..=15_500).contains(&wait),
        "first backoff is 15 s: {wait}"
    );
    assert_eq!(notes(&d, "task-001"), 1, "the requester can see it");
    assert_eq!(
        row(&d, "task-001").status_message,
        before,
        "the note is not a new status message, so it is not a new wake-up"
    );
    d.tick().unwrap();
    assert_eq!(
        notes(&d, "task-001"),
        1,
        "a row that is not due is untouched"
    );
    assert_eq!(nudge_cols(&d).3, 1);
    assert_eq!(requester_nudges(&d, "task-001"), 1);
}

#[test]
fn a_session_that_appears_later_gets_the_result_exactly_once() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    finished(&d);
    d.tick().unwrap();
    assert_eq!(nudge_cols(&d).0, "pending");
    register(&d, "orchestrator", "tab-orch");
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(nudge_cols(&d).0, "delivered");
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 1);
    make_due(&d);
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 1, "never again");
    assert_eq!(notes(&d, "task-001"), 1);
}

#[test]
fn two_dispatchers_racing_for_a_due_row_deliver_it_once() {
    let dir = std::env::temp_dir().join(format!("a2a-pending-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    {
        let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
        finished(&d);
        d.tick().unwrap();
        register(&d, "orchestrator", "tab-orch");
        make_due(&d);
    }
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (dir, barrier) = (dir.clone(), barrier.clone());
            std::thread::spawn(move || {
                let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
                barrier.wait();
                d.tick().unwrap();
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let d = dispatcher_in(&dir, vec![]);
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 1);
    assert_eq!(nudge_cols(&d).0, "delivered");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_retry_delay_follows_the_backoff_table() {
    let mut d = dispatcher(vec![]);
    finished(&d);
    d.tick().unwrap();
    for misses in 1..=3_u32 {
        make_due(&d);
        d.tick().unwrap();
        let (_, _, _, attempts, next) = nudge_cols(&d);
        assert_eq!(attempts, i64::from(misses) + 1);
        let wait = db::parse_ms(&next.unwrap()) - db::parse_ms(&db::now());
        let want = backoff_ms(misses) as i64;
        assert!(
            (want - 5_000..=want + 500).contains(&wait),
            "miss {misses}: {wait} vs {want}"
        );
    }
}

#[test]
fn two_requester_sessions_hold_the_result() {
    let mut d = dispatcher(vec![]);
    finished(&d);
    register(&d, "orchestrator", "tab-a");
    register(&d, "orchestrator", "tab-b");
    d.tick().unwrap();
    let (status, _, reason, _, _) = nudge_cols(&d);
    assert_eq!(status, "pending");
    assert_eq!(reason.as_deref(), Some("two requester sessions"));
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 0);
}

#[test]
fn a_hop_capped_context_sends_nothing_and_leaves_a_pending_row_alone() {
    let mut d = dispatcher(vec![]);
    finished(&d);
    d.tick().unwrap();
    d.cfg.max_hops = 0;
    register(&d, "orchestrator", "tab-orch");
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 0);
    assert_eq!(nudge_cols(&d).0, "pending");
    assert_eq!(
        nudge_cols(&d).2.as_deref(),
        Some("hop cap"),
        "held, with the reason"
    );
    d.cfg.max_hops = 1000;
    make_due(&d); // a held row waits out its backoff
    d.tick().unwrap();
    assert_eq!(
        nudge_cols(&d).0,
        "delivered",
        "delivered once the cap is lifted"
    );
}

#[test]
fn an_assignee_failure_for_a_dead_requester_goes_the_same_pending_way() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-001", "submitted", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET directory = '/no/such/folder', claimed_by = NULL WHERE id = 'task-001'",
            [],
        )
        .unwrap();
    d.tick().unwrap();
    assert_eq!(row(&d, "task-001").state, "failed");
    assert_eq!(nudge_cols(&d).0, "pending");
    assert_eq!(notes(&d, "task-001"), 1);
}

#[test]
fn pending_rows_survive_a_dispatcher_restart() {
    let dir = std::env::temp_dir().join(format!("a2a-pending-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    {
        let mut d = dispatcher_in(&dir, vec![]);
        finished(&d);
        d.tick().unwrap();
    }
    let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
    register(&d, "orchestrator", "tab-orch");
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(nudge_cols(&d).0, "delivered");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wording_an_assignee_writes_neither_creates_nor_skips_the_pending_state() {
    let dir = std::env::temp_dir().join(format!("a2a-pending-forge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let mut d = dispatcher_in(&dir, vec![]);
    add_task(&d, "task-001", "working", Some(LIVE), 0);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    let args = json!({
        "id": "task-001", "agent": "build", "state": "completed",
        "text": "result is waiting for an orchestrator session",
        "data": {"from": "dispatcher", "dispatcherReason": "pending-requester"},
    });
    hub.call("update_task", args.as_object().unwrap())
        .unwrap()
        .unwrap();
    d.tick().unwrap();
    assert_eq!(nudge_cols(&d).0, "pending");
    assert_eq!(
        notes(&d, "task-001"),
        1,
        "only the dispatcher's own note counts"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_valid_session_is_delivered_as_before_with_no_pending_trace() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    register(&d, "orchestrator", "tab-orch");
    finished(&d);
    d.tick().unwrap();
    let (status, since, reason, attempts, _) = nudge_cols(&d);
    assert_eq!(
        (status.as_str(), since, reason, attempts),
        ("delivered", None, None, 1)
    );
    assert_eq!(notes(&d, "task-001"), 0);
}

#[test]
fn the_rules_map_to_a_parked_row_or_a_give_up() {
    use Outcome::{GiveUp, Park};
    assert_eq!(outcome_for(Step::Reopen), Outcome::Reopen);
    assert_eq!(
        outcome_for(Step::Hold(HoldReason::TwoRequesterSessions)),
        Park {
            reason: "two requester sessions"
        }
    );
    assert_eq!(
        outcome_for(Step::Hold(HoldReason::HopCap)),
        Park { reason: "hop cap" }
    );
    assert_eq!(
        outcome_for(Step::GiveUp(GiveUpReason::ReopenProducedNoSession)),
        GiveUp {
            reason: "reopen did not produce a session"
        }
    );
}
