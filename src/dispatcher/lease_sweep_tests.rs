//! The sweep from the outside: tasks with expired leases go to their assignee once more, then fail, and
//! nothing the requester owns (a question, a finished task) is ever touched.
use super::requester_tests::{dispatcher, dispatcher_in};
use super::*;
use crate::hub::server::Hub;

pub(crate) const NOW_MS: i64 = 4_000_000_000_000;
pub(crate) const EXPIRED: &str = "2000-01-01T00:00:00.000Z";
pub(crate) const LIVE: &str = "2099-01-01T00:00:00.000Z";

pub(crate) fn add_task(d: &Dispatcher, id: &str, state: &str, lease: Option<&str>, retried: i64) {
    db::ensure_context(&d.conn, "ctx").unwrap();
    d.conn
        .execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, directory, claimed_by, lease_expires_at, lease_retried, version)
             VALUES (?, 'ctx', 'orchestrator', 'build', ?, '[]', '[]', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '/tmp', 'build', ?, ?, 3)",
            rusqlite::params![id, state, lease, retried],
        )
        .unwrap();
}

pub(crate) fn row(d: &Dispatcher, id: &str) -> TaskRow {
    db::task_by_id(&d.conn, id).unwrap().unwrap()
}

pub(crate) fn retried(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row("SELECT lease_retried FROM tasks WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

pub(crate) fn events(d: &Dispatcher, id: &str, kind: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE task_id = ? AND kind = ?",
            [id, kind],
            |r| r.get(0),
        )
        .unwrap()
}

pub(crate) fn requester_nudges(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = ? AND key LIKE '%:requester'",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

pub(crate) fn last_message(t: &TaskRow) -> String {
    t.status_message.clone().unwrap_or_default()
}

#[test]
fn the_first_expiry_sends_the_task_to_its_assignee_once_more() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "submitted");
    assert_eq!(t.claimed_by, None, "claimable again");
    assert_eq!(
        t.lease_expires_at, None,
        "no lease until it is handed over again"
    );
    assert_eq!(retried(&d, "task-001"), 1);
    assert_eq!(t.version, 4);
    assert_eq!(events(&d, "task-001", "lease_retry"), 1);
    assert!(
        last_message(&t).contains("lease expired"),
        "{}",
        last_message(&t)
    );
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(
        events(&d, "task-001", "lease_retry"),
        1,
        "one retry, not one per sweep"
    );
    d.tick().unwrap();
    assert_eq!(
        requester_nudges(&d, "task-001"),
        0,
        "the requester hears nothing yet"
    );
}

#[test]
fn the_second_expiry_fails_the_task_and_the_requester_is_woken() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    add_task(&d, "task-001", "working", Some(EXPIRED), 1);
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed");
    assert!(
        last_message(&t).contains(&format!(
            "lease expired: build did not renew within {}s after one retry.",
            d.cfg.lease_secs
        )),
        "{}",
        last_message(&t)
    );
    assert_eq!(events(&d, "task-001", "lease_failed"), 1);
    assert_eq!(events(&d, "task-001", "lease_retry"), 0);
    d.tick().unwrap();
    assert!(
        requester_nudges(&d, "task-001") >= 1,
        "the requester is nudged about the failure"
    );
}

#[test]
fn a_hop_capped_context_fails_at_once_without_a_retry() {
    let mut d = dispatcher(vec![]);
    d.cfg.max_hops = 0;
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    d.lease_sweep(NOW_MS).unwrap();
    let t = row(&d, "task-001");
    assert_eq!(t.state, "failed");
    assert!(
        last_message(&t).contains("lease expired (hop cap)"),
        "{}",
        last_message(&t)
    );
    assert_eq!(retried(&d, "task-001"), 0, "no re-dispatch was made");
    assert_eq!(events(&d, "task-001", "lease_hop_capped"), 1);
    assert_eq!(events(&d, "task-001", "lease_retry"), 0);
}

#[test]
fn live_missing_and_not_yet_expired_leases_are_left_alone() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-live", "working", Some(LIVE), 0);
    add_task(&d, "task-none", "working", None, 0);
    d.lease_sweep(NOW_MS).unwrap();
    for id in ["task-live", "task-none"] {
        let t = row(&d, id);
        assert_eq!((t.state.as_str(), t.version), ("working", 3), "{id}");
        assert_eq!(retried(&d, id), 0);
    }
    // the lease ends exactly now: expired; one millisecond earlier: still alive
    let at = "2096-10-02T07:06:40.000Z";
    let ms = db::parse_ms(at);
    add_task(&d, "task-edge", "working", Some(at), 0);
    d.lease_sweep(ms - 1).unwrap();
    assert_eq!(row(&d, "task-edge").state, "working");
    d.lease_sweep(ms).unwrap();
    assert_eq!(row(&d, "task-edge").state, "submitted");
}

#[test]
fn tasks_waiting_on_the_requester_and_finished_tasks_are_never_swept() {
    let mut d = dispatcher(vec![]);
    for state in [
        "input-required",
        "auth-required",
        "completed",
        "failed",
        "canceled",
        "rejected",
    ] {
        add_task(&d, &format!("task-{state}"), state, Some(EXPIRED), 0);
    }
    d.lease_sweep(NOW_MS).unwrap();
    for state in [
        "input-required",
        "auth-required",
        "completed",
        "failed",
        "canceled",
        "rejected",
    ] {
        let id = format!("task-{state}");
        let t = row(&d, &id);
        assert_eq!((t.state.as_str(), t.version), (state, 3), "{state}");
        assert_eq!(
            events(&d, &id, "lease_retry") + events(&d, &id, "lease_failed"),
            0
        );
    }
}

#[test]
fn a_renewal_before_the_sweep_keeps_the_task_alive_and_a_failed_task_cannot_be_renewed() {
    let dir = std::env::temp_dir().join(format!("a2a-sweep-hb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let mut d = dispatcher_in(&dir, vec![]);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    let call = |tool: &str, v: Value| hub.call(tool, v.as_object().unwrap()).unwrap();
    let sent = call(
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "go", "directory": "/tmp"}),
    )
    .unwrap();
    let id = sent["id"].as_str().unwrap().to_string();
    call("claim_task", json!({"id": id, "agent": "build"})).unwrap();
    d.conn
        .execute(
            "UPDATE tasks SET lease_expires_at = ? WHERE id = ?",
            [EXPIRED, &id],
        )
        .unwrap();
    call("heartbeat_task", json!({"id": id, "agent": "build"})).unwrap();
    d.lease_sweep(db::parse_ms(&db::now())).unwrap();
    assert_eq!(row(&d, &id).state, "working", "the renewal came first");
    assert_eq!(retried(&d, &id), 0);
    d.conn
        .execute(
            "UPDATE tasks SET lease_expires_at = ?, lease_retried = 1 WHERE id = ?",
            [EXPIRED, &id],
        )
        .unwrap();
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, &id).state, "failed");
    let err = call("heartbeat_task", json!({"id": id, "agent": "build"})).unwrap_err();
    assert!(err.contains("terminal"), "{err}");
    let late = call(
        "update_task",
        json!({"id": id, "agent": "build", "state": "completed", "text": "done"}),
    );
    assert!(late.is_err(), "a late owner update cannot undo the sweep");
    assert_eq!(row(&d, &id).state, "failed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_owner_update_between_the_read_and_the_change_wins_exactly_once() {
    let dir = std::env::temp_dir().join(format!("a2a-sweep-cas-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let d = dispatcher_in(&dir, vec![]);
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    let real_now = db::parse_ms(&db::now());
    let ran = std::cell::Cell::new(false);
    // the sweep has read the task as expired; before it changes anything the owner really updates it
    let owner_updates = || {
        hub.call(
            "update_task",
            json!({"id": "task-001", "agent": "build", "text": "still here"})
                .as_object()
                .unwrap(),
        )
        .unwrap()
        .unwrap();
        ran.set(true);
    };
    let outcome = d
        .sweep_task_hooked("task-001", real_now + 1000, &HashSet::new(), &owner_updates)
        .unwrap();
    assert!(ran.get(), "the update ran inside the window");
    assert_eq!(outcome, SweepOutcome::Ignored);
    let t = row(&d, "task-001");
    assert_eq!(t.state, "working");
    assert!(
        t.lease_expires_at.unwrap() > db::now(),
        "the owner's update renewed the lease"
    );
    assert_eq!(events(&d, "task-001", "lease_retry"), 0);
    assert_eq!(retried(&d, "task-001"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_retry_is_remembered_by_a_new_dispatcher() {
    let dir = std::env::temp_dir().join(format!("a2a-sweep-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut first = dispatcher_in(&dir, vec![]);
    add_task(&first, "task-001", "working", Some(EXPIRED), 0);
    first.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&first, "task-001").state, "submitted");
    drop(first);
    let mut restarted = dispatcher_in(&dir, vec![]);
    restarted
        .conn
        .execute(
            "UPDATE tasks SET state='working', lease_expires_at = ? WHERE id = 'task-001'",
            [EXPIRED],
        )
        .unwrap();
    restarted.lease_sweep(NOW_MS).unwrap();
    assert_eq!(
        row(&restarted, "task-001").state,
        "failed",
        "the second expiry fails, whoever sweeps"
    );
    assert_eq!(events(&restarted, "task-001", "lease_retry"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_dispatchers_sweeping_at_once_change_the_task_once() {
    let dir = std::env::temp_dir().join(format!("a2a-sweep-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let setup = dispatcher_in(&dir, vec![]);
    add_task(&setup, "task-001", "working", Some(EXPIRED), 0);
    drop(setup);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (dir, barrier) = (dir.clone(), barrier.clone());
            std::thread::spawn(move || {
                let mut d = dispatcher_in(&dir, vec![]);
                barrier.wait();
                d.lease_sweep(NOW_MS).unwrap();
            })
        })
        .collect();
    workers.into_iter().for_each(|w| w.join().unwrap());
    let d = dispatcher_in(&dir, vec![]);
    let t = row(&d, "task-001");
    assert_eq!((t.state.as_str(), t.version), ("submitted", 4));
    assert_eq!(retried(&d, "task-001"), 1);
    assert_eq!(events(&d, "task-001", "lease_retry"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn handing_a_task_over_starts_its_lease_once() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-001", "submitted", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET claimed_by = NULL WHERE id = 'task-001'",
            [],
        )
        .unwrap();
    d.tick().unwrap();
    let stamp = row(&d, "task-001")
        .lease_expires_at
        .expect("the hand-over starts a lease");
    assert!(
        db::parse_ms(&stamp) >= db::parse_ms(&db::now()) + (d.cfg.lease_secs as i64 - 5) * 1000,
        "{stamp}"
    );
    d.tick().unwrap();
    assert_eq!(
        row(&d, "task-001").lease_expires_at.as_deref(),
        Some(stamp.as_str()),
        "not restarted"
    );
}
