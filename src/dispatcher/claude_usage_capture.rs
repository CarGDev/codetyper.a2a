//! Tokens and cost of one headless Claude turn, read from its `result` event and kept as a `claude_turn` event of the
//! task. It is NOT a `usage` event: the transcript ingester already counts the same turn in `oc stats`, so a second
//! `usage` row would count it twice (and, with no source, as opencode).
use rusqlite::Connection;
use serde_json::{Value, json};

#[derive(Debug, Default, PartialEq)]
pub(super) struct TurnUsage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_creation: Option<i64>,
    pub cache_read: Option<i64>,
    pub cost_usd: Option<f64>,
    pub turns: Option<i64>,
    pub model: Option<String>,
}

/// A token count: a non-negative whole number, else nothing.
fn count(v: &Value) -> Option<i64> {
    v.as_i64().filter(|n| *n >= 0)
}

/// The usage of the last `result` event in a turn's stream-json output; `None` when there is none or it carries
/// nothing usable. Field names are those of the Claude Code SDK result message (UNVERIFIED against a live run), and
/// every one is optional.
pub(super) fn parse_turn_usage(stdout: &str) -> Option<TurnUsage> {
    let result = stdout
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["type"] == "result")?;
    let usage = &result["usage"];
    let parsed = TurnUsage {
        input: count(&usage["input_tokens"]),
        output: count(&usage["output_tokens"]),
        cache_creation: count(&usage["cache_creation_input_tokens"]),
        cache_read: count(&usage["cache_read_input_tokens"]),
        cost_usd: result["total_cost_usd"].as_f64().filter(|c| *c >= 0.0),
        turns: count(&result["num_turns"]),
        model: result["modelUsage"]
            .as_object()
            .and_then(|m| m.keys().next())
            .cloned(),
    };
    (parsed != TurnUsage::default()).then_some(parsed)
}

/// Record one turn as a `claude_turn` event of the task. Best effort; a task that does not exist is skipped.
pub(super) fn record_turn(
    conn: &Connection,
    task_id: &str,
    agent: &str,
    session: &str,
    usage: &TurnUsage,
) -> bool {
    let context: Option<String> = conn
        .query_row(
            "SELECT context_id FROM tasks WHERE id = ?",
            [task_id],
            |r| r.get(0),
        )
        .ok();
    let Some(context) = context else {
        return false;
    };
    let detail = json!({
        "session": session, "turns": usage.turns, "cache_creation": usage.cache_creation,
        "cache_read": usage.cache_read, "source": "result-event",
    })
    .to_string();
    conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, tokens_cache_read, tokens_cache_write, cost_usd, model)
         VALUES (?, ?, ?, 'claude_turn', ?, ?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            crate::hub::db::now(), task_id, context, agent, detail, usage.input, usage.output, usage.cache_read,
            usage.cache_creation, usage.cost_usd, usage.model
        ],
    )
    .is_ok()
}

/// After a turn: keep its usage as an event of its task, when there is a database to keep it in, a task and a usable
/// result event. Never fails the caller.
pub(super) fn record_run(
    db: Option<&std::path::Path>,
    task: Option<&str>,
    agent: &str,
    session: &str,
    stdout: &str,
) {
    let (Some(db), Some(task), Some(usage)) = (db, task, parse_turn_usage(stdout)) else {
        return;
    };
    if let Ok(conn) = crate::hub::db::open_after_migration(db) {
        record_turn(&conn, task, agent, session, &usage);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_usage_capture_tests.rs"]
mod tests;
