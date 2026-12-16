//! Typed task results (`task_reports`; the rows of its files, evidence and blockers follow by trigger).
use super::StoreError;
use crate::hub::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

pub struct NewReport<'a> {
    pub id: &'a str,
    pub task_id: &'a str,
    pub execution_id: &'a str,
    pub agent: &'a str,
    pub outcome: &'a str,
    pub summary: &'a str,
    pub failure_code: Option<&'a str>,
    pub recoverable: bool,
    pub side_effects: &'a str,
    pub payload: &'a Value,
}

pub fn insert(conn: &Connection, report: &NewReport) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO task_reports (id, task_id, execution_id, agent, outcome, summary, failure_code, recoverable, side_effects, payload, created_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        params![
            report.id, report.task_id, report.execution_id, report.agent, report.outcome, report.summary,
            report.failure_code, report.recoverable, report.side_effects, report.payload.to_string(), now()
        ],
    )?;
    Ok(())
}

/// The newest report of a task: its payload, the attempt that made it and when.
pub fn latest(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<(Value, Option<String>, String)>, StoreError> {
    let found: Option<(String, Option<String>, String)> = conn
        .query_row(
            "SELECT payload, execution_id, created_at FROM task_reports WHERE task_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(found.map(|(payload, execution, at)| {
        (
            serde_json::from_str(&payload).unwrap_or_default(),
            execution,
            at,
        )
    }))
}

/// Did the task's current attempt already report this outcome? Then reporting it again is the same completion.
pub fn already_reported(
    conn: &Connection,
    task_id: &str,
    outcome: &str,
) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM task_reports WHERE task_id = ?1 AND outcome = ?2
               AND execution_id = (SELECT current_execution_id FROM tasks WHERE id = ?1)",
            params![task_id, outcome],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}
