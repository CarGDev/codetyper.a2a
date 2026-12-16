//! The event log: append-only, and the one consistent way a lifecycle step is written down. An event is tied to
//! its task's current execution and to the event of the same task before it (by trigger), so a workflow can be
//! read back as a chain.
use super::StoreError;
use crate::hub::db;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// Record an event. Best effort by design: tracing never fails the operation it describes.
pub fn record(
    conn: &Connection,
    task_id: Option<&str>,
    context_id: Option<&str>,
    kind: &str,
    agent: Option<&str>,
    detail: Option<&str>,
) {
    db::record_event(conn, task_id, context_id, kind, agent, detail);
}

/// Record an event that must exist at most once, whatever is retried: `key` identifies it. `false` when it was
/// already there.
pub fn record_once(
    conn: &Connection,
    key: &str,
    task_id: &str,
    context_id: &str,
    kind: &str,
    agent: &str,
    detail: Option<&str>,
) -> bool {
    conn.execute(
        "INSERT OR IGNORE INTO events (ts, task_id, context_id, kind, agent, detail, idempotency_key, execution_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT current_execution_id FROM tasks WHERE id = ?2))",
        params![db::now(), task_id, context_id, kind, agent, detail, key],
    )
    .is_ok_and(|n| n == 1)
}

/// Everything recorded for a task, oldest first: the lifecycle events with what caused each, and the tool calls
/// made on it. Usage rows are counted, not listed.
pub fn workflow_trace(conn: &Connection, task_id: &str) -> Result<Value, StoreError> {
    let mut st = conn.prepare(
        "SELECT id, event_uuid, ts, kind, agent, detail, execution_id, causation_event_id FROM events
         WHERE task_id = ? AND kind != 'usage' ORDER BY id LIMIT 1000",
    )?;
    let events: Vec<Value> = st
        .query_map([task_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "eventId": r.get::<_, Option<String>>(1)?, "at": r.get::<_, String>(2)?,
                "kind": r.get::<_, String>(3)?, "agent": r.get::<_, Option<String>>(4)?,
                "detail": r.get::<_, Option<String>>(5)?, "executionId": r.get::<_, Option<String>>(6)?,
                "causedBy": r.get::<_, Option<i64>>(7)?,
            }))
        })?
        .collect::<Result<_, _>>()?;
    let mut st = conn.prepare(
        "SELECT tool_name, state, agent, started_at, duration_ms, error FROM tool_executions WHERE task_id = ? ORDER BY started_at, rowid LIMIT 1000",
    )?;
    let tools: Vec<Value> = st
        .query_map([task_id], |r| {
            Ok(json!({
                "tool": r.get::<_, String>(0)?, "state": r.get::<_, String>(1)?, "agent": r.get::<_, Option<String>>(2)?,
                "at": r.get::<_, String>(3)?, "durationMs": r.get::<_, Option<i64>>(4)?, "error": r.get::<_, Option<String>>(5)?,
            }))
        })?
        .collect::<Result<_, _>>()?;
    let usage: (i64, Option<i64>, Option<i64>) = conn.query_row(
        "SELECT COUNT(*), SUM(u.estimated_cost_microusd), SUM(u.actual_cost_microusd) FROM model_usage u JOIN events e ON e.id = u.event_id WHERE e.task_id = ?",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(json!({
        "taskId": task_id, "events": events, "toolCalls": tools,
        "usage": { "rows": usage.0, "estimatedCostMicroUsd": usage.1, "actualCostMicroUsd": usage.2,
                   "note": "a cost the backend did not report is null, not zero" },
    }))
}
