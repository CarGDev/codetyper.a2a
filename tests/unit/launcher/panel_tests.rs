use super::*;

#[test]
fn options_are_the_numbered_lines() {
    let q = "Which way?\n1) fix the test\n2. change the code\n- 3: skip it\nnot numbered\n4)";
    assert_eq!(
        parse_options(q),
        vec!["fix the test", "change the code", "skip it"]
    );
    assert!(parse_options("no options here").is_empty());
}

#[test]
fn message_text_joins_the_text_parts() {
    let m = r#"{"role":"agent","parts":[{"text":"a"},{"data":1},{"text":"b"}]}"#;
    assert_eq!(message_text(m), "a\nb");
    assert_eq!(message_text("not json"), "");
}

fn seeded() -> rusqlite::Connection {
    let path = std::env::temp_dir().join(format!(
        "a2a-messages-{}-{:?}.db",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let d = db::open(&path).unwrap();
    let ts = "2026-01-01T00:00:00.000Z";
    for a in ["orchestrator", "code-reviewer"] {
        d.execute(
            "INSERT INTO agents (name, card, created_at, updated_at) VALUES (?, '{}', ?, ?)",
            [a, ts, ts],
        )
        .unwrap();
    }
    d.execute(
        "INSERT INTO contexts (id, state, created_at, updated_at) VALUES ('c1', 'working', ?, ?)",
        [ts, ts],
    )
    .unwrap();
    let history = r#"[{"role":"user","from":"orchestrator","parts":[{"text":"review src"}],"timestamp":"2026-01-01T00:00:01.000Z"},
        {"role":"agent","from":"code-reviewer","parts":[{"text":"  which branch?  "}],"timestamp":"2026-01-01T00:00:02.000Z"}]"#;
    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) VALUES ('abcdef123456', 'c1', 'orchestrator', 'code-reviewer', 'input-required', ?, ?, ?)",
        [history, ts, ts],
    )
    .unwrap();
    d
}

#[test]
fn messages_come_newest_first_with_both_ends_and_trimmed_text() {
    let m = messages_of(&seeded(), None, 10).unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m[0]["text"], "which branch?");
    assert_eq!(
        (m[0]["from"].as_str(), m[0]["to"].as_str()),
        (Some("code-reviewer"), Some("orchestrator"))
    );
    assert_eq!(
        (m[0]["short"].as_str(), m[0]["state"].as_str()),
        (Some("abcdef12"), Some("input-required"))
    );
    assert_eq!(m[1]["to"], "code-reviewer");
}

#[test]
fn messages_honour_since_and_limit_and_cap_long_text() {
    let d = seeded();
    assert_eq!(
        messages_of(&d, Some("2026-01-01T00:00:02.000Z"), 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(messages_of(&d, None, 1).unwrap().len(), 1);
    assert!(trimmed(&"x".repeat(MESSAGE_TEXT_MAX + 50)).ends_with("..."));
}
