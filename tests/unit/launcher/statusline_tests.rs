use super::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-statusline-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn tasks(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn render_is_a_single_short_line() {
    let idle = Snapshot {
        dispatcher: Some(true),
        ..Snapshot::default()
    };
    assert_eq!(render_with_color(&idle, false), "a2a ● · 0 open");
    assert_eq!(render_with_color(&Snapshot::default(), false), "a2a");
    let down = Snapshot {
        dispatcher: Some(false),
        ..Snapshot::default()
    };
    assert_eq!(render_with_color(&down, false), "a2a ○ · 0 open");
    let busy = Snapshot {
        dispatcher: Some(true),
        tasks: tasks(&[("orchestrator", "coder"), ("coder", "tester"), ("a", "b")]),
        done: 0,
        failed: 0,
        agents: vec!["Explore".into(), "Plan".into()],
        results: 0,
    };
    let line = render_with_color(&busy, false);
    assert_eq!(
        line,
        "a2a ● · 3 open · 3 tasks: orchestrator>coder, coder>tester +1 · 2 subagents: Explore, Plan"
    );
    assert!(!line.contains('\n'));
}

#[test]
fn ensure_runs_only_inside_tmux_and_never_doubles_the_oc_word() {
    assert_eq!(
        ensure_args("codetypera2a", Some("/tmp/tmux-1/default,123,0")),
        Some(vec!["oc", "ensure"])
    );
    assert_eq!(
        ensure_args("oc", Some("/tmp/tmux-1/default,123,0")),
        Some(vec!["ensure"])
    );
    assert_eq!(ensure_args("codetypera2a", None), None);
    assert_eq!(ensure_args("codetypera2a", Some("")), None);
}

#[test]
fn render_pluralises_and_names_one_subagent() {
    let s = Snapshot {
        dispatcher: None,
        tasks: tasks(&[("a", "b")]),
        done: 0,
        failed: 0,
        agents: vec!["Explore".into()],
        results: 1,
    };
    assert_eq!(
        render_with_color(&s, false),
        "a2a · 1 open · 1 task: a>b · 1 subagent: Explore · 1 result waiting"
    );
}

#[test]
fn render_includes_nonzero_recent_results_and_omits_zero_parts() {
    let s = Snapshot {
        tasks: tasks(&[("a", "b")]),
        done: 12,
        failed: 1,
        ..Snapshot::default()
    };
    assert_eq!(
        render_with_color(&s, false),
        "a2a · 1 open · 12 done · 1 failed · 1 task: a>b"
    );
    let zero = Snapshot {
        done: 0,
        failed: 0,
        ..s
    };
    assert_eq!(
        render_with_color(&zero, false),
        "a2a · 1 open · 1 task: a>b"
    );
}

#[test]
fn render_colors_counts_and_supports_no_color() {
    let s = Snapshot {
        tasks: tasks(&[("a", "b")]),
        done: 2,
        failed: 1,
        ..Snapshot::default()
    };
    let colored = render_with_color(&s, true);
    assert!(colored.contains("\x1b[33m1 open\x1b[0m"));
    assert!(colored.contains("\x1b[32m2 done\x1b[0m"));
    assert!(colored.contains("\x1b[31m1 failed\x1b[0m"));
    assert!(!render_with_color(&s, false).contains('\x1b'));
}

#[test]
fn recent_counts_include_the_exact_cutoff() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute("CREATE TABLE tasks (state TEXT, updated_at TEXT)", [])
        .unwrap();
    let cutoff = "2026-01-01T00:00:00.000Z";
    conn.execute(
        "INSERT INTO tasks (state, updated_at) VALUES ('completed', ?), ('failed', ?), ('completed', '2025-12-31T23:59:59.999Z')",
        rusqlite::params![cutoff, cutoff],
    ).unwrap();
    assert_eq!(recent_counts_at(&conn, cutoff), (1, 1));
}

#[test]
fn hook_start_then_stop_records_and_clears_a_subagent() {
    let dir = tmp("hook");
    assert!(record(
        &dir,
        r#"{"agent_id":"ag-1","agent_type":"Explore","session_id":"s"}"#,
        Hook::Start,
        1000
    ));
    assert!(record(
        &dir,
        r#"{"agent_id":"ag-2","agent_type":"Plan"}"#,
        Hook::Start,
        1001
    ));
    assert_eq!(running(&dir, 1002), vec!["Explore", "Plan"]);
    assert!(record(&dir, r#"{"agent_id":"ag-1"}"#, Hook::Stop, 1003));
    assert_eq!(running(&dir, 1004), vec!["Plan"]);
    assert!(
        !dir.read_dir()
            .unwrap()
            .any(|e| e.unwrap().file_name().to_string_lossy().contains(".tmp")),
        "no temp files left"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_entries_expire_and_bad_input_is_ignored() {
    let dir = tmp("stale");
    record(
        &dir,
        r#"{"agent_id":"old","agent_type":"Explore"}"#,
        Hook::Start,
        1000,
    );
    assert_eq!(running(&dir, 1000 + STALE_SECS), vec!["Explore"]);
    assert!(
        running(&dir, 1000 + STALE_SECS + 1).is_empty(),
        "older than the limit is ignored"
    );
    assert!(
        !record(&dir, "not json", Hook::Start, 1),
        "garbage stdin records nothing"
    );
    assert!(
        !record(&dir, r#"{"agent_type":"x"}"#, Hook::Start, 1),
        "no agent id, nothing to key on"
    );
    assert!(
        !record(&dir, r#"{"agent_id":"../../etc"}"#, Hook::Start, 1),
        "ids are not paths"
    );
    assert!(running(&tmp("missing"), 5).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
