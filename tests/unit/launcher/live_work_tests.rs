use super::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("a2a-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn hub(sessions: &[(&str, &str)], tasks: &[(&str, &str)]) -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE tasks (to_agent TEXT, state TEXT);
         CREATE TABLE sessions (agent TEXT, backend TEXT, status TEXT);",
    )
    .unwrap();
    for (agent, backend) in sessions {
        let b = (!backend.is_empty()).then_some(*backend);
        c.execute(
            "INSERT INTO sessions VALUES (?, ?, 'live')",
            rusqlite::params![agent, b],
        )
        .unwrap();
    }
    for (agent, state) in tasks {
        c.execute(
            "INSERT INTO tasks VALUES (?, ?)",
            rusqlite::params![agent, state],
        )
        .unwrap();
    }
    c
}

#[test]
fn a_live_pid_in_the_runs_folder_counts_and_a_stale_one_does_not() {
    let runs = tmp("pid");
    assert!(!claude_work_live_in(None, &runs));
    std::fs::write(runs.join("s1.pid"), "999999999").unwrap();
    assert!(!claude_work_live_in(None, &runs), "dead pid is ignored");
    std::fs::write(runs.join("s2.pid"), std::process::id().to_string()).unwrap();
    assert!(claude_work_live_in(None, &runs));
    let _ = std::fs::remove_dir_all(&runs);
}

#[test]
fn an_open_task_counts_only_for_a_claude_backend_agent() {
    let runs = tmp("task");
    let claude = hub(&[("coder", "claude")], &[("coder", "working")]);
    assert!(claude_work_live_in(Some(&claude), &runs));
    let done = hub(
        &[("coder", "claude")],
        &[("coder", "completed"), ("coder", "canceled")],
    );
    assert!(!claude_work_live_in(Some(&done), &runs));
    let oc = hub(&[("coder", "")], &[("coder", "working")]);
    assert!(
        !claude_work_live_in(Some(&oc), &runs),
        "opencode-backend work does not keep Claude's setup alive"
    );
    let _ = std::fs::remove_dir_all(&runs);
}
