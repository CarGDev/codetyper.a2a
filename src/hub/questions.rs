//! The ledger of blocking questions (`task_questions`, schema v9). A question is the one thing in this system that
//! costs the user's attention, so it is counted: each task may ask a bounded number of times, and every answer is kept
//! so the requester can reuse it instead of asking the user again.
use super::db::now;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// `A2A_MAX_QUESTIONS`: how often one task may move to `input-required`. `0` = no limit.
pub const MAX_QUESTIONS_VAR: &str = "A2A_MAX_QUESTIONS";
/// Twice is enough to settle a real decision and its follow-up; a third round is a task that should have failed
/// with a clear statement of what it needs.
pub const DEFAULT_MAX_QUESTIONS: u32 = 2;
/// A task the requester called trivial has nothing to decide: it may ask once.
pub const TRIVIAL_MAX_QUESTIONS: u32 = 1;
/// The requester's estimates a task may carry in `tasks.size`.
pub const SIZES: [&str; 4] = ["trivial", "small", "medium", "large"];
/// Longest stored question or answer, in characters; the whole text stays in the task history.
const STORED_TEXT_MAX_CHARS: usize = 4_000;
/// Longest question or answer shown again to a requester, in characters.
const SHOWN_TEXT_MAX_CHARS: usize = 240;

/// The configured limit from the variable's text: unset or unreadable is the default, `0` is no limit.
pub fn max_from(value: Option<&str>) -> Option<u32> {
    match value.map(str::trim).and_then(|v| v.parse::<u32>().ok()) {
        Some(0) => None,
        Some(n) => Some(n),
        None => Some(DEFAULT_MAX_QUESTIONS),
    }
}

/// How many questions a task of `size` may ask under the configured limit; `None` = no limit.
pub fn budget_for(size: Option<&str>, configured: Option<u32>) -> Option<u32> {
    let limit = configured?;
    Some(match size {
        Some("trivial") => limit.min(TRIVIAL_MAX_QUESTIONS),
        _ => limit,
    })
}

fn budget_of(conn: &Connection, task_id: &str) -> Option<u32> {
    let size: Option<String> = conn
        .query_row("SELECT size FROM tasks WHERE id = ?", [task_id], |r| {
            r.get(0)
        })
        .ok()
        .flatten();
    let configured = max_from(std::env::var(MAX_QUESTIONS_VAR).ok().as_deref());
    budget_for(size.as_deref(), configured)
}

fn stored(text: &str) -> String {
    text.chars().take(STORED_TEXT_MAX_CHARS).collect()
}

fn shown(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(SHOWN_TEXT_MAX_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// Refused, with what to do instead, once the task has used its question budget.
pub fn check_budget(conn: &Connection, task_id: &str) -> Result<(), String> {
    let asked: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_questions WHERE task_id = ?",
            [task_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if let Some(limit) = budget_of(conn, task_id)
        && asked >= limit
    {
        return Err(format!(
            "question budget spent: task {task_id} already asked {asked} time(s) (limit {limit}). Do not ask again: \
             take the safest reversible default, name it under SUMMARY as `ASSUMED:` and finish the task. If no safe \
             default exists, finish with state failed and list exactly what you need."
        ));
    }
    Ok(())
}

/// Record that `agent` asks on `task_id`. Refused once the task has used its budget.
pub fn ask(
    conn: &Connection,
    task_id: &str,
    context_id: &str,
    agent: &str,
    question: &str,
) -> Result<(), String> {
    check_budget(conn, task_id)?;
    conn.execute(
        "INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at) VALUES (?,?,?,?,?)",
        params![task_id, context_id, agent, stored(question), now()],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The requester replied: every open question of the task is answered by that reply.
pub fn answer(conn: &Connection, task_id: &str, by: &str, text: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE task_questions SET state='answered', answer=?, answered_by=?, answered_at=? WHERE task_id=? AND state='open'",
        params![stored(text), by, now(), task_id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The task ended: a question nobody answered is closed, not left open for ever.
pub fn close(conn: &Connection, task_id: &str) -> Result<(), String> {
    close_as(conn, task_id, "task-ended")
}

/// Close every open question of the task and say why (`task-ended`, `superseded`, `canceled`, `expired`).
pub fn close_as(conn: &Connection, task_id: &str, resolution: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE task_questions SET state='closed', resolution=?, answered_at=? WHERE task_id=? AND state='open'",
        params![resolution, now(), task_id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The answer reached the execution that asked (its session was prompted again): the question is settled.
pub fn mark_delivered(conn: &Connection, task_id: &str) -> Result<usize, String> {
    conn.execute(
        "UPDATE task_questions SET state='closed', resolution='delivered', delivered_at=? WHERE task_id=? AND state='answered'",
        params![now(), task_id],
    )
    .map_err(|e| e.to_string())
}

/// The newest answered questions of the task's context, other than its own: what the user already decided there.
/// Only tasks of the same requester in the same folder count. A context id is a free text any sender may reuse, so
/// it alone must never let one project read another's answers.
pub fn earlier_answers(conn: &Connection, task_id: &str, limit: usize) -> Vec<Value> {
    let Ok(mut st) = conn.prepare(
        "SELECT q.question, q.answer FROM task_questions q
           JOIN tasks other ON other.id = q.task_id
           JOIN tasks mine ON mine.id = ?1
          WHERE q.context_id = mine.context_id AND q.task_id != mine.id AND q.state = 'answered'
            AND other.from_agent = mine.from_agent
            AND COALESCE(other.directory, '') = COALESCE(mine.directory, '')
            AND COALESCE(other.from_directory, '') = COALESCE(mine.from_directory, '')
          ORDER BY q.id DESC LIMIT ?2",
    ) else {
        return Vec::new();
    };
    st.query_map(params![task_id, limit as i64], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })
    .map(|rows| {
        rows.flatten()
            .map(|(q, a)| json!({ "question": shown(&q), "answer": shown(&a.unwrap_or_default()) }))
            .collect()
    })
    .unwrap_or_default()
}

/// A size the requester may give a task; anything else is refused by name.
pub fn checked_size(size: Option<&str>) -> Result<Option<&str>, String> {
    match size {
        None => Ok(None),
        Some(given) if SIZES.contains(&given) => Ok(Some(given)),
        Some(other) => Err(format!(
            "invalid size '{other}'; use one of {}",
            SIZES.join(", ")
        )),
    }
}

/// `A2A_QUESTION_ESCALATE_SECS`: an open question nobody answered for this long is handed to the user (default half
/// an hour; `0` = never). `A2A_QUESTION_EXPIRE_SECS`: after this long it expires and its task fails with what it
/// was waiting for (default `0` = never: a question waits as long as it takes).
pub const ESCALATE_SECS_VAR: &str = "A2A_QUESTION_ESCALATE_SECS";
pub const EXPIRE_SECS_VAR: &str = "A2A_QUESTION_EXPIRE_SECS";
const DEFAULT_ESCALATE_SECS: i64 = 1800;

fn secs(name: &str, default: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n >= 0)
        .unwrap_or(default)
}

/// Open questions that are overdue for the user: marked escalated (once) and returned as `(question id, task id)`.
pub fn escalate_overdue(conn: &Connection) -> Result<Vec<(i64, String)>, String> {
    let after = secs(ESCALATE_SECS_VAR, DEFAULT_ESCALATE_SECS);
    if after == 0 {
        return Ok(Vec::new());
    }
    let before = super::db::iso_ago_ms(after * 1000);
    let mut st = conn
        .prepare("SELECT id, task_id FROM task_questions WHERE state = 'open' AND escalated_at IS NULL AND asked_at < ? ORDER BY id LIMIT 50")
        .map_err(|e| e.to_string())?;
    let due: Vec<(i64, String)> = st
        .query_map([&before], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    drop(st);
    for (id, _) in &due {
        conn.execute(
            "UPDATE task_questions SET authority = 'human', escalated_at = ? WHERE id = ? AND state = 'open'",
            params![now(), id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(due)
}

/// Open questions past their own `expires_at`, or past the configured age: `(question id, task id, seconds waited)`.
/// They are only listed here; closing one goes with failing its task, which the caller does in one step.
pub fn overdue_for_expiry(conn: &Connection) -> Result<Vec<(i64, String, i64)>, String> {
    let after = secs(EXPIRE_SECS_VAR, 0);
    let ts = now();
    let before = match after {
        0 => String::new(),
        n => super::db::iso_ago_ms(n * 1000),
    };
    let mut st = conn
        .prepare(
            "SELECT id, task_id, asked_at FROM task_questions WHERE state = 'open'
               AND ((expires_at IS NOT NULL AND expires_at <= ?1) OR (?2 != '' AND asked_at < ?2)) ORDER BY id LIMIT 50",
        )
        .map_err(|e| e.to_string())?;
    let due = st
        .query_map(params![ts, before], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|(id, task, asked)| {
            (
                id,
                task,
                (super::db::parse_ms(&ts) - super::db::parse_ms(&asked)).max(0) / 1000,
            )
        })
        .collect();
    Ok(due)
}

#[path = "question_broker.rs"]
pub mod broker;

#[cfg(test)]
#[path = "../../tests/unit/hub/questions_tests.rs"]
mod tests;
