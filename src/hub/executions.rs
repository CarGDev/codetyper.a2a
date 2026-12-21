//! Execution attempts (`task_executions`, schema v10). A task is the logical unit of work and keeps its id, its
//! requester and its history for its whole life; an execution is one attempt at it by one agent. A retry or a
//! reassignment opens a new attempt and releases the old one, which stays for auditing. `tasks.current_execution_id`
//! is the fence: only the current attempt may change the task.
//!
//! The attempt's state follows the task's through a trigger (`migrations_v10`), so this file only opens, binds and
//! reads attempts.
use super::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

/// Why an attempt was opened.
pub const INITIAL: &str = "initial";
pub const RETRY: &str = "retry";
pub const REASSIGN: &str = "reassign";

/// Task states in which an attempt is still in progress.
pub const ACTIVE_TASK_STATES: [&str; 4] =
    ["submitted", "working", "input-required", "auth-required"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    pub id: String,
    pub task_id: String,
    pub attempt: i64,
    pub agent: String,
    pub session_id: Option<String>,
    pub state: String,
    pub reason: String,
}

const COLUMNS: &str = "id, task_id, attempt, agent, session_id, state, reason";

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Execution> {
    Ok(Execution {
        id: r.get(0)?,
        task_id: r.get(1)?,
        attempt: r.get(2)?,
        agent: r.get(3)?,
        session_id: r.get(4)?,
        state: r.get(5)?,
        reason: r.get(6)?,
    })
}

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

fn state_for(task_state: &str) -> &'static str {
    match task_state {
        "submitted" => "queued",
        "working" => "running",
        "input-required" | "auth-required" => "waiting_for_input",
        "completed" => "completed",
        "failed" => "failed",
        _ => "canceled",
    }
}

/// The attempt that currently owns the task, if one was opened.
pub fn current(conn: &Connection, task_id: &str) -> Result<Option<Execution>, String> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM task_executions WHERE id = (SELECT current_execution_id FROM tasks WHERE id = ?)"
        ),
        [task_id],
        from_row,
    )
    .optional()
    .map_err(db_err)
}

fn insert(
    conn: &Connection,
    task_id: &str,
    agent: &str,
    state: &str,
    reason: &str,
    previous: Option<&str>,
) -> Result<Execution, String> {
    let attempt: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(attempt), 0) + 1 FROM task_executions WHERE task_id = ?",
            [task_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let id = Uuid::new_v4().to_string();
    let checksum: Option<String> = conn
        .query_row(
            "SELECT json_extract(card, '$.checksum') FROM agents WHERE name = ?",
            [agent],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .flatten();
    conn.execute(
        "INSERT INTO task_executions (id, task_id, attempt, agent, state, reason, previous_execution_id, agent_checksum, created_at)
         VALUES (?,?,?,?,?,?,?,?,?)",
        params![id, task_id, attempt, agent, state, reason, previous, checksum, now()],
    )
    .map_err(db_err)?;
    conn.execute(
        "UPDATE tasks SET current_execution_id = ? WHERE id = ?",
        params![id, task_id],
    )
    .map_err(db_err)?;
    Ok(Execution {
        id,
        task_id: task_id.to_owned(),
        attempt,
        agent: agent.to_owned(),
        session_id: None,
        state: state.to_owned(),
        reason: reason.to_owned(),
    })
}

/// The task's current attempt, opened now when the task has none (a task created before v10, or by a writer that
/// does not know about attempts). Idempotent.
pub fn ensure_current(conn: &Connection, task_id: &str) -> Result<Execution, String> {
    if let Some(found) = current(conn, task_id)? {
        return Ok(found);
    }
    let (agent, state): (String, String) = conn
        .query_row(
            "SELECT to_agent, state FROM tasks WHERE id = ?",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_err)?;
    insert(conn, task_id, &agent, state_for(&state), INITIAL, None)
}

/// Open the next attempt for `agent` and make it current. The attempt it replaces is released unless it already
/// ended, so from here on it can no longer change the task.
pub fn open_next(
    conn: &Connection,
    task_id: &str,
    agent: &str,
    reason: &str,
) -> Result<Execution, String> {
    let previous = ensure_current(conn, task_id)?;
    conn.execute(
        "UPDATE task_executions SET state = 'released', completed_at = ? WHERE id = ?
           AND state NOT IN ('completed','failed','expired','canceled','released')",
        params![now(), previous.id],
    )
    .map_err(db_err)?;
    insert(conn, task_id, agent, "queued", reason, Some(&previous.id))
}

/// Record which session was handed the current attempt (the dispatcher knows; the model never has to).
pub fn bind_session(
    conn: &Connection,
    task_id: &str,
    session: &str,
    backend: Option<&str>,
) -> Result<(), String> {
    let execution = ensure_current(conn, task_id)?;
    conn.execute(
        "UPDATE task_executions SET session_id = ?, backend = COALESCE(?, backend) WHERE id = ?",
        params![session, backend, execution.id],
    )
    .map(|_| ())
    .map_err(db_err)
}

/// Ids of the open tasks whose current attempt runs in `session`, newest first.
pub fn tasks_of_session(conn: &Connection, session: &str) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare(
            "SELECT t.id FROM tasks t JOIN task_executions e ON e.id = t.current_execution_id
             WHERE e.session_id = ? AND t.state IN ('submitted','working','input-required','auth-required')
             ORDER BY t.updated_at DESC",
        )
        .map_err(db_err)?;
    let ids = st
        .query_map([session], |r| r.get(0))
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(ids)
}

/// `(retries, reassignments)` the task has used: attempts opened for those reasons.
pub fn used(conn: &Connection, task_id: &str) -> Result<(u32, u32), String> {
    conn.query_row(
        "SELECT COALESCE(SUM(reason = 'retry'), 0), COALESCE(SUM(reason = 'reassign'), 0)
         FROM task_executions WHERE task_id = ?",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .map_err(db_err)
}

/// Keep why an attempt failed on the attempt itself, so the history of a recovered task still says it.
pub fn set_failure(conn: &Connection, id: &str, code: &str, reason: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE task_executions SET failure_code = ?, failure_reason = ? WHERE id = ?",
        params![code, reason, id],
    )
    .map(|_| ())
    .map_err(db_err)
}

/// The fence. `claimed` is the execution id a caller says it acts for and `session` the session the transport
/// proved, when either is known. A caller that names an attempt other than the current one, or that provably runs
/// in a session other than the one the current attempt was handed to, is stale and is refused.
pub fn check_fence(
    conn: &Connection,
    task_id: &str,
    claimed: Option<&str>,
    session: Option<&str>,
) -> Result<Execution, String> {
    let execution = ensure_current(conn, task_id)?;
    if let Some(claimed) = claimed.filter(|c| *c != execution.id) {
        return Err(format!(
            "stale execution: {claimed} is no longer the current attempt of task {task_id} (attempt {} is). \
             Stop working on it and call get_current_task.",
            execution.attempt
        ));
    }
    if let (Some(caller), Some(bound)) = (session, execution.session_id.as_deref())
        && caller != bound
    {
        return Err(format!(
            "stale execution: task {task_id} is now run by another session (attempt {}). Stop working on it and \
             call get_current_task.",
            execution.attempt
        ));
    }
    Ok(execution)
}

pub fn to_json(e: &Execution) -> Value {
    json!({
        "id": e.id, "attempt": e.attempt, "agent": e.agent, "state": e.state, "reason": e.reason,
        "sessionId": e.session_id,
    })
}

/// Every attempt of a task, oldest first, with why each one ended.
pub fn history(conn: &Connection, task_id: &str) -> Result<Vec<Value>, String> {
    let mut st = conn
        .prepare(
            "SELECT id, attempt, agent, state, reason, session_id, backend, failure_code, failure_reason,
                    agent_checksum, created_at, started_at, completed_at
             FROM task_executions WHERE task_id = ? ORDER BY attempt",
        )
        .map_err(db_err)?;
    let rows = st
        .query_map([task_id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "attempt": r.get::<_, i64>(1)?,
                "agent": r.get::<_, String>(2)?, "state": r.get::<_, String>(3)?,
                "reason": r.get::<_, String>(4)?, "sessionId": r.get::<_, Option<String>>(5)?,
                "backend": r.get::<_, Option<String>>(6)?,
                "failureCode": r.get::<_, Option<String>>(7)?,
                "failureReason": r.get::<_, Option<String>>(8)?,
                "agentChecksum": r.get::<_, Option<String>>(9)?,
                "createdAt": r.get::<_, String>(10)?, "startedAt": r.get::<_, Option<String>>(11)?,
                "completedAt": r.get::<_, Option<String>>(12)?,
            }))
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

#[cfg(test)]
#[path = "../../tests/unit/hub/executions_tests.rs"]
mod tests;
