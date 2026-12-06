//! The shared dispatch budget: three attempts per task across deliveries and lease re-dispatches, 5 s then 30 s
//! between delivery attempts, a dead letter the requester decides on, and a budget only the requester can renew.
use super::lease_sweep::tests::{
    EXPIRED, NOW_MS, add_task, events, last_message, requester_nudges, row,
};
use super::requester_tests::{dispatcher, dispatcher_in, register};
use super::*;
use crate::hub::server::Hub;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const DUE: &str = "2000-01-01T00:00:00.000Z";

/// Answers each send from a script (then `Ok(true)`), and counts them.
pub(super) struct Scripted {
    pub(super) sends: Arc<Mutex<u32>>,
    pub(super) script: Arc<Mutex<VecDeque<Result<bool, String>>>>,
    /// Makes opening a session fail with this error.
    pub(super) create_error: Option<String>,
}

impl Backend for Scripted {
    fn name(&self) -> &'static str {
        "opencode"
    }
    fn style(&self) -> backend::Style {
        backend::Style {
            tool_prefix: "a2a_",
            assignee_note: "",
        }
    }
    fn session_state(&self, _id: &str, _dir: &str) -> backend::SessionState {
        backend::SessionState::Usable
    }
    fn create_session(&self, _agent: &str, _dir: &str) -> backend::R<String> {
        if let Some(err) = &self.create_error {
            return Err(err.clone());
        }
        Ok("new-build".to_string())
    }
    fn active_ids(&self) -> backend::R<HashSet<String>> {
        Ok(HashSet::new())
    }
    fn send(
        &self,
        _s: &str,
        _a: &str,
        _d: Option<&str>,
        _t: &str,
        _registration: backend::Registration,
    ) -> backend::R<bool> {
        *self.sends.lock().unwrap() += 1;
        self.script.lock().unwrap().pop_front().unwrap_or(Ok(true))
    }
    fn usage(&self, _session: &str) -> Option<crate::opencode::Usage> {
        None
    }
    fn failure_since(&self, _session: &str, _since_ms: i64) -> Option<String> {
        None
    }
    fn agent_known(&self, _name: &str, _dir: Option<&str>) -> bool {
        true
    }
    fn interrupt(&self, _session: &str) -> backend::R<()> {
        Ok(())
    }
    fn sent_from(&self, session: &str) -> Option<String> {
        Some(session.to_owned())
    }
    fn session_matches(&self, _session: &str, _dir: Option<&str>, _agent: &str) -> bool {
        true
    }
}

pub(super) type Sends = Arc<Mutex<u32>>;

pub(super) fn script_of(
    answers: Vec<Result<bool, String>>,
) -> Arc<Mutex<VecDeque<Result<bool, String>>>> {
    Arc::new(Mutex::new(answers.into()))
}

pub(super) fn scripted(d: &mut Dispatcher, answers: Vec<Result<bool, String>>) -> Sends {
    let sends: Sends = Arc::default();
    d.backends = vec![Box::new(Scripted {
        sends: Arc::clone(&sends),
        script: script_of(answers),
        create_error: None,
    })];
    sends
}

pub(super) fn failing(n: usize) -> Vec<Result<bool, String>> {
    (0..n)
        .map(|_| Err("connection refused".to_string()))
        .collect()
}

pub(super) fn attempts(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT dispatch_attempts FROM tasks WHERE id = ?",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

pub(super) fn set_attempts(d: &Dispatcher, id: &str, n: i64) {
    d.conn
        .execute(
            "UPDATE tasks SET dispatch_attempts = ? WHERE id = ?",
            rusqlite::params![n, id],
        )
        .unwrap();
}

pub(super) fn assignee_nudge(d: &Dispatcher) -> (String, Option<String>, Option<String>) {
    d.conn
        .query_row(
            "SELECT status, last_error, next_attempt_at FROM nudges WHERE kind = 'assignee' OR kind = 'no-session'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

pub(super) fn wait_ms(d: &Dispatcher) -> i64 {
    let next = assignee_nudge(d).2.expect("a retry time");
    db::parse_ms(&next) - db::parse_ms(&db::now())
}

pub(super) fn make_due(d: &Dispatcher) {
    d.conn
        .execute(
            "UPDATE nudges SET next_attempt_at = ? WHERE status = 'pending'",
            [DUE],
        )
        .unwrap();
}

pub(super) fn submitted(d: &Dispatcher) {
    add_task(d, "task-001", "submitted", None, 0);
}

#[test]
fn three_failed_deliveries_wait_5s_then_30s_then_dead_letter_once() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, failing(10));
    submitted(&d);
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 1);
    let wait = wait_ms(&d);
    assert!(
        (3_000..=5_100).contains(&wait),
        "{wait} ms before attempt 2"
    );
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 2);
    let wait = wait_ms(&d);
    assert!(
        (28_000..=30_100).contains(&wait),
        "{wait} ms before attempt 3"
    );
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 3);
    let (status, last_error, _) = assignee_nudge(&d);
    assert_eq!(status, "dead");
    assert_eq!(
        last_error.as_deref(),
        Some("delivery error"),
        "a fixed class, not the raw error"
    );
    let t = row(&d, "task-001");
    assert_eq!(t.state, "input-required");
    let text = last_message(&t);
    assert!(
        text.contains("dead_letter: could not deliver to build after 3 delivery attempts (some may not have been confirmed); last reason: delivery error"),
        "{text}"
    );
    assert!(text.contains("Reply on this task to retry"), "{text}");
    assert!(
        text.contains("\"dispatcherReason\":\"dead-letter\""),
        "{text}"
    );
    assert_eq!(events(&d, "task-001", "dead_letter"), 1);
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(*sends.lock().unwrap(), 3, "never tried a fourth time");
    assert_eq!(events(&d, "task-001", "dead_letter"), 1);
    assert_eq!(
        requester_nudges(&d, "task-001"),
        1,
        "the requester hears of it once"
    );
}

#[test]
fn a_delivery_that_succeeds_on_the_second_attempt_stops_there_and_is_never_resent() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, failing(1));
    submitted(&d);
    d.tick().unwrap();
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 2);
    assert_eq!(assignee_nudge(&d).0, "delivered");
    for _ in 0..3 {
        make_due(&d);
        d.tick().unwrap();
    }
    assert_eq!(*sends.lock().unwrap(), 2);
    assert_eq!(attempts(&d, "task-001"), 2);
}

#[test]
fn two_dispatchers_racing_one_attempt_count_it_once() {
    let dir = std::env::temp_dir().join(format!("a2a-budget-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    {
        let d = dispatcher_in(&dir, vec![]);
        submitted(&d);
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
    assert_eq!(
        attempts(&d, "task-001"),
        1,
        "exactly one claim, one attempt"
    );
    assert_eq!(*sends.lock().unwrap(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_claim_that_cannot_be_recorded_does_not_count_an_attempt() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![]);
    submitted(&d);
    d.conn
        .execute_batch("CREATE TRIGGER no_claims BEFORE INSERT ON nudges BEGIN SELECT RAISE(ABORT, 'no'); END;")
        .unwrap();
    d.tick().unwrap();
    assert_eq!(
        attempts(&d, "task-001"),
        0,
        "increment and claim stand or fall together"
    );
    assert_eq!(*sends.lock().unwrap(), 0);
}

#[test]
fn a_busy_session_is_not_an_attempt() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, vec![Ok(false), Ok(false)]);
    submitted(&d);
    d.tick().unwrap();
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 0);
}

#[test]
fn the_error_text_never_reaches_the_row_or_the_message() {
    let mut d = dispatcher(vec![]);
    scripted(
        &mut d,
        vec![Err("open /Users/me/.secret/token=abc123: denied".into()); 3],
    );
    submitted(&d);
    for _ in 0..3 {
        d.tick().unwrap();
        make_due(&d);
    }
    let (_, last_error, _) = assignee_nudge(&d);
    let text = last_message(&row(&d, "task-001"));
    for seen in [last_error.unwrap_or_default(), text] {
        assert!(
            !seen.contains("secret") && !seen.contains("abc123") && !seen.contains("/Users"),
            "{seen}"
        );
    }
}

#[test]
fn a_task_whose_budget_is_already_spent_is_dead_lettered_without_another_attempt() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![]);
    submitted(&d);
    set_attempts(&d, "task-001", 3);
    d.tick().unwrap();
    assert_eq!(*sends.lock().unwrap(), 0);
    assert_eq!(attempts(&d, "task-001"), 3, "never above the budget");
    assert_eq!(row(&d, "task-001").state, "input-required");
    assert_eq!(events(&d, "task-001", "dead_letter"), 1);
}

pub(super) fn expired(d: &Dispatcher, retried: i64, used: i64) {
    add_task(d, "task-001", "working", Some(EXPIRED), retried);
    set_attempts(d, "task-001", used);
}

#[test]
fn a_lease_redispatch_is_not_a_unit_and_the_delivery_that_follows_is() {
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![]);
    expired(&d, 0, 1); // one delivery attempt so far
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, "task-001").state, "submitted");
    assert_eq!(
        attempts(&d, "task-001"),
        1,
        "the re-dispatch itself spends nothing"
    );
    d.tick().unwrap(); // the delivery that follows
    assert_eq!(attempts(&d, "task-001"), 2);
    assert_eq!(*sends.lock().unwrap(), 1, "one prompt for that delivery");
    d.conn
        .execute(
            "UPDATE tasks SET state='working', lease_expires_at = ? WHERE id = 'task-001'",
            [EXPIRED],
        )
        .unwrap();
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed", "retry once, even though a unit is left");
    assert_eq!(attempts(&d, "task-001"), 2);
    assert!(last_message(&t).contains("lease expired"));
}

#[test]
fn two_deliveries_a_lease_expiry_and_the_redelivery_use_all_three_units_and_send_the_third_prompt()
{
    let mut d = dispatcher(vec![]);
    let sends = scripted(&mut d, vec![]);
    expired(&d, 0, 2);
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(attempts(&d, "task-001"), 2, "still two: nothing was spent");
    d.tick().unwrap();
    assert_eq!(attempts(&d, "task-001"), 3);
    assert_eq!(*sends.lock().unwrap(), 1, "the third prompt IS sent");
    let t = row(&d, "task-001");
    assert_ne!(
        t.state, "input-required",
        "no dead letter for an unsent attempt"
    );
    assert_eq!(events(&d, "task-001", "dead_letter"), 0);
    assert_eq!(assignee_nudge(&d).0, "delivered");
    // and now the budget is really spent: another expiry names it
    d.conn
        .execute(
            "UPDATE tasks SET state='working', lease_expires_at = ? WHERE id = 'task-001'",
            [EXPIRED],
        )
        .unwrap();
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed");
    assert!(last_message(&t).contains("delivery budget exhausted"));
    assert_eq!(attempts(&d, "task-001"), 3, "never above three");
}

#[test]
fn an_expiry_with_the_budget_spent_fails_instead_of_redispatching() {
    let mut d = dispatcher(vec![]);
    expired(&d, 0, 3);
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed");
    assert!(last_message(&t).contains("delivery budget exhausted"));
    assert_eq!(attempts(&d, "task-001"), 3);
}

#[test]
fn only_the_requesters_reply_renews_the_budget() {
    let dir = std::env::temp_dir().join(format!("a2a-budget-reply-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let mut d = dispatcher_in(&dir, vec![]);
    let sends = scripted(&mut d, failing(3));
    submitted(&d);
    for _ in 0..3 {
        d.tick().unwrap();
        make_due(&d);
    }
    assert_eq!(row(&d, "task-001").state, "input-required");
    assert_eq!(attempts(&d, "task-001"), 3);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    // the assignee answering, updating or claiming cannot give itself a new budget
    let as_assignee =
        serde_json::json!({"from": "build", "taskId": "task-001", "text": "retry please"});
    let _ = hub.call("send_message", as_assignee.as_object().unwrap());
    let update = serde_json::json!({"id": "task-001", "agent": "build", "text": "retry", "state": "working"});
    let _ = hub.call("update_task", update.as_object().unwrap());
    assert_eq!(
        attempts(&d, "task-001"),
        3,
        "an agent cannot reset the budget"
    );
    let reply =
        serde_json::json!({"from": "orchestrator", "taskId": "task-001", "text": "try again"});
    hub.call("send_message", reply.as_object().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        attempts(&d, "task-001"),
        0,
        "the requester's reply renews it"
    );
    assert_eq!(row(&d, "task-001").state, "submitted");
    d.tick().unwrap();
    assert_eq!(*sends.lock().unwrap(), 4, "delivered again");
    assert_eq!(attempts(&d, "task-001"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn requester_waits_and_requester_failures_never_touch_the_budget() {
    let mut d = dispatcher(vec![]);
    scripted(&mut d, failing(5));
    add_task(&d, "task-001", "completed", None, 0);
    d.conn
        .execute("UPDATE tasks SET updated_at = ?", [db::now()])
        .unwrap();
    for _ in 0..3 {
        d.tick().unwrap(); // no requester session: the result waits
        make_due(&d);
    }
    register(&d, "orchestrator", "tab-orch");
    for _ in 0..3 {
        d.tick().unwrap(); // a session now, whose delivery fails
        make_due(&d);
    }
    assert_eq!(attempts(&d, "task-001"), 0);
}
