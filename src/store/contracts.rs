//! Task contracts (`task_criteria`): what must be true for a task to count as done, apart from the assignee saying
//! so. A criterion is `pending` until somebody other than the assignee, or a check the harness ran itself, settles
//! it; how it was settled is kept with it.
use super::StoreError;
use crate::hub::db::now;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub const KINDS: [&str; 3] = ["acceptance", "deliverable", "constraint"];

pub struct NewCriterion<'a> {
    pub kind: &'a str,
    pub text: &'a str,
    /// A shell command whose exit code decides the criterion, for the harness to run when that is switched on.
    pub check_command: Option<&'a str>,
}

pub fn insert(
    conn: &Connection,
    task_id: &str,
    criteria: &[NewCriterion],
) -> Result<(), StoreError> {
    let ts = now();
    for (position, criterion) in criteria.iter().enumerate() {
        conn.execute(
            "INSERT INTO task_criteria (id, task_id, position, kind, text, check_command, created_at) VALUES (?,?,?,?,?,?,?)",
            params![Uuid::new_v4().to_string(), task_id, position as i64, criterion.kind, criterion.text, criterion.check_command, ts],
        )?;
    }
    Ok(())
}

pub fn list(conn: &Connection, task_id: &str) -> Result<Vec<Value>, StoreError> {
    let mut st = conn.prepare(
        "SELECT id, kind, text, check_command, status, evidence, verified_by, verified_how, verified_at
         FROM task_criteria WHERE task_id = ? ORDER BY position",
    )?;
    let rows = st
        .query_map([task_id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?,
                "checkCommand": r.get::<_, Option<String>>(3)?, "status": r.get::<_, String>(4)?,
                "evidence": r.get::<_, Option<String>>(5)?, "verifiedBy": r.get::<_, Option<String>>(6)?,
                "verifiedHow": r.get::<_, Option<String>>(7)?, "verifiedAt": r.get::<_, Option<String>>(8)?,
            }))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub fn has_contract(conn: &Connection, task_id: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM task_criteria WHERE task_id = ?)",
        [task_id],
        |r| r.get(0),
    )?)
}

/// `(pending, failed)` criteria still standing between the task and done.
pub fn open_counts(conn: &Connection, task_id: &str) -> Result<(i64, i64), StoreError> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(status = 'pending'), 0), COALESCE(SUM(status = 'failed'), 0) FROM task_criteria WHERE task_id = ?",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// Settle one criterion of the task. `false` when the task has no criterion with that id.
pub fn settle(
    conn: &Connection,
    task_id: &str,
    criterion_id: &str,
    status: &str,
    evidence: Option<&str>,
    by: &str,
    how: &str,
) -> Result<bool, StoreError> {
    let changed = conn.execute(
        "UPDATE task_criteria SET status = ?, evidence = ?, verified_by = ?, verified_how = ?, verified_at = ? WHERE id = ? AND task_id = ?",
        params![status, evidence, by, how, now(), criterion_id, task_id],
    )?;
    Ok(changed == 1)
}

/// A new attempt must prove everything again: every criterion goes back to pending, its last verdict kept as text.
pub fn reset(conn: &Connection, task_id: &str) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_criteria SET status = 'pending', verified_by = NULL, verified_how = NULL, verified_at = NULL,
           evidence = CASE WHEN evidence IS NULL THEN NULL ELSE 'previous attempt: ' || evidence END
         WHERE task_id = ? AND status != 'waived'",
        [task_id],
    )?;
    Ok(())
}

/// `(task id, criterion id, command, directory)` of a check that is still to be run.
pub type PendingCheck = (String, String, String, Option<String>);

/// Criteria with a check command that are still pending, across tasks that wait for verification:
/// `(task id, criterion id, command, directory)`.
pub fn pending_commands(conn: &Connection) -> Result<Vec<PendingCheck>, StoreError> {
    let mut st = conn.prepare(
        "SELECT c.task_id, c.id, c.check_command, t.directory FROM task_criteria c JOIN tasks t ON t.id = c.task_id
         WHERE t.state = 'verifying' AND c.status = 'pending' AND c.check_command IS NOT NULL ORDER BY t.updated_at, c.position LIMIT 20",
    )?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// How often the task was sent back for repair, and one more.
pub fn count_repair(conn: &Connection, task_id: &str) -> Result<i64, StoreError> {
    conn.execute(
        "UPDATE tasks SET repairs = repairs + 1 WHERE id = ?",
        [task_id],
    )?;
    Ok(
        conn.query_row("SELECT repairs FROM tasks WHERE id = ?", [task_id], |r| {
            r.get(0)
        })?,
    )
}

pub fn repairs(conn: &Connection, task_id: &str) -> Result<i64, StoreError> {
    Ok(
        conn.query_row("SELECT repairs FROM tasks WHERE id = ?", [task_id], |r| {
            r.get(0)
        })?,
    )
}
