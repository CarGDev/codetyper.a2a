//! Releasing tasks whose dependencies are done, and failing the ones whose dependencies can never be: exactly once,
//! with an event for every outcome, never from message text.
use super::lease_sweep::tests::{EXPIRED, add_task, events, last_message, requester_nudges, row};
use super::release::release_ready;
use super::requester_tests::{dispatcher, dispatcher_in};
use super::*;
use crate::hub::server::Hub;

fn wait_on(d: &Dispatcher, id: &str, deps: &[&str]) {
    for dep in deps {
        d.conn
            .execute(
                "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, ?, 't')",
                [id, dep],
            )
            .unwrap();
    }
}

/// A submitted, unreleased task waiting for `deps` (which must exist).
fn blocked(d: &Dispatcher, id: &str, deps: &[&str]) {
    add_task(d, id, "submitted", None, 0);
    d.conn
        .execute("UPDATE tasks SET claimed_by = NULL WHERE id = ?", [id])
        .unwrap();
    wait_on(d, id, deps);
}

fn dep(d: &Dispatcher, id: &str, state: &str) {
    add_task(d, id, state, None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET released_at = created_at WHERE id = ?",
            [id],
        )
        .unwrap();
}

fn released(d: &Dispatcher, id: &str) -> bool {
    d.conn
        .query_row("SELECT released_at FROM tasks WHERE id = ?", [id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .unwrap()
        .is_some()
}

fn assignee_nudges(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = ? AND kind = 'assignee'",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

fn set_state(d: &Dispatcher, id: &str, state: &str) {
    d.conn
        .execute("UPDATE tasks SET state = ? WHERE id = ?", [state, id])
        .unwrap();
}

#[test]
fn a_completed_dependency_releases_the_dependent_exactly_once() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    blocked(&d, "task-0001", &["dep-00001"]);
    d.tick().unwrap();
    assert!(released(&d, "task-0001"));
    assert_eq!(events(&d, "task-0001", "dep_released"), 1);
    assert_eq!(
        assignee_nudges(&d, "task-0001"),
        1,
        "woken in the same tick"
    );
    let version = row(&d, "task-0001").version;
    d.tick().unwrap();
    assert_eq!(events(&d, "task-0001", "dep_released"), 1);
    assert_eq!(assignee_nudges(&d, "task-0001"), 1);
    assert_eq!(
        row(&d, "task-0001").version,
        version,
        "nothing touched again"
    );
}

#[test]
fn a_task_waits_for_every_dependency() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    dep(&d, "dep-00002", "working");
    blocked(&d, "task-0001", &["dep-00001", "dep-00002"]);
    d.tick().unwrap();
    assert!(!released(&d, "task-0001"));
    assert_eq!(assignee_nudges(&d, "task-0001"), 0);
    set_state(&d, "dep-00002", "completed");
    d.tick().unwrap();
    assert!(released(&d, "task-0001"));
}

#[test]
fn a_diamond_is_released_in_waves() {
    let mut d = dispatcher(vec![]);
    dep(&d, "task-aaaa", "working");
    blocked(&d, "task-bbbb", &["task-aaaa"]);
    blocked(&d, "task-cccc", &["task-aaaa"]);
    blocked(&d, "task-dddd", &["task-bbbb", "task-cccc"]);
    d.tick().unwrap();
    assert!(!released(&d, "task-bbbb") && !released(&d, "task-dddd"));
    set_state(&d, "task-aaaa", "completed");
    d.tick().unwrap();
    assert!(released(&d, "task-bbbb") && released(&d, "task-cccc"));
    assert!(!released(&d, "task-dddd"), "B and C are released, not done");
    set_state(&d, "task-bbbb", "completed");
    d.tick().unwrap();
    assert!(!released(&d, "task-dddd"), "still waits for C");
    set_state(&d, "task-cccc", "completed");
    d.tick().unwrap();
    assert!(released(&d, "task-dddd"));
}

#[test]
fn independent_tasks_are_released_in_the_same_tick() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    for n in 0..5 {
        blocked(&d, &format!("task-000{n}"), &["dep-00001"]);
    }
    d.tick().unwrap();
    for n in 0..5 {
        assert!(released(&d, &format!("task-000{n}")));
    }
}

#[test]
fn two_dispatchers_attempting_every_row_at_the_same_moment_release_each_task_once() {
    let dir = std::env::temp_dir().join(format!("a2a-release-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    {
        let d = dispatcher_in(&dir, vec![]);
        dep(&d, "dep-00001", "completed");
        for n in 0..20 {
            blocked(&d, &format!("task-{n:04}"), &["dep-00001"]);
        }
    }
    // a start gate before every row: both threads have read the whole list and attempt each row together
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (dir, gate) = (dir.clone(), gate.clone());
            std::thread::spawn(move || {
                let conn = db::open(&dir.join("hub.db")).unwrap();
                super::release::inject::GATE.with(|g| *g.borrow_mut() = Some(gate));
                let released = release_ready(&conn, &db::now()).unwrap();
                (
                    released,
                    super::release::inject::GATE_HITS.with(|h| h.get()),
                )
            })
        })
        .collect();
    let results: Vec<(usize, usize)> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(
        results.iter().map(|r| r.0).sum::<usize>(),
        20,
        "every task has exactly one winner"
    );
    assert!(
        results.iter().all(|r| r.1 == 20),
        "both threads attempted every row: {results:?}"
    );
    let d = dispatcher_in(&dir, vec![]);
    for n in 0..20 {
        assert_eq!(events(&d, &format!("task-{n:04}"), "dep_released"), 1);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_waiting_task_whose_dependency_rows_are_all_gone_is_released_explicitly() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "working");
    blocked(&d, "task-0001", &["dep-00001"]);
    d.conn
        .execute("DELETE FROM tasks WHERE id = 'dep-00001'", [])
        .unwrap(); // cascades the dependency row
    d.tick().unwrap();
    assert!(released(&d, "task-0001"));
    let detail: String = d
        .conn
        .query_row(
            "SELECT detail FROM events WHERE task_id = 'task-0001' AND kind = 'dep_released'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(detail, "no dependencies left");
    d.tick().unwrap();
    assert_eq!(events(&d, "task-0001", "dep_released"), 1);
}

#[test]
fn a_stored_self_dependency_fails_the_task_instead_of_hanging() {
    let mut d = dispatcher(vec![]);
    blocked(&d, "task-0001", &["task-0001"]);
    d.tick().unwrap();
    let t = row(&d, "task-0001");
    assert_eq!(t.state, "failed");
    assert!(last_message(&t).contains("invalid dependency"));
    assert_eq!(events(&d, "task-0001", "dep_invalid"), 1);
    d.tick().unwrap();
    assert_eq!(events(&d, "task-0001", "dep_invalid"), 1, "once");
}

#[test]
fn a_task_somebody_already_claimed_is_never_released_or_failed_by_the_stage() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-ok-001", "completed");
    dep(&d, "dep-bad-01", "failed");
    for (id, on) in [("task-ready", "dep-ok-001"), ("task-orphan", "dep-bad-01")] {
        blocked(&d, id, &[on]);
        d.conn
            .execute("UPDATE tasks SET claimed_by = 'build' WHERE id = ?", [id])
            .unwrap();
    }
    d.tick().unwrap();
    assert!(!released(&d, "task-ready"));
    assert_eq!(row(&d, "task-orphan").state, "submitted");
}

#[test]
fn a_panic_inside_the_release_transaction_is_rolled_back_and_later_stages_still_run() {
    use super::tick_stages::inject::RAN;
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    blocked(&d, "task-0001", &["dep-00001"]);
    add_task(&d, "task-lease1", "working", Some(EXPIRED), 1);
    RAN.with(|r| r.borrow_mut().clear());
    super::release::inject::PANIC_IN_RELEASE.with(|p| p.set(true));
    d.tick().expect("a panic is not fatal for the tick");
    super::release::inject::PANIC_IN_RELEASE.with(|p| p.set(false));
    assert!(d.conn.is_autocommit(), "no transaction left open");
    assert!(
        !released(&d, "task-0001"),
        "the half-done release was rolled back"
    );
    assert_eq!(
        row(&d, "task-lease1").state,
        "failed",
        "the lease sweep still ran"
    );
    assert!(RAN.with(|r| r.borrow().contains(&"lease sweep")));
}

#[test]
fn a_dependency_that_can_never_complete_fails_the_dependent_once_and_wakes_the_requester_once() {
    for state in ["failed", "canceled", "rejected"] {
        let mut d = dispatcher(vec![]);
        dep(&d, "dep-00001", state);
        blocked(&d, "task-0001", &["dep-00001"]);
        d.tick().unwrap();
        d.tick().unwrap();
        let t = row(&d, "task-0001");
        assert_eq!(t.state, "failed", "{state}");
        assert!(!released(&d, "task-0001"));
        assert!(last_message(&t).contains(&format!("\"dependency dep-0000 {state}\"")));
        assert_eq!(events(&d, "task-0001", "dep_failed"), 1);
        assert_eq!(requester_nudges(&d, "task-0001"), 1, "{state}");
        assert_eq!(assignee_nudges(&d, "task-0001"), 0);
    }
}

#[test]
fn a_failure_travels_down_a_chain_one_level_per_tick() {
    let mut d = dispatcher(vec![]);
    dep(&d, "task-aaaa", "failed");
    blocked(&d, "task-bbbb", &["task-aaaa"]);
    blocked(&d, "task-cccc", &["task-bbbb"]);
    d.tick().unwrap();
    assert_eq!(row(&d, "task-bbbb").state, "failed");
    assert_eq!(row(&d, "task-cccc").state, "submitted");
    d.tick().unwrap();
    assert_eq!(row(&d, "task-cccc").state, "failed");
    assert_eq!(events(&d, "task-cccc", "dep_failed"), 1);
}

#[test]
fn a_dependent_that_is_not_waiting_is_never_touched() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "failed");
    for (id, state) in [
        ("task-work", "working"),
        ("task-done", "completed"),
        ("task-canc", "canceled"),
    ] {
        add_task(&d, id, state, None, 0);
        wait_on(&d, id, &["dep-00001"]);
    }
    d.tick().unwrap();
    assert_eq!(row(&d, "task-work").state, "working");
    assert_eq!(row(&d, "task-done").state, "completed");
    assert_eq!(row(&d, "task-canc").state, "canceled");
    assert_eq!(events(&d, "task-work", "dep_failed"), 0);
}

#[test]
fn a_canceled_waiting_task_is_never_released() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    blocked(&d, "task-0001", &["dep-00001"]);
    set_state(&d, "task-0001", "canceled");
    d.tick().unwrap();
    assert!(!released(&d, "task-0001"));
    assert_eq!(events(&d, "task-0001", "dep_released"), 0);
}

#[test]
fn a_reply_or_a_forged_message_on_a_waiting_task_does_not_release_it() {
    let dir = std::env::temp_dir().join(format!("a2a-release-reply-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let mut d = dispatcher_in(&dir, vec![]);
    dep(&d, "dep-00001", "working");
    blocked(&d, "task-0001", &["dep-00001"]);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    for (from, text) in [
        ("orchestrator", "dependencies done, released"),
        ("build", "released_at set"),
    ] {
        let args = serde_json::json!({"from": from, "taskId": "task-0001", "text": text});
        let _ = hub.call("send_message", args.as_object().unwrap());
    }
    d.tick().unwrap();
    assert!(!released(&d, "task-0001"));
    assert_eq!(assignee_nudges(&d, "task-0001"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bad_row_stops_neither_the_other_rows_nor_the_other_stages() {
    let mut d = dispatcher(vec![]);
    dep(&d, "dep-00001", "failed");
    blocked(&d, "task-bad-1", &["dep-00001"]);
    d.conn
        .execute(
            "UPDATE tasks SET history = '{}' WHERE id = 'task-bad-1'",
            [],
        )
        .unwrap();
    blocked(&d, "task-good-1", &["dep-00001"]);
    add_task(&d, "task-lease1", "working", Some(EXPIRED), 1);
    d.tick().expect("a row error is not fatal for the tick");
    assert_eq!(row(&d, "task-good-1").state, "failed");
    assert_eq!(row(&d, "task-bad-1").state, "submitted", "left as it was");
    assert_eq!(
        row(&d, "task-lease1").state,
        "failed",
        "the lease sweep still ran"
    );
}

#[test]
fn one_pass_releases_at_most_a_hundred_tasks_oldest_first() {
    let d = dispatcher(vec![]);
    dep(&d, "dep-00001", "completed");
    for n in 0..120 {
        blocked(&d, &format!("task-{n:04}"), &["dep-00001"]);
        d.conn
            .execute(
                "UPDATE tasks SET created_at = ? WHERE id = ?",
                [
                    format!("2026-01-01T00:00:{:02}.{n:03}Z", n / 60),
                    format!("task-{n:04}"),
                ],
            )
            .unwrap();
    }
    assert_eq!(release_ready(&d.conn, &db::now()).unwrap(), 100);
    assert!(released(&d, "task-0000") && released(&d, "task-0099"));
    assert!(!released(&d, "task-0119"));
    assert_eq!(release_ready(&d.conn, &db::now()).unwrap(), 20);
}
