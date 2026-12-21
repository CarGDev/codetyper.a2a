//! The usage of a turn from its result event, tolerant of missing fields, and its per-task event.
use super::*;

const TASK: &str = "11111111-aaaa-4bbb-8ccc-000000000001";

#[test]
fn all_the_fields_of_a_result_event_are_read() {
    let out = format!(
        "{}\n{}\n",
        r#"{"type":"assistant","message":{"content":[]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"num_turns":7,"total_cost_usd":0.0421,
            "usage":{"input_tokens":120,"output_tokens":340,"cache_creation_input_tokens":5000,"cache_read_input_tokens":90000},
            "modelUsage":{"claude-sonnet-5-5":{"inputTokens":120}}}"#.replace('\n', " ")
    );
    let u = parse_turn_usage(&out).unwrap();
    assert_eq!(
        u,
        TurnUsage {
            input: Some(120),
            output: Some(340),
            cache_creation: Some(5000),
            cache_read: Some(90000),
            cost_usd: Some(0.0421),
            turns: Some(7),
            model: Some("claude-sonnet-5-5".into()),
        }
    );
}

#[test]
fn missing_or_odd_fields_are_none_and_never_a_panic() {
    let partial = parse_turn_usage(r#"{"type":"result","usage":{"output_tokens":9}}"#).unwrap();
    assert_eq!(
        (
            partial.output,
            partial.input,
            partial.cost_usd,
            partial.model
        ),
        (Some(9), None, None, None)
    );
    assert_eq!(
        parse_turn_usage(r#"{"type":"result"}"#),
        None,
        "nothing usable"
    );
    assert_eq!(
        parse_turn_usage(r#"{"type":"result","usage":"lots","num_turns":"many"}"#),
        None
    );
    assert_eq!(parse_turn_usage("not json at all"), None);
    assert_eq!(parse_turn_usage(""), None);
    let negative =
        parse_turn_usage(r#"{"type":"result","usage":{"input_tokens":-5,"output_tokens":3}}"#)
            .unwrap();
    assert_eq!(
        (negative.input, negative.output),
        (None, Some(3)),
        "a negative count is not a count"
    );
}

fn hub() -> Connection {
    let path = std::env::temp_dir().join(format!(
        "a2a-turn-{}-{:?}.db",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let conn = crate::hub::db::open(&path).unwrap();
    for a in ["orchestrator", "build"] {
        conn.execute(
            "INSERT INTO agents (name, card, created_at, updated_at) VALUES (?, '{}', 't', 't')",
            [a],
        )
        .unwrap();
    }
    conn.execute("INSERT INTO contexts (id, state, created_at, updated_at) VALUES ('ctx', 'active', 't', 't')", []).unwrap();
    conn.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES (?, 'ctx', 'orchestrator', 'build', 'working', 't', 't')",
        [TASK],
    )
    .unwrap();
    conn
}

#[test]
fn a_turn_becomes_a_claude_turn_event_of_the_task_not_a_usage_event() {
    let conn = hub();
    let usage = TurnUsage {
        input: Some(10),
        output: Some(20),
        cache_creation: Some(30),
        cache_read: Some(40),
        cost_usd: Some(0.5),
        turns: Some(3),
        model: Some("m".into()),
    };
    assert!(record_turn(&conn, TASK, "build", "sess", &usage));
    let row: (String, String, i64, i64, i64, i64, String) = conn
        .query_row(
            "SELECT kind, context_id, tokens_in, tokens_out, tokens_cache_read, tokens_cache_write, detail FROM events WHERE task_id = ?",
            [TASK],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .unwrap();
    assert_eq!((row.0.as_str(), row.1.as_str()), ("claude_turn", "ctx"));
    assert_eq!(
        (row.2, row.3, row.4, row.5),
        (10, 20, 40, 30),
        "cache read and creation are kept apart"
    );
    assert!(
        row.6.contains("\"turns\":3") && row.6.contains("sess"),
        "{}",
        row.6
    );
    let usage_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'usage'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        usage_rows, 0,
        "no usage event: the transcript ingester owns those"
    );
}

#[test]
fn a_task_that_does_not_exist_is_skipped() {
    let conn = hub();
    assert!(!record_turn(
        &conn,
        "99999999-aaaa-4bbb-8ccc-000000000009",
        "build",
        "s",
        &TurnUsage::default()
    ));
}
