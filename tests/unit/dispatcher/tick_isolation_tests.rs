//! One poisoned row or stage must never stop the rest of a tick, above all the lease sweep.
use super::lease_sweep::tests::{EXPIRED, add_task, events, row};
use super::requester_tests::dispatcher;
use super::*;

/// Every nudge insert for a task whose id starts with `poison` fails, as a corrupted row would.
fn poison_nudges(d: &Dispatcher) {
    d.conn
        .execute_batch(
            "CREATE TRIGGER poison_nudges BEFORE INSERT ON nudges WHEN NEW.task_id LIKE 'poison%'
             BEGIN SELECT RAISE(ABORT, 'poisoned row'); END;",
        )
        .unwrap();
}

fn created_before_the_rest(d: &Dispatcher, id: &str) {
    d.conn
        .execute(
            "UPDATE tasks SET created_at = '2025-01-01T00:00:00.000Z' WHERE id = ?",
            [id],
        )
        .unwrap();
}

fn nudges_for(d: &Dispatcher, id: &str) -> i64 {
    d.conn
        .query_row("SELECT COUNT(*) FROM nudges WHERE task_id = ?", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

#[test]
fn a_failing_nudge_does_not_skip_the_lease_sweep_retry() {
    let mut d = dispatcher(vec![]);
    poison_nudges(&d);
    add_task(&d, "poison-1", "submitted", None, 0);
    created_before_the_rest(&d, "poison-1");
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    d.tick().expect("a row error is not fatal for the tick");
    assert_eq!(row(&d, "task-001").state, "submitted");
    assert_eq!(events(&d, "task-001", "lease_retry"), 1);
}

#[test]
fn a_failing_nudge_does_not_skip_the_lease_sweep_failure() {
    let mut d = dispatcher(vec![]);
    poison_nudges(&d);
    add_task(&d, "poison-1", "submitted", None, 0);
    created_before_the_rest(&d, "poison-1");
    add_task(&d, "task-001", "working", Some(EXPIRED), 1);
    d.tick().expect("a row error is not fatal for the tick");
    assert_eq!(row(&d, "task-001").state, "failed");
    assert_eq!(events(&d, "task-001", "lease_failed"), 1);
}

#[test]
fn two_failing_rows_do_not_block_a_deliverable_row() {
    let mut d = dispatcher(vec![]);
    poison_nudges(&d);
    for id in ["poison-1", "poison-2"] {
        add_task(&d, id, "submitted", None, 0);
        created_before_the_rest(&d, id);
    }
    add_task(&d, "task-ok-0001", "submitted", None, 0);
    d.tick().expect("a row error is not fatal for the tick");
    assert_eq!(nudges_for(&d, "task-ok-0001"), 1, "the good row was nudged");
    assert_eq!(nudges_for(&d, "poison-1"), 0);
    assert_eq!(nudges_for(&d, "poison-2"), 0);
}

use super::tick_stages::inject::{FAULT, Fault, RAN};

const STAGES: [&str; 8] = [
    "continue",
    "dependencies",
    "assignee nudges",
    "pending requesters",
    "requester nudges",
    "failed turns",
    "lease sweep",
    "usage feed",
];

fn ran_with(stage: &'static str, fault: Fault) -> Vec<&'static str> {
    RAN.with(|r| r.borrow_mut().clear());
    FAULT.with(|f| *f.borrow_mut() = Some((stage, fault)));
    let mut d = dispatcher(vec![]);
    let result = d.tick();
    FAULT.with(|f| *f.borrow_mut() = None);
    assert!(result.is_ok(), "{stage}: the tick itself never fails");
    assert!(
        d.conn.is_autocommit(),
        "{stage}: no transaction is left open"
    );
    RAN.with(|r| r.borrow().clone())
}

#[test]
fn a_failing_stage_never_stops_the_other_stages() {
    for stage in STAGES {
        let ran = ran_with(stage, Fault::Error);
        for other in STAGES.iter().filter(|s| **s != stage) {
            assert!(
                ran.contains(other),
                "{other} must run when {stage} fails: {ran:?}"
            );
        }
    }
}

#[test]
fn a_panicking_stage_never_stops_the_other_stages() {
    for stage in STAGES {
        let ran = ran_with(stage, Fault::Panic);
        for other in STAGES.iter().filter(|s| **s != stage) {
            assert!(
                ran.contains(other),
                "{other} must run when {stage} panics: {ran:?}"
            );
        }
    }
}

#[test]
fn a_stage_that_panics_inside_a_transaction_leaves_the_connection_clean() {
    for stage in STAGES {
        let ran = ran_with(stage, Fault::PanicInTransaction);
        assert!(ran.len() >= STAGES.len() - 1, "{stage}: {ran:?}");
    }
}

#[test]
fn a_panic_in_one_nudge_does_not_stop_the_next_row_or_the_lease_sweep() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "panic-row-1", "submitted", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET created_at = '2025-01-01T00:00:00.000Z' WHERE id = 'panic-row-1'",
            [],
        )
        .unwrap();
    add_task(&d, "task-ok-0001", "submitted", None, 0);
    add_task(&d, "task-001", "working", Some(EXPIRED), 1);
    d.tick().expect("a panic in a row is not fatal");
    assert_eq!(nudges_for(&d, "task-ok-0001"), 1);
    assert_eq!(
        row(&d, "task-001").state,
        "failed",
        "the lease sweep still ran"
    );
}

#[test]
fn a_rollback_that_fails_after_a_panic_replaces_the_connection_so_later_stages_work() {
    use super::tick_stages::inject::FAIL_ROLLBACK;
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-001", "working", Some(EXPIRED), 1);
    RAN.with(|r| r.borrow_mut().clear());
    FAULT.with(|f| *f.borrow_mut() = Some(("dependencies", Fault::PanicInTransaction)));
    FAIL_ROLLBACK.with(|f| f.set(true));
    let result = d.tick();
    FAIL_ROLLBACK.with(|f| f.set(false));
    FAULT.with(|f| *f.borrow_mut() = None);
    assert!(result.is_ok());
    assert!(
        d.conn.is_autocommit(),
        "the poisoned connection was replaced"
    );
    assert_eq!(
        row(&d, "task-001").state,
        "failed",
        "the stages after it still worked"
    );
}
