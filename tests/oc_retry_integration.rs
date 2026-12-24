//! `oc retry` integration tests: subprocess spawning with real exit codes.
use std::path::{Path, PathBuf};
use std::process::Command;

fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-oc-retry-int-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_oc_command(dir: &Path, args: &[&str]) -> (String, bool) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codetypera2a"));
    for arg in args {
        cmd.arg(arg);
    }
    cmd.env("A2A_DB", dir.join("hub.db"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(std::process::Stdio::null());

    let out = cmd.output().expect("run command");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.success(),
    )
}

fn seed(dir: &Path) -> rusqlite::Connection {
    // Initialize schema by running `oc continue` first (similar to oc_cancel.rs)
    let _ = run_oc_command(dir, &["oc", "continue", "__seed__"]);

    let db_path = dir.join("hub.db");
    let d = rusqlite::Connection::open(&db_path).expect("open db");

    // Clean up seed context
    let _ = d.execute("DELETE FROM contexts WHERE id='__seed__'", []);
    let _ = d.execute("DELETE FROM hop_allow WHERE context_id='__seed__'", []);

    // Ensure we have required agents and contexts
    d.execute_batch(
        "INSERT OR IGNORE INTO agents (name, card, created_at, updated_at) 
         VALUES ('orchestrator', '{}', 't', 't'),
                ('worker', '{}', 't', 't');
         INSERT OR IGNORE INTO contexts (id, state, created_at, updated_at) 
         VALUES ('ctx1', 'working', 't', 't');",
    )
    .expect("insert base data");

    d
}

#[test]
fn oc_retry_successful_open_task() {
    let dir = sandbox("success");
    let d = seed(&dir);
    let task_id = "success-task-123456789";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at)
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'submitted', '[]', 't', 't')",
        [task_id],
    )
    .expect("insert task");

    let (output, success) = run_oc_command(&dir, &["oc", "retry", task_id, "--yes"]);
    assert!(
        success,
        "oc retry should succeed for open task. Output: {}",
        output
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oc_retry_reopens_a_failed_task() {
    let dir = sandbox("failed");
    let d = seed(&dir);
    let task_id = "failed-task-1234567890";
    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at)
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'failed', '[]', 't', 't')",
        [task_id],
    )
    .expect("insert failed task");
    let (output, success) = run_oc_command(&dir, &["oc", "retry", &task_id[..8], "--yes"]);
    assert!(
        success,
        "a failed task is retried by its prefix. Output: {output}"
    );
    let state: String = d
        .query_row("SELECT state FROM tasks WHERE id = ?", [task_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_ne!(state, "failed", "the task was reopened");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oc_retry_nonexistent_task_fails() {
    let dir = sandbox("nonexist");
    let _d = seed(&dir);
    let nonexistent_id = "does-not-exist-12345678";

    let (output, success) = run_oc_command(&dir, &["oc", "retry", nonexistent_id, "--yes"]);
    assert!(
        !success,
        "oc retry should fail for nonexistent task. Output: {}",
        output
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oc_retry_completed_task_fails() {
    let dir = sandbox("completed");
    let d = seed(&dir);
    let task_id = "completed-task-1234567";

    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at, completed_at)
         VALUES (?, 'ctx1', 'orchestrator', 'worker', 'completed', '[]', 't', 't', 't')",
        [task_id],
    )
    .expect("insert completed task");

    let (output, success) = run_oc_command(&dir, &["oc", "retry", task_id, "--yes"]);
    assert!(
        !success,
        "oc retry should fail for completed task. Output: {}",
        output
    );
    let _ = std::fs::remove_dir_all(&dir);
}
