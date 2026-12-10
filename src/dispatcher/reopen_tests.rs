//! A pending requester result with no session reopens an orchestrator session once, within the caps, and every
//! failure leaves an event. Nothing here starts a process: the opener is a recording fake.
use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::reopen::{
    OpencodeReopener, Reopener, reopen_command, reopen_enabled_from, veto_for,
};
use super::super::requester_tests::{dispatcher, dispatcher_in, register};
use super::super::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const DUE: &str = "2000-01-01T00:00:00.000Z";
const MESSAGE: &str = r#"{"messageId":"m1","role":"agent","parts":[{"text":"done"}]}"#;

type Calls = Arc<Mutex<Vec<(PathBuf, String, i64)>>>;

/// Records each call, and how many `reopen` events already existed when it was made.
struct Fake {
    calls: Calls,
    db: PathBuf,
    fail: Option<&'static str>,
}

impl Reopener for Fake {
    fn reopen(&self, dir: &Path, agent: &str, _context: &str) -> Result<(), String> {
        let (conn, _) = db::open_read_compat(&self.db).unwrap();
        let before: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'reopen'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        self.calls
            .lock()
            .unwrap()
            .push((dir.to_path_buf(), agent.to_string(), before));
        self.fail.map_or(Ok(()), |why| Err(why.to_string()))
    }
}

fn arm(d: &mut Dispatcher, dir: &Path, fail: Option<&'static str>) -> Calls {
    let calls: Calls = Arc::default();
    d.cfg.reopen = true;
    d.reopener = Box::new(Fake {
        calls: calls.clone(),
        db: dir.join("hub.db"),
        fail,
    });
    calls
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-reopen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn finished(d: &Dispatcher, id: &str) {
    add_task(d, id, "completed", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?, status_message = ? WHERE id = ?",
            rusqlite::params![db::now(), MESSAGE, id],
        )
        .unwrap();
}

fn state(d: &Dispatcher, id: &str) -> (String, Option<String>, i64) {
    d.conn
        .query_row(
            "SELECT status, reason, reopen_attempts FROM nudges WHERE task_id = ? AND key LIKE '%:requester'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

fn make_due(d: &Dispatcher) {
    d.conn
        .execute("UPDATE nudges SET next_attempt_at = ?", [DUE])
        .unwrap();
}

#[test]
fn a_missing_tab_reopens_once_and_the_event_comes_before_the_spawn() {
    let dir = scratch("once");
    let mut d = dispatcher_in(&dir, vec![]);
    let calls = arm(&mut d, &dir, None);
    finished(&d, "task-001");
    d.tick().unwrap();
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "orchestrator");
    assert_eq!(
        calls[0].0,
        Path::new("/tmp").canonicalize().unwrap_or("/tmp".into())
    );
    assert_eq!(
        calls[0].2, 1,
        "the reopen event was written before the spawn"
    );
    let (status, reason, attempts) = state(&d, "task-001");
    assert_eq!((status.as_str(), attempts), ("pending", 1));
    assert_eq!(reason.as_deref(), Some("reopening orchestrator session"));
    assert_eq!(events(&d, "task-001", "reopen"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_miss_gives_up_with_an_event_and_one_note_and_no_second_spawn() {
    let dir = scratch("giveup");
    let mut d = dispatcher_in(&dir, vec![]);
    let calls = arm(&mut d, &dir, None);
    finished(&d, "task-001");
    d.tick().unwrap();
    make_due(&d);
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    let (status, reason, _) = state(&d, "task-001");
    assert_eq!(status, "dead");
    assert_eq!(reason.as_deref(), Some("reopen did not produce a session"));
    assert_eq!(events(&d, "task-001", "pending_gave_up"), 1);
    let history = row(&d, "task-001").history;
    assert_eq!(history.matches("run oc status").count(), 1, "{history}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_session_that_appears_after_the_reopen_gets_the_result_exactly_once() {
    let dir = scratch("appears");
    let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
    let calls = arm(&mut d, &dir, None);
    finished(&d, "task-001");
    d.tick().unwrap();
    register(&d, "orchestrator", "tab-orch");
    make_due(&d);
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(state(&d, "task-001").0, "delivered");
    assert_eq!(events(&d, "task-001", "nudge_delivered"), 1);
    assert_eq!(calls.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_fourth_reopen_in_a_folder_within_an_hour_is_held() {
    let dir = scratch("cap");
    let mut d = dispatcher_in(&dir, vec![]);
    let calls = arm(&mut d, &dir, None);
    let ids: Vec<String> = (1..=10).map(|n| format!("task-{n:03}")).collect();
    for id in &ids {
        finished(&d, id);
    }
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 9);
    let held = ids
        .iter()
        .filter(|id| state(&d, id).1.as_deref() == Some("reopen cap"))
        .count();
    assert_eq!(held, 1, "one row is held by the folder cap");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hop_capped_context_never_reopens_and_shows_the_command() {
    let dir = scratch("hopcap");
    let mut d = dispatcher_in(&dir, vec![]);
    finished(&d, "task-001");
    d.tick().unwrap(); // parked with reopening off
    let calls = arm(&mut d, &dir, None);
    d.cfg.max_hops = 0;
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 0);
    let last_error: String = d
        .conn
        .query_row(
            "SELECT last_error FROM nudges WHERE task_id = 'task-001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(last_error.contains("oc continue"), "{last_error}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_orchestrator_sessions_never_reopen() {
    let dir = scratch("two");
    let mut d = dispatcher_in(&dir, vec![]);
    let calls = arm(&mut d, &dir, None);
    register(&d, "orchestrator", "tab-a");
    register(&d, "orchestrator", "tab-b");
    finished(&d, "task-001");
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 0);
    assert_eq!(
        state(&d, "task-001").1.as_deref(),
        Some("two requester sessions")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_session_that_appears_just_before_the_spawn_stops_the_reopen() {
    let dir = scratch("late");
    let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
    finished(&d, "task-001");
    d.tick().unwrap(); // parked with reopening off
    let key: String = d
        .conn
        .query_row(
            "SELECT key FROM nudges WHERE task_id = 'task-001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let calls = arm(&mut d, &dir, None);
    register(&d, "orchestrator", "tab-orch");
    d.reopen_row(
        &row(&d, "task-001"),
        &key,
        Some(&reopen_flow::Folder::of("/tmp")),
        0,
    )
    .unwrap();
    assert_eq!(calls.lock().unwrap().len(), 0);
    assert_eq!(state(&d, "task-001").2, 0, "nothing was recorded either");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An input-required task is a requester wake too (dispatcher.rs's `BLOCKING_STATES`), through the same
/// `requester_session` lookup `reopen_row` uses: a live session already registered must be delivered to
/// directly, never via the reopener, for this state exactly as for a completed task.
#[test]
fn an_input_required_task_delivers_to_the_live_session_without_reopening() {
    let dir = scratch("blocked");
    let mut d = dispatcher_in(&dir, vec![("tab-orch", "orchestrator")]);
    let calls = arm(&mut d, &dir, None);
    register(&d, "orchestrator", "tab-orch");
    add_task(&d, "task-001", "input-required", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?, status_message = ? WHERE id = ?",
            rusqlite::params![db::now(), MESSAGE, "task-001"],
        )
        .unwrap();
    d.tick().unwrap();
    assert_eq!(
        calls.lock().unwrap().len(),
        0,
        "a live session exists: the reopener must never be called"
    );
    let (status, _, _) = state(&d, "task-001");
    assert_eq!(status, "delivered");
    assert_eq!(events(&d, "task-001", "reopen"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_spawn_is_an_event_and_is_not_tried_again() {
    let dir = scratch("fails");
    let mut d = dispatcher_in(&dir, vec![]);
    let calls = arm(&mut d, &dir, Some("no tmux"));
    finished(&d, "task-001");
    d.tick().unwrap();
    assert_eq!(events(&d, "task-001", "reopen_failed"), 1);
    make_due(&d);
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1, "no retry storm");
    assert_eq!(state(&d, "task-001").0, "dead");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reopening_can_be_turned_off_and_only_applies_to_the_orchestrator_on_opencode() {
    assert!(reopen_enabled_from(None));
    assert!(reopen_enabled_from(Some("1")));
    assert!(!reopen_enabled_from(Some("0")));
    assert!(!reopen_enabled_from(Some(" 0 ")));
    assert_eq!(
        veto_for("orchestrator", "opencode", false).as_deref(),
        Some("reopen disabled")
    );
    assert_eq!(
        veto_for("orchestrator", "claude", true).as_deref(),
        Some("reopen not available for claude")
    );
    assert!(veto_for("build", "opencode", true).is_some());
    assert_eq!(veto_for("orchestrator", "opencode", true), None);
    let mut d = dispatcher(vec![]);
    finished(&d, "task-001");
    d.tick().unwrap();
    assert_eq!(state(&d, "task-001").1.as_deref(), Some("reopen disabled"));
}

#[test]
fn two_dispatchers_racing_for_one_row_reopen_it_once() {
    let dir = scratch("race");
    {
        let d = dispatcher_in(&dir, vec![]);
        finished(&d, "task-001");
        let mut d = d;
        d.tick().unwrap(); // parked with reopening off
        make_due(&d);
    }
    let calls: Calls = Arc::default();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (dir, calls, barrier) = (dir.clone(), calls.clone(), barrier.clone());
            std::thread::spawn(move || {
                let mut d = dispatcher_in(&dir, vec![]);
                d.cfg.reopen = true;
                d.reopener = Box::new(Fake {
                    calls,
                    db: dir.join("hub.db"),
                    fail: None,
                });
                barrier.wait();
                d.tick().unwrap();
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    assert_eq!(calls.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_command_is_an_argument_array_with_one_canonical_folder_argument() {
    let base = scratch("argv");
    let odd = base.join("my project; rm -rf $HOME `x` 'q'");
    std::fs::create_dir_all(&odd).unwrap();
    // the dispatcher resolves the folder once and hands the canonical path over; the command only checks it
    let odd = odd.canonicalize().unwrap();
    let (program, args) = reopen_command(Path::new("/usr/local/bin/codetypera2a"), &odd).unwrap();
    assert_eq!(program, Path::new("/usr/local/bin/codetypera2a"));
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[0], "oc");
    assert_eq!(args[1], "open-project");
    assert_eq!(args[2], odd.to_string_lossy());
    assert_eq!(
        &args[3..],
        ["--prompt", "A2A result is waiting: call a2a_inbox"]
    );
    let (_, short) = reopen_command(Path::new("/usr/local/bin/oc"), &odd).unwrap();
    assert_eq!(
        short[0], "open-project",
        "the oc launcher has no subcommand word"
    );
    assert!(reopen_command(Path::new("oc"), &base.join("missing")).is_err());
    assert!(
        OpencodeReopener.reopen(&odd, "build", "c").is_err(),
        "only the orchestrator is ever reopened"
    );
    let _ = std::fs::remove_dir_all(&base);
}
