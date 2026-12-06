//! Unit tests for the dispatcher's routing choice, retries and backend needs.
use super::lifecycle::is_older;
use super::*;

fn choice(vars: &[(&str, &str)]) -> Choice {
    Choice::from_vars(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())))
}

#[test]
fn opencode_runs_every_agent_unless_told_otherwise() {
    let c = choice(&[("PATH", "/bin"), ("DISPATCH_POLL_MS", "10")]);
    assert_eq!(
        (c.of("mentor"), c.of("any-agent"), c.used()),
        ("opencode", "opencode", BTreeSet::from(["opencode"]))
    );
}

#[test]
fn the_default_and_the_per_agent_override_pick_the_backend() {
    let c = choice(&[
        ("DISPATCH_BACKEND", "claude"),
        ("DISPATCH_BACKEND_ORCHESTRATOR", "opencode"),
        ("DISPATCH_BACKEND_CODE_REVIEWER", " claude "),
    ]);
    assert_eq!(
        (c.of("mentor"), c.of("orchestrator"), c.of("code-reviewer")),
        ("claude", "opencode", "claude")
    );
    assert_eq!(c.used(), BTreeSet::from(["opencode", "claude"]));
    let only = choice(&[("DISPATCH_BACKEND_CODE_REVIEWER", "claude")]);
    assert_eq!(
        (
            only.of("code-reviewer"),
            only.of("code.reviewer"),
            only.of("mentor")
        ),
        ("claude", "claude", "opencode")
    );
}

#[test]
fn explicit_global_opencode_remains_an_override() {
    let c = choice(&[("DISPATCH_BACKEND", "opencode")]);
    assert_eq!(c.overrides("mentor"), (None, Some("opencode")));
}

#[test]
fn persisted_backend_is_tri_state_and_invalid_fails_closed() {
    assert_eq!(stored_backend_name(None), Ok(None));
    assert_eq!(
        stored_backend_name(Some(r#"{"routing":{"backend":"claude"}}"#)),
        Ok(Some("claude"))
    );
    assert_eq!(
        stored_backend_name(Some(r#"{"routing":{"backend":"other"}}"#)),
        Err(())
    );
    assert_eq!(stored_backend_name(Some(r#"{"routing":{}}"#)), Err(()));
    for routing in [r#""claude""#, "null", "[]", "42"] {
        assert_eq!(
            stored_backend_name(Some(&format!(r#"{{"routing":{routing}}}"#))),
            Err(())
        );
    }
}

#[test]
fn unknown_backends_and_lookalike_variables_are_ignored() {
    let c = choice(&[
        ("DISPATCH_BACKEND", "gpt"),
        ("DISPATCH_BACKENDX", "claude"),
        ("DISPATCH_BACKEND_MENTOR", ""),
    ]);
    assert_eq!(c, choice(&[]));
}

#[test]
fn retries_back_off_and_are_capped() {
    let d: Vec<i64> = (1..=5).map(|a| retry_delay_ms(a, 5000)).collect();
    assert_eq!(d, vec![5000, 15000, 45000, 120000, 120000]);
    assert_eq!(retry_delay_ms(1, 50), 50);
}

#[test]
fn versions_compare_and_unknown_is_oldest() {
    assert!(is_older("", "1.3.0") && is_older("1.2.9", "1.3.0") && is_older("1.3.0", "1.10.0"));
    assert!(!is_older("1.3.0", "1.3.0") && !is_older("2.0.0", "1.3.0"));
}

#[test]
fn only_runtimes_with_open_work_are_asked() {
    let dir = std::env::temp_dir().join(format!("a2a-needed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("hub.db")).unwrap();
    assert!(needed_backends(&conn).is_empty(), "idle asks nobody");
    let add = |ctx: &str, backend: Option<&str>, state: &str| {
        let meta = backend.map(|b| format!(r#"{{"routing":{{"backend":"{b}"}}}}"#));
        conn.execute("INSERT OR IGNORE INTO agents (name, card, status, created_at, updated_at) VALUES ('a','{}','active','t','t')", []).unwrap();
        conn.execute(
            "INSERT INTO contexts (id, metadata, created_at, updated_at) VALUES (?, ?, 't', 't')",
            rusqlite::params![ctx, meta],
        )
        .unwrap();
        conn.execute("INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at) VALUES (?, ?, 'a', 'a', ?, '[]', '[]', 't', 't')", rusqlite::params![format!("t-{ctx}"), ctx, state]).unwrap();
    };
    add("c1", Some("claude"), "working");
    add("c2", None, "completed");
    assert_eq!(
        needed_backends(&conn),
        BTreeSet::from(["claude".to_string()])
    );
    add("c3", None, "submitted");
    assert_eq!(needed_backends(&conn).len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
