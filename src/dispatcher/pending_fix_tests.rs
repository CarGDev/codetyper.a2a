//! Review fixes of the pending/reopen flow: a dead row is never spent or revived, an unusable folder backs off, writes
//! bounded events and ends, a failed spawn ends quickly, and the opener is handed the folder as it was resolved.
use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::pending::{GiveUpReason, HoldReason};
use super::super::reopen::{Reopener, reopen_command, veto_for};
use super::super::reopen_flow::{
    COULD_NOT_RECORD, FOLDER_UNAVAILABLE, FOLDER_UNUSABLE, NO_FOLDER, REOPENING, SESSION_APPEARED,
    SPAWN_FAILED,
};
use super::super::requester_tests::dispatcher_in;
use super::super::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const KEY: &str = "task-001:m1:requester";

struct Counting(Arc<Mutex<u32>>, bool);

impl Reopener for Counting {
    fn reopen(&self, _dir: &Path, _agent: &str, _context: &str) -> Result<(), String> {
        *self.0.lock().unwrap() += 1;
        match self.1 {
            true => Err("no tmux".to_string()),
            false => Ok(()),
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-pfix-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A dispatcher with reopening on and a recording opener, and a finished task with a requester nudge row.
fn setup(
    name: &str,
    status: &str,
    attempts: i64,
    fail_spawn: bool,
) -> (Dispatcher, Arc<Mutex<u32>>) {
    let mut d = dispatcher_in(&scratch(name), vec![]);
    let spawns = Arc::new(Mutex::new(0));
    d.cfg.reopen = true;
    d.reopener = Box::new(Counting(Arc::clone(&spawns), fail_spawn));
    add_task(&d, "task-001", "completed", None, 0);
    d.conn
        .execute(
            "INSERT INTO nudges (key, task_id, context_id, target, kind, status, attempts, pending_since, reason, created_at, updated_at)
             VALUES (?, 'task-001', 'ctx', 'orchestrator', 'requester', ?, ?, '2026-01-01T00:00:00.000Z', 'no open session', 't', 't')",
            rusqlite::params![KEY, status, attempts],
        )
        .unwrap();
    (d, spawns)
}

fn park(d: &Dispatcher, dir: Option<&str>) {
    d.park_requester(&row(d, "task-001"), KEY, dir).unwrap();
}

fn cols(d: &Dispatcher) -> (String, Option<String>, i64, Option<String>) {
    d.conn
        .query_row(
            "SELECT status, reason, reopen_attempts, next_attempt_at FROM nudges WHERE key = ?",
            [KEY],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

fn count_events(d: &Dispatcher, kind: &str) -> i64 {
    events(d, "task-001", kind)
}

fn wait_ms(d: &Dispatcher) -> i64 {
    let next = cols(d).3.expect("a retry time");
    db::parse_ms(&next) - db::parse_ms(&db::now())
}

#[test]
fn a_dead_row_is_never_spent() {
    let (d, spawns) = setup("dead-spend", "dead", 1, false);
    park(&d, Some("/tmp"));
    assert_eq!(*spawns.lock().unwrap(), 0, "no opener for a dead row");
    let (status, _, reopened, _) = cols(&d);
    assert_eq!((status.as_str(), reopened), ("dead", 0));
    assert_eq!(count_events(&d, "reopen"), 0);
}

#[test]
fn a_dead_row_is_never_revived_by_a_park() {
    let (mut d, _) = setup("dead-park", "dead", 1, false);
    d.cfg.reopen = false; // the veto path parks the row
    park(&d, Some("/tmp"));
    let (status, reason, _, _) = cols(&d);
    assert_eq!(status, "dead");
    assert_eq!(reason.as_deref(), Some("no open session"), "untouched");
    assert_eq!(count_events(&d, "no_session"), 0);
}

#[test]
fn a_dead_row_is_not_given_up_a_second_time() {
    let (d, _) = setup("dead-giveup", "dead", 2, false);
    d.conn
        .execute("UPDATE nudges SET reopen_attempts = 1", [])
        .unwrap();
    park(&d, Some("/tmp"));
    assert_eq!(count_events(&d, "pending_gave_up"), 0);
    assert_eq!(cols(&d).1.as_deref(), Some("no open session"));
}

#[test]
fn an_unusable_folder_backs_off_instead_of_repeating_every_15_seconds() {
    let (d, _) = setup("backoff", "claimed", 3, false); // two misses: 60 s
    park(&d, Some("/definitely/not/a/folder"));
    let wait = wait_ms(&d);
    assert!((50_000..=61_000).contains(&wait), "{wait} ms");
    let (d, _) = setup("backoff-none", "claimed", 3, false);
    park(&d, None);
    let wait = wait_ms(&d);
    assert!((50_000..=61_000).contains(&wait), "no folder: {wait} ms");
}

#[test]
fn the_same_reason_writes_its_events_once() {
    let (d, _) = setup("once", "claimed", 1, false);
    for _ in 0..4 {
        d.conn
            .execute("UPDATE nudges SET status = 'claimed' WHERE key = ?", [KEY])
            .unwrap();
        park(&d, Some("/definitely/not/a/folder"));
    }
    assert_eq!(count_events(&d, "no_session"), 1);
    assert_eq!(count_events(&d, "reopen_failed"), 1);
}

#[test]
fn a_folder_that_stays_unusable_ends_the_row_with_a_reason() {
    for dir in [None, Some("/definitely/not/a/folder")] {
        let (d, spawns) = setup("giveup", "claimed", 6, false); // five misses
        park(&d, dir);
        let (status, reason, _, _) = cols(&d);
        assert_eq!(status, "dead", "{dir:?}");
        assert_eq!(reason.as_deref(), Some("project folder unavailable"));
        assert_eq!(count_events(&d, "pending_gave_up"), 1);
        assert_eq!(*spawns.lock().unwrap(), 0);
    }
}

#[test]
fn a_failed_spawn_is_judged_after_a_short_wait_not_the_opener_wait() {
    let (d, spawns) = setup("spawn-fails", "claimed", 1, true);
    park(&d, Some("/tmp"));
    assert_eq!(*spawns.lock().unwrap(), 1);
    assert_eq!(count_events(&d, "reopen_failed"), 1);
    let (status, _, reopened, _) = cols(&d);
    assert_eq!((status.as_str(), reopened), ("pending", 1));
    let wait = wait_ms(&d);
    assert!(
        wait <= 21_000,
        "{wait} ms: a spawn that failed has nothing to wait for"
    );
}

#[test]
fn the_opener_gets_the_folder_as_resolved_by_the_dispatcher_and_does_not_resolve_it_again() {
    let base = scratch("resolve");
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::os::unix::fs::symlink(&proj, base.join("link")).unwrap();
    let (_, args) = reopen_command(Path::new("oc"), &base.join("link")).unwrap();
    assert_eq!(
        args[1],
        base.join("link").as_os_str(),
        "passed through as given"
    );
    assert!(reopen_command(Path::new("oc"), &base.join("missing")).is_err());
    std::fs::write(base.join("file"), "x").unwrap();
    assert!(reopen_command(Path::new("oc"), &base.join("file")).is_err());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_row_whose_deferral_fails_reports_the_error_instead_of_swallowing_it() {
    let (d, _) = setup("defer", "pending", 1, false);
    assert!(d.defer_row(KEY).is_ok());
    d.conn
        .execute_batch(
            "CREATE TRIGGER no_defer BEFORE UPDATE ON nudges BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .unwrap();
    assert!(d.defer_row(KEY).is_err());
}

/// Every reason the dispatcher can write into a pending row must be one `oc status` is willing to print.
#[test]
fn every_reason_the_dispatcher_writes_is_in_the_status_allowlist() {
    let known = |reason: &str| crate::launcher::pending_status::is_known_reason(reason);
    let mut reasons: Vec<String> = vec![
        "no open session".to_string(),
        "superseded by a newer result".to_string(),
        "the task no longer exists".to_string(),
        REOPENING.to_string(),
        NO_FOLDER.to_string(),
        FOLDER_UNUSABLE.to_string(),
        COULD_NOT_RECORD.to_string(),
        SESSION_APPEARED.to_string(),
        SPAWN_FAILED.to_string(),
        FOLDER_UNAVAILABLE.to_string(),
    ];
    for hold in [
        HoldReason::HopCap,
        HoldReason::TwoRequesterSessions,
        HoldReason::ReopenCap,
    ] {
        reasons.push(hold.reason().to_string());
    }
    reasons.push(GiveUpReason::ReopenProducedNoSession.reason().to_string());
    reasons.extend(veto_for("orchestrator", "opencode", false));
    reasons.extend(veto_for("build", "opencode", true));
    reasons.extend(veto_for("orchestrator", "claude", true));
    for reason in &reasons {
        assert!(known(reason), "{reason:?} would be shown as `other`");
    }
}
