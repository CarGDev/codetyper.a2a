//! Recovery commands of the requester (retry, reassign) and the acknowledgment of a notification.
use super::{Authorize, ack};
use crate::hub::recover_ops;
use crate::hub::recovery::Policy;
use crate::store::notifications::{self, Seen};
use crate::store::{self, events, executions, tasks};
use rusqlite::Connection;
use serde_json::{Value, json};

pub struct ReopenTask<'a> {
    pub id: &'a str,
    pub by: &'a str,
    /// `executions::RETRY` (same agent) or `executions::REASSIGN` (to `to`).
    pub kind: &'a str,
    pub to: Option<&'a str>,
    pub reason: Option<&'a str>,
    pub expected_revision: Option<i64>,
    pub inspected: bool,
}

/// The requester retries or reassigns a task: reopened in place as a new attempt, inside the same budgets the
/// automatic recovery uses, and never over side effects nobody looked at.
pub fn reopen_task(
    conn: &Connection,
    cmd: &ReopenTask,
    authorize: Authorize,
    as_requester: Authorize,
) -> Result<Value, String> {
    let (id, kind) = (cmd.id, cmd.kind);
    let row = tasks::find(conn, id)?;
    authorize(&row)?;
    if cmd.by != row.from_agent {
        return Err(format!(
            "only the requester '{}' may retry or reassign task {id} (you are '{}')",
            row.from_agent, cmd.by
        ));
    }
    as_requester(&row)?;
    if let Some(want) = cmd.expected_revision.filter(|want| *want != row.version) {
        return Err(format!(
            "revision conflict on task {id}: expected {want}, current {}",
            row.version
        ));
    }
    if matches!(row.state.as_str(), "completed" | "canceled") {
        return Err(format!(
            "task {id} is {}: it cannot be retried or reassigned; create a new task and set referenceTaskIds",
            row.state
        ));
    }
    let policy = Policy::from_env();
    let (retries, reassignments) = executions::used(conn, id)?;
    let (used, max, what) = match kind == executions::REASSIGN {
        true => (reassignments, policy.max_reassignments, "reassignment"),
        false => (retries, policy.max_retries, "retry"),
    };
    if used >= max {
        return Err(format!(
            "the {what} budget of task {id} is spent ({used} of {max}): tell the user what failed instead of trying again"
        ));
    }
    if recover_ops::uninspected_side_effects(conn, id)? && !cmd.inspected {
        return Err(format!(
            "the last attempt at task {id} reported side effects that occurred or are unknown: look at what it changed (get_task view=result), then pass inspected=true"
        ));
    }
    let to = match kind == executions::REASSIGN {
        true => cmd.to.ok_or("'to' is required")?,
        false => row.to_agent.as_str(),
    };
    let done = recover_ops::reopen(
        conn,
        &row,
        &recover_ops::Reopen {
            to,
            kind,
            why: cmd.reason.unwrap_or("requested by the requester"),
            by: cmd.by,
            after_secs: 0,
        },
    )?;
    store::contracts::reset(conn, id)?;
    notifications::acknowledge(conn, id, Seen::Acted, Some(kind))?;
    let mut reply = ack(&tasks::find(conn, id)?);
    reply["execution"] = done;
    Ok(reply)
}

/// The requester confirms it received a task's notification, and optionally what it did about it.
pub fn acknowledge_event(
    conn: &Connection,
    task_id: &str,
    by: &str,
    resolution: Option<&str>,
    authorize: Authorize,
) -> Result<Value, String> {
    let row = tasks::find(conn, task_id)?;
    authorize(&row)?;
    if by != row.from_agent {
        return Err(format!(
            "only the requester '{}' receives the notifications of task {task_id}",
            row.from_agent
        ));
    }
    notifications::acknowledge(conn, task_id, Seen::Read, resolution)?;
    let kind = if resolution.is_some() {
        "notification_resolved"
    } else {
        "notification_acknowledged"
    };
    events::record(
        conn,
        Some(task_id),
        Some(&row.context_id),
        kind,
        Some(by),
        resolution,
    );
    Ok(json!({ "taskId": task_id, "acknowledged": true, "resolved": resolution.is_some() }))
}
