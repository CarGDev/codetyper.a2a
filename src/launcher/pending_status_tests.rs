//! `oc status` shows what waits for an orchestrator session, from fixture rows, without any task text.
use super::*;

const SECRET: &str = "SECRET-TASK-TEXT-DO-NOT-PRINT";

fn fixture() -> Connection {
    let path = std::env::temp_dir().join(format!(
        "a2a-pending-status-{}-{:?}.db",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let d = db::open(&path).unwrap();
    let ts = "2026-01-01T00:00:00.000Z";
    for a in ["orchestrator", "build"] {
        d.execute(
            "INSERT INTO agents (name, card, created_at, updated_at) VALUES (?, '{}', ?, ?)",
            [a, ts, ts],
        )
        .unwrap();
    }
    d
}

fn task(d: &Connection, id: &str, context: &str) {
    d.execute(
        "INSERT OR IGNORE INTO contexts (id, state, created_at, updated_at) VALUES (?, 'active', 't', 't')",
        [context],
    )
    .unwrap();
    let history = format!(r#"[{{"parts":[{{"text":"{SECRET}"}}]}}]"#);
    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, status_message, created_at, updated_at) VALUES (?, ?, 'orchestrator', 'build', 'completed', ?, ?, 't', 't')",
        rusqlite::params![id, context, history, history],
    )
    .unwrap();
}

fn pending(d: &Connection, id: &str, context: &str, reason: &str, since_secs_ago: i64) {
    task(d, id, context);
    d.execute(
        "INSERT INTO nudges (key, task_id, context_id, target, kind, status, pending_since, reason, last_error, created_at, updated_at) VALUES (?, ?, ?, 'orchestrator', 'requester', 'pending', ?, ?, ?, 't', 't')",
        rusqlite::params![
            format!("{id}:m:requester"),
            id,
            context,
            db::iso_ago_ms(since_secs_ago * 1000),
            reason,
            SECRET
        ],
    )
    .unwrap();
}

fn event(d: &Connection, kind: &str, ago_secs: i64) {
    db::record_event(d, None, None, kind, Some("dispatcher"), Some(SECRET));
    d.execute(
        "UPDATE events SET ts = ? WHERE id = (SELECT MAX(id) FROM events)",
        [db::iso_ago_ms(ago_secs * 1000)],
    )
    .unwrap();
}

#[test]
fn counts_per_reason_the_oldest_age_and_the_last_day_of_events() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "no open session", 60);
    pending(&d, "task-bbbb2", "ctx-b", "no open session", 600);
    pending(&d, "task-cccc3", "ctx-c", "two requester sessions", 30);
    pending(&d, "task-dddd4", "ctx-d", "hop cap", 90);
    event(&d, "pending_gave_up", 10);
    event(&d, "pending_gave_up", 20);
    event(&d, "reopen", 30);
    event(&d, "reopen", 2 * 86_400); // older than a day: not counted
    let v = block(&d);
    assert_eq!(v["waiting"], 4);
    assert_eq!(v["by_reason"]["no open session"], 2);
    assert_eq!(v["by_reason"]["two requester sessions"], 1);
    assert_eq!(v["by_reason"]["hop cap"], 1);
    let oldest = v["oldest_age_secs"].as_i64().unwrap();
    assert!((595..=700).contains(&oldest), "{oldest}");
    assert_eq!(v["last_24h"]["pending_gave_up"], 2);
    assert_eq!(v["last_24h"]["reopen"], 1);
    assert_eq!(v["last_24h"]["pending_expired"], 0);
}

#[test]
fn the_text_lists_reasons_and_a_continue_hint_for_a_hop_capped_row() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "no open session", 120);
    pending(&d, "task-dddd4", "ctx-d", "hop cap", 90);
    event(&d, "reopen_failed", 5);
    let text = lines(&d).join("\n");
    assert!(text.contains("PENDING"), "{text}");
    assert!(text.contains("2 result"), "{text}");
    assert!(text.contains("no open session: 1"), "{text}");
    assert!(text.contains("hop cap: 1"), "{text}");
    assert!(text.contains("run: oc continue ctx-d"), "{text}");
    assert!(text.contains("reopen_failed 1"), "{text}");
    assert!(
        !text.contains("ctx-a"),
        "only the hop-capped context gets a hint: {text}"
    );
}

#[test]
fn no_task_text_and_no_raw_error_column_reach_the_output() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "no open session", 120);
    event(&d, "message_dropped", 5);
    let all = format!("{}{}", block(&d), lines(&d).join("\n"));
    assert!(!all.contains(SECRET), "{all}");
}

#[test]
fn nothing_is_shown_when_nothing_waits_and_nothing_happened() {
    let d = fixture();
    assert!(lines(&d).is_empty());
    assert_eq!(block(&d)["waiting"], 0);
    event(&d, "reopen", 5);
    assert!(
        !lines(&d).is_empty(),
        "an event of the last day is still shown"
    );
}

#[test]
fn reopen_capped_pending_gets_a_hint_naming_its_folder_but_no_fake_command() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "reopen cap", 90);
    d.execute(
        "UPDATE tasks SET directory = '/proj/one' WHERE id = 'task-aaaa1'",
        [],
    )
    .unwrap();
    let text = lines(&d).join("\n");
    assert!(text.contains("/proj/one"), "{text}");
    assert!(text.contains("reopen cap"), "{text}");
    assert!(
        !text.contains("run: oc continue"),
        "reopen cap has no release command: {text}"
    );
    let hints = block(&d)["hints"].as_array().cloned().unwrap_or_default();
    assert!(
        hints
            .iter()
            .any(|h| h.as_str().unwrap().contains("/proj/one")),
        "{hints:?}"
    );
}

#[test]
fn control_characters_in_a_reopen_capped_directory_never_reach_the_hint() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "reopen cap", 90);
    d.execute(
        "UPDATE tasks SET directory = 'bad\u{1b}[31mdir' WHERE id = 'task-aaaa1'",
        [],
    )
    .unwrap();
    let text = lines(&d).join("\n");
    assert!(!text.contains('\u{1b}'), "{text:?}");
}

#[test]
fn a_context_name_with_control_characters_never_becomes_a_hint() {
    let d = fixture();
    pending(&d, "task-aaaa1", "bad\u{1b}[31mctx", "hop cap", 10);
    let text = lines(&d).join("\n");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains("oc continue"), "{text:?}");
}

#[test]
fn only_the_dispatchers_own_reasons_are_printed_and_anything_else_is_other() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "no open session", 60);
    pending(&d, "task-bbbb2", "ctx-b", "owned\u{1b}[31m by someone", 60);
    pending(&d, "task-cccc3", "ctx-c", SECRET, 60);
    pending(
        &d,
        "task-dddd4",
        "ctx-d",
        "reopen not available for claude",
        60,
    );
    let v = block(&d);
    assert_eq!(v["by_reason"]["no open session"], 1);
    assert_eq!(v["by_reason"]["other"], 2);
    assert_eq!(v["by_reason"]["reopen not available for claude"], 1);
    let all = format!("{v}{}", lines(&d).join("\n"));
    assert!(!all.contains(SECRET) && !all.contains('\u{1b}'), "{all:?}");
}

#[test]
fn a_malformed_pending_since_does_not_make_the_oldest_age_enormous() {
    let d = fixture();
    pending(&d, "task-aaaa1", "ctx-a", "no open session", 60);
    pending(&d, "task-bbbb2", "ctx-b", "no open session", 10);
    d.execute(
        "UPDATE nudges SET pending_since = 'garbage' WHERE task_id = 'task-bbbb2'",
        [],
    )
    .unwrap();
    let age = block(&d)["oldest_age_secs"].as_i64().unwrap();
    assert!((55..=120).contains(&age), "{age}");
    d.execute("UPDATE nudges SET pending_since = 'garbage'", [])
        .unwrap();
    assert!(
        block(&d)["oldest_age_secs"].is_null(),
        "nothing parseable, nothing claimed"
    );
    assert_eq!(block(&d)["waiting"], 2, "the rows still count");
}

#[test]
fn tasks_waiting_for_dependencies_are_counted_with_their_oldest_age_and_no_text() {
    let d = fixture();
    task(&d, "dep-00001", "ctx");
    for id in ["waits-001", "waits-002"] {
        task(&d, id, "ctx");
        d.execute(
            "UPDATE tasks SET state = 'submitted', created_at = ? WHERE id = ?",
            [db::iso_ago_ms(7_200_000).as_str(), id],
        )
        .unwrap();
        d.execute(
            "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, 'dep-00001', 't')",
            [id],
        )
        .unwrap();
    }
    let out = lines(&d).join("\n");
    assert!(
        out.contains("BLOCKED: 2 task(s) waiting for dependencies, oldest 2h"),
        "{out}"
    );
    assert!(!out.contains(SECRET));
    let json = block(&d);
    assert_eq!(json["blocked"]["count"], 2);
    assert!(json["blocked"]["oldest_age_secs"].as_i64().unwrap() >= 7_199);
}

#[test]
fn nothing_blocked_prints_no_blocked_line() {
    let d = fixture();
    assert!(lines(&d).iter().all(|l| !l.contains("BLOCKED")));
    assert_eq!(block(&d)["blocked"]["count"], 0);
}

fn retrying_delivery(d: &Connection, id: &str, state: &str) {
    task(d, id, "ctx");
    d.execute("UPDATE tasks SET state = ? WHERE id = ?", [state, id])
        .unwrap();
    d.execute(
        "INSERT INTO nudges (key, task_id, context_id, target, kind, status, attempts, created_at, updated_at) VALUES (?, ?, 'ctx', 'build', 'assignee', 'pending', 1, 't', 't')",
        [format!("{id}:m:assignee").as_str(), id],
    )
    .unwrap();
}

#[test]
fn a_pending_delivery_counts_as_a_retry_only_while_its_task_is_submitted() {
    let d = fixture();
    retrying_delivery(&d, "done-0001", "completed");
    assert_eq!(block(&d)["delivery_retries"], 0);
    assert!(lines(&d).iter().all(|l| !l.contains("DELIVERY RETRIES")));
    retrying_delivery(&d, "retry-001", "submitted");
    assert_eq!(block(&d)["delivery_retries"], 1);
    let out = lines(&d).join("\n");
    assert!(out.contains("DELIVERY RETRIES: 1 in progress"), "{out}");
}

#[test]
fn dead_letters_waiting_for_a_reply_and_deliveries_being_retried_are_counted() {
    let d = fixture();
    task(&d, "dead-0001", "ctx");
    d.execute(
        "UPDATE tasks SET state = 'input-required', dispatch_attempts = 3 WHERE id = 'dead-0001'",
        [],
    )
    .unwrap();
    d.execute("INSERT INTO events (ts, task_id, context_id, kind, agent, detail) VALUES (?, 'dead-0001', 'ctx', 'dead_letter', 'build', 'delivery error')", [db::now()]).unwrap();
    task(&d, "replied-01", "ctx");
    d.execute(
        "UPDATE tasks SET state = 'submitted', dispatch_attempts = 0 WHERE id = 'replied-01'",
        [],
    )
    .unwrap();
    d.execute("INSERT INTO events (ts, task_id, context_id, kind, agent, detail) VALUES (?, 'replied-01', 'ctx', 'dead_letter', 'build', 'x')", [db::now()]).unwrap();
    retrying_delivery(&d, "retry-001", "submitted");
    let out = lines(&d).join("\n");
    assert!(
        out.contains("DEAD-LETTER: 1 task(s) waiting for your reply"),
        "{out}"
    );
    assert!(out.contains("DELIVERY RETRIES: 1 in progress"), "{out}");
    assert!(!out.contains(SECRET));
    let json = block(&d);
    assert_eq!(json["dead_letters"], 1);
    assert_eq!(json["delivery_retries"], 1);
}

#[test]
fn no_dead_letters_and_no_retries_print_nothing() {
    let d = fixture();
    assert!(
        lines(&d)
            .iter()
            .all(|l| !l.contains("DEAD-LETTER") && !l.contains("DELIVERY RETRIES"))
    );
    assert_eq!(block(&d)["dead_letters"], 0);
}
