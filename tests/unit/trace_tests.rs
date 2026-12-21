use super::*;

#[test]
fn token_counts_get_k_m_b_suffixes() {
    assert_eq!(tok(999), "999");
    assert_eq!(tok(1_500), "1.5k");
    assert_eq!(tok(770_800), "770.8k");
    assert_eq!(tok(2_300_000), "2.3M");
    assert_eq!(tok(4_000_000_000), "4.0B");
}

fn task() -> TaskRow {
    TaskRow {
        id: "abcdef12-0000".into(),
        context_id: "c".into(),
        from_agent: "orchestrator".into(),
        to_agent: "mentor".into(),
        state: "completed".into(),
        status_message: None,
        history: "[]".into(),
        artifacts: "[]".into(),
        created_at: "2026-01-01T00:00:00.000Z".into(),
        updated_at: "2026-01-01T00:00:03.000Z".into(),
        requester_seen_at: None,
        directory: None,
        from_directory: None,
        from_session: None,
        version: 0,
        claimed_by: None,
        priority: 0,
        lease_expires_at: None,
        explicit_dir: false,
    }
}

fn ev(ts: &str, kind: &str, agent: &str, detail: &str) -> Event {
    Event {
        ts: ts.into(),
        kind: kind.into(),
        agent: Some(agent.into()),
        detail: Some(detail.into()),
        tokens_in: None,
        tokens_out: None,
        cost_usd: None,
    }
}

#[test]
fn trace_shows_header_offsets_total_and_na() {
    let evs = vec![
        ev(
            "2026-01-01T00:00:00.000Z",
            "task_created",
            "orchestrator",
            "mentor",
        ),
        ev(
            "2026-01-01T00:00:01.234Z",
            "nudge_delivered",
            "mentor",
            "assignee",
        ),
        ev(
            "2026-01-01T00:00:03.000Z",
            "state_change",
            "mentor",
            "completed",
        ),
    ];
    let out = format_trace(&task(), &evs);
    assert!(out.contains("orchestrator -> mentor"), "{out}");
    assert!(out.contains("+1.234s"), "{out}");
    assert!(out.contains("total duration: 3.000s"), "{out}");
    assert!(out.contains("n/a"), "{out}");
}

#[test]
fn trace_without_events_says_so() {
    assert!(format_trace(&task(), &[]).contains("no events recorded"));
}

#[test]
fn model_stats_groups_usage_events_by_their_model() {
    use crate::hub::db;
    let dir = std::env::temp_dir().join(format!("a2a-trace-models-{}", std::process::id()));
    let conn = db::open(&dir.join("t.db")).unwrap();
    let sonnet = r#"{"model":"github-copilot/claude-sonnet-5.5"}"#;
    let model = Some("github-copilot/claude-sonnet-5.5");
    db::record_usage(&conn, "t1", "c", "build", 100, 10, Some(0.5), model, sonnet);
    db::record_usage(&conn, "t1", "c", "build", 50, 5, None, model, sonnet);
    db::record_usage(&conn, "t2", "c", "plan", 25, 2, Some(0.25), model, sonnet);
    db::record_usage(
        &conn,
        "t3",
        "c",
        "mentor",
        7,
        1,
        None,
        None,
        r#"{"model":null}"#,
    );
    db::record_usage(&conn, "t4", "c", "mentor", 3, 1, None, None, "{}");
    db::record_event(
        &conn,
        Some("t1"),
        Some("c"),
        "task_created",
        Some("build"),
        Some("x"),
    );
    let mut m = model_stats(&conn).unwrap();
    m.sort_by(|a, b| a.model.cmp(&b.model));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(m.len(), 2, "{m:?}");
    let (known, unknown) = (&m[0], &m[1]);
    assert_eq!(known.model, "github-copilot/claude-sonnet-5.5");
    assert_eq!(
        (
            known.tokens_in,
            known.tokens_out,
            known.turns,
            known.tasks,
            known.agents
        ),
        (175, 17, 3, 2, 2)
    );
    assert_eq!(known.cost_usd, Some(0.75));
    assert_eq!(unknown.model, "unknown");
    assert_eq!(
        (
            unknown.tokens_in,
            unknown.turns,
            unknown.tasks,
            unknown.agents
        ),
        (10, 2, 2, 1)
    );
    assert_eq!(unknown.cost_usd, None);
}

#[test]
fn model_stats_splits_by_source_and_reads_a_null_source_as_opencode() {
    use crate::hub::db;
    let dir = std::env::temp_dir().join(format!("a2a-trace-source-{}", std::process::id()));
    let conn = db::open(&dir.join("t.db")).unwrap();
    let m = Some("claude-sonnet-5-5");
    db::record_usage(&conn, "t1", "c", "build", 100, 10, None, m, "{}"); // dispatcher row: NULL source
    let claude = |reference, session| db::SourcedUsage {
        source: "claude-code",
        reference,
        ts: "t",
        session,
        tokens_in: 7,
        tokens_out: 1,
        cache_read: Some(30),
        cache_write: Some(4),
        cost_usd: Some(0.25),
        model: "claude-sonnet-5-5",
        detail: "{}",
    };
    db::record_usage_from(&conn, &claude("m1", "s1"));
    db::record_usage_from(&conn, &claude("m2", "s2"));
    let got: Vec<(String, String, i64, i64, i64)> = model_stats(&conn)
        .unwrap()
        .into_iter()
        .map(|s| (s.source, s.model, s.tokens_in, s.turns, s.tasks))
        .collect();
    let cache: Vec<(i64, i64)> = model_stats(&conn)
        .unwrap()
        .into_iter()
        .map(|s| (s.cache_read, s.cache_write))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        [
            ("claude-code".into(), "claude-sonnet-5-5".into(), 14, 2, 2),
            ("opencode".into(), "claude-sonnet-5-5".into(), 100, 1, 1)
        ]
    );
    assert_eq!(
        cache,
        [(60, 8), (0, 0)],
        "cache buckets are summed; NULL reads as 0"
    );
}

#[test]
fn model_stats_prefers_the_column_and_falls_back_to_detail_for_older_dispatcher_rows() {
    use crate::hub::db;
    let dir = std::env::temp_dir().join(format!("a2a-trace-fallback-{}", std::process::id()));
    let conn = db::open(&dir.join("t.db")).unwrap();
    db::record_usage(
        &conn,
        "t1",
        "c",
        "build",
        100,
        10,
        None,
        Some("a/column"),
        r#"{"model":"a/stale"}"#,
    );
    // a binary of schema 2 knows no `model` column
    conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out) VALUES (?,?,?,'usage',?,?,?,?)",
        rusqlite::params![db::now(), "t2", "c", "plan", r#"{"model":"a/detail"}"#, 5, 1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out) VALUES (?,?,?,'usage',?,?,?,?)",
        rusqlite::params![db::now(), "t3", "c", "plan", "not json", 2, 1],
    )
    .unwrap();
    let mut m = model_stats(&conn).unwrap();
    m.sort_by(|a, b| a.model.cmp(&b.model));
    let _ = std::fs::remove_dir_all(&dir);
    let got: Vec<(&str, i64)> = m.iter().map(|s| (s.model.as_str(), s.tokens_in)).collect();
    assert_eq!(
        got,
        vec![("a/column", 100), ("a/detail", 5), ("unknown", 2)]
    );
}
