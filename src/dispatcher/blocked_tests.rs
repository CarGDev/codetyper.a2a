//! A task that waits for dependencies (not yet released) is never woken for its assignee and never swept.
use super::lease_sweep::tests::{NOW_MS, add_task, events, row};
use super::requester_tests::dispatcher;
use super::*;

fn assignee_nudges(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = ? AND kind = 'assignee'",
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

fn block(d: &Dispatcher, id: &str, on: &str) {
    d.conn
        .execute("UPDATE tasks SET released_at = NULL WHERE id = ?", [id])
        .unwrap();
    d.conn
        .execute(
            "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, ?, 't')",
            [id, on],
        )
        .unwrap();
}

#[test]
fn a_blocked_task_gets_no_assignee_nudge_and_a_released_one_still_does() {
    let mut d = dispatcher(vec![]);
    add_task(
        &d,
        "dep-0001",
        "working",
        Some("2099-01-01T00:00:00.000Z"),
        0,
    );
    add_task(&d, "task-blocked", "submitted", None, 0);
    add_task(&d, "task-released", "submitted", None, 0);
    block(&d, "task-blocked", "dep-0001");
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(assignee_nudges(&d, "task-blocked"), 0);
    assert_eq!(assignee_nudges(&d, "task-released"), 1);
    d.conn
        .execute(
            "UPDATE tasks SET released_at = created_at WHERE id = 'task-blocked'",
            [],
        )
        .unwrap();
    d.tick().unwrap();
    assert_eq!(assignee_nudges(&d, "task-blocked"), 1, "released: woken");
}

#[test]
fn the_lease_sweep_leaves_a_blocked_task_alone() {
    let mut d = dispatcher(vec![]);
    add_task(
        &d,
        "dep-0001",
        "working",
        Some("2099-01-01T00:00:00.000Z"),
        0,
    );
    add_task(&d, "task-blocked", "submitted", None, 0);
    block(&d, "task-blocked", "dep-0001");
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, "task-blocked").state, "submitted");
    assert_eq!(events(&d, "task-blocked", "lease_failed"), 0);
}
