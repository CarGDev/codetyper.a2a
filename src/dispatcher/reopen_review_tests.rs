//! Review fixes of the reopen step: one folder whatever its spelling, a wait that outlasts the opener, one
//! transaction for the attempt and its event, a give-up that a newer result outlives, and a scan nobody starves.
use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::reopen::Reopener;
use super::super::requester_tests::{dispatcher_in, register};
use super::super::*;
use super::{REOPEN_WAIT_MS, folder_key};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Older than the finished-task pass looks back (a day): only the pending scan can reach these rows.
const THREE_DAYS_MS: i64 = 3 * 86_400_000;

const DUE: &str = "2000-01-01T00:00:00.000Z";

fn message(id: &str) -> String {
    format!(r#"{{"messageId":"{id}","role":"agent","parts":[{{"text":"done"}}]}}"#)
}

struct Counting(Arc<Mutex<Vec<PathBuf>>>);

impl Reopener for Counting {
    fn reopen(&self, dir: &Path, _agent: &str, _context: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(dir.to_path_buf());
        Ok(())
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-reopen-rev-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn armed(dir: &Path) -> (Dispatcher, Arc<Mutex<Vec<PathBuf>>>) {
    let mut d = dispatcher_in(dir, vec![]);
    let calls = Arc::default();
    d.cfg.reopen = true;
    d.reopener = Box::new(Counting(Arc::clone(&calls)));
    (d, calls)
}

fn finished_in(d: &Dispatcher, id: &str, folder: &str) {
    add_task(d, id, "completed", None, 0);
    d.conn
        .execute(
            "UPDATE tasks SET updated_at = ?, status_message = ?, directory = ?, from_directory = ? WHERE id = ?",
            rusqlite::params![db::now(), message("m1"), folder, folder, id],
        )
        .unwrap();
}

#[test]
fn every_spelling_of_a_folder_is_one_folder() {
    let base = scratch("spellings");
    let proj = base.join("proj");
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    std::os::unix::fs::symlink(&proj, base.join("link")).unwrap();
    let spellings = [
        proj.display().to_string(),
        format!("{}/", proj.display()),
        base.join("link").display().to_string(),
        format!("{}/./sub/..", proj.display()),
    ];
    let keys: Vec<(String, bool)> = spellings.iter().map(|s| folder_key(s)).collect();
    assert!(keys.iter().all(|k| k.0 == keys[0].0 && k.1), "{keys:?}");
    assert_eq!(
        keys[0].0,
        proj.canonicalize().unwrap().display().to_string()
    );
    let (missing, existed) = folder_key(&format!("{}/nope/./x/", base.display()));
    assert_eq!(
        missing,
        format!("{}/nope/x", base.display()),
        "normalised lexically"
    );
    assert!(!existed, "and it cannot be spawned for");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_folder_cap_holds_across_spellings_of_one_folder() {
    let base = scratch("cap");
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::os::unix::fs::symlink(&proj, base.join("link")).unwrap();
    let (mut d, calls) = armed(&base);
    let spellings = [
        proj.display().to_string(),
        format!("{}/", proj.display()),
        base.join("link").display().to_string(),
        format!("{}/./", proj.display()),
    ];
    for (n, folder) in spellings.iter().enumerate() {
        finished_in(&d, &format!("task-00{n}"), folder);
    }
    d.tick().unwrap();
    assert_eq!(
        calls.lock().unwrap().len(),
        3,
        "three openers in an hour, not four"
    );
    let held: i64 = d
        .conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE reason = 'reopen cap'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(held, 1);
    let details: Vec<String> = d
        .conn
        .prepare("SELECT DISTINCT detail FROM events WHERE kind = 'reopen'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(
        details,
        [proj.canonicalize().unwrap().display().to_string()]
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_row_is_not_judged_before_the_opener_has_had_its_whole_time() {
    let dir = scratch("wait");
    let (mut d, calls) = armed(&dir);
    finished_in(&d, "task-001", "/tmp");
    d.tick().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    let next: String = d
        .conn
        .query_row("SELECT next_attempt_at FROM nudges", [], |r| r.get(0))
        .unwrap();
    let updated: String = d
        .conn
        .query_row("SELECT updated_at FROM nudges", [], |r| r.get(0))
        .unwrap();
    // `park` takes the two instants a few ms apart
    let wait = db::parse_ms(&next) - db::parse_ms(&updated) + 50;
    assert!(
        wait >= REOPEN_WAIT_MS as i64,
        "{wait} ms is too soon: the row must outlast the opener"
    );
    d.tick().unwrap();
    assert_eq!(
        events(&d, "task-001", "pending_gave_up"),
        0,
        "not at 31 s, nor at 59 s"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_attempt_whose_event_cannot_be_written_is_not_spent_and_does_not_spawn() {
    let dir = scratch("tx");
    let (mut d, calls) = armed(&dir);
    finished_in(&d, "task-001", "/tmp");
    d.cfg.reopen = false;
    d.tick().unwrap(); // parked with reopening off
    d.cfg.reopen = true;
    d.conn
        .execute_batch(
            "CREATE TRIGGER no_reopen_event BEFORE INSERT ON events WHEN NEW.kind = 'reopen' BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .unwrap();
    d.conn
        .execute("UPDATE nudges SET next_attempt_at = ?", [DUE])
        .unwrap();
    d.tick().unwrap();
    let attempts: i64 = d
        .conn
        .query_row("SELECT reopen_attempts FROM nudges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        attempts, 0,
        "the compare-and-set rolled back with the event"
    );
    assert!(
        calls.lock().unwrap().is_empty(),
        "nothing is spawned without the event on record"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_newer_result_after_a_give_up_gets_a_fresh_nudge_and_the_dead_row_stays_dead() {
    let dir = scratch("revive");
    let (mut d, _calls) = armed(&dir);
    finished_in(&d, "task-001", "/tmp");
    d.tick().unwrap(); // reopen
    d.conn
        .execute("UPDATE nudges SET next_attempt_at = ?", [DUE])
        .unwrap();
    d.tick().unwrap(); // gives up
    let dead: String = d
        .conn
        .query_row("SELECT status FROM nudges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(dead, "dead");
    d.conn
        .execute(
            "UPDATE tasks SET status_message = ?, updated_at = ?",
            rusqlite::params![message("m2"), db::now()],
        )
        .unwrap();
    register(&d, "orchestrator", "tab-orch");
    d.tick().unwrap();
    let rows: Vec<(String, String)> = d
        .conn
        .prepare("SELECT key, status FROM nudges ORDER BY created_at")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].0.contains(":m1:") && rows[0].1 == "dead",
        "{rows:?}"
    );
    assert!(
        rows[1].0.contains(":m2:") && rows[1].1 == "delivered",
        "{rows:?}"
    );
    assert_eq!(row(&d, "task-001").state, "completed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rows_that_fail_do_not_starve_the_ones_behind_them() {
    let dir = scratch("starve");
    let mut d = dispatcher_in(
        &dir,
        vec![("tab-orch", "orchestrator"), ("tab-build", "build")],
    );
    register(&d, "orchestrator", "tab-orch");
    register(&d, "build", "tab-build");
    d.conn.execute("UPDATE agents SET name = name", []).unwrap();
    db::ensure_context(&d.conn, "ctx").unwrap();
    let insert = |id: &str, from: &str, to: &str, since_secs: i64| {
        d.conn
            .execute(
                "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, status_message, created_at, updated_at, directory, from_directory, claimed_by, version)
                 VALUES (?, 'ctx', ?, ?, 'completed', '[]', '[]', ?, 't', ?, '/tmp', '/tmp', ?, 1)",
                rusqlite::params![id, from, to, message("m"), db::iso_ago_ms(THREE_DAYS_MS), to],
            )
            .unwrap();
        d.conn
            .execute(
                "INSERT INTO nudges (key, task_id, context_id, target, kind, status, pending_since, next_attempt_at, reason, created_at, updated_at)
                 VALUES (?, ?, 'ctx', ?, 'requester', 'pending', ?, ?, 'no open session', 't', 't')",
                rusqlite::params![format!("{id}:m:requester"), id, from, db::iso_ago_ms(since_secs * 1000), DUE],
            )
            .unwrap();
    };
    for n in 0..60 {
        insert(
            &format!("busy-task-{n:03}"),
            "orchestrator",
            "build",
            10_000 - n,
        );
    }
    insert("idle-task-001", "build", "orchestrator", 5);
    // these 60 rows fail every time they are looked at (as a row with damaged data would): they stay due
    d.conn
        .execute_batch(
            "CREATE TRIGGER broken_rows BEFORE UPDATE ON nudges WHEN NEW.key LIKE 'busy-%' AND NEW.status = 'claimed' BEGIN SELECT RAISE(ABORT, 'broken'); END;",
        )
        .unwrap();
    // the finished-task pass raises the same error for those rows; the scan runs before it
    let _ = d.tick();
    let _ = d.tick();
    let status: String = d
        .conn
        .query_row(
            "SELECT status FROM nudges WHERE task_id = 'idle-task-001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        status, "delivered",
        "the newest row is reached within two ticks"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
