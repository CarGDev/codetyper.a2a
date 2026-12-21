//! Retry, reassignment and automatic recovery as plain steps on a connection, so the hub's tools and the
//! dispatcher's tick use the same code. A task is never rebuilt from its text: it is reopened in place with a new
//! execution attempt, so its id, requester, parent, context, history, requirements, dependencies and artifacts are
//! simply still there. Every step runs inside the caller's transaction.
use super::db::{self, TaskRow, iso_ago_ms, now};
use super::recovery::{self, Decision, Failure, Policy, SideEffects};
use super::{capabilities, executions, failure, questions};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

/// States a task can be reopened from. `completed` is final and `canceled` was somebody's decision.
const REOPENABLE: [&str; 6] = [
    "failed",
    "rejected",
    "submitted",
    "working",
    "input-required",
    "auth-required",
];
/// Names that are never an assignee.
const NOT_ASSIGNEES: [&str; 3] = ["any", "orchestrator", "gentle-orchestrator"];
/// The message field that marks a hub-written note (an agent's message is built from its name and parts only).
pub const HUB_MARKER: &str = "hubReason";

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

pub struct Reopen<'a> {
    pub to: &'a str,
    /// `executions::RETRY` or `executions::REASSIGN`.
    pub kind: &'a str,
    pub why: &'a str,
    /// Who decided: an agent name, or `hub` for the recovery policy.
    pub by: &'a str,
    pub after_secs: u64,
}

/// The capabilities the requester asked for when it created the task.
pub fn required_capabilities(conn: &Connection, task_id: &str) -> Result<Vec<String>, String> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT required_capabilities FROM tasks WHERE id = ?",
            [task_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .flatten();
    Ok(stored
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default())
}

/// `(outcome, side effects)` of the newest report of the task, if it has one.
fn latest_report(conn: &Connection, task_id: &str) -> Result<Option<(String, String)>, String> {
    conn.query_row(
        "SELECT outcome, side_effects FROM task_reports WHERE task_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db_err)
}

/// Did the last attempt leave side effects nobody has looked at? Only a report that says "none" clears it.
pub fn uninspected_side_effects(conn: &Connection, task_id: &str) -> Result<bool, String> {
    Ok(latest_report(conn, task_id)?.is_some_and(|(_, effects)| effects != "none"))
}

/// Reopen `row` for `to` with a new execution attempt. Refuses what must not be reopened; changes nothing then.
pub fn reopen(conn: &Connection, row: &TaskRow, request: &Reopen) -> Result<Value, String> {
    let id = &row.id;
    if !REOPENABLE.contains(&row.state.as_str()) {
        return Err(format!(
            "task {id} is {}: it cannot be retried or reassigned; create a new task and set referenceTaskIds",
            row.state
        ));
    }
    if NOT_ASSIGNEES.contains(&request.to) || request.to == row.from_agent {
        return Err(format!(
            "'{}' cannot be the assignee of task {id}",
            request.to
        ));
    }
    let required = required_capabilities(conn, id)?;
    let statuses = capabilities::evaluate(conn, request.to, &required)?;
    let blocking = capabilities::blocking(&statuses);
    if !blocking.is_empty() {
        return Err(format!(
            "{}: '{}' cannot take task {id}: {}",
            failure::REQUIRED_CAPABILITY_UNAVAILABLE,
            request.to,
            blocking.join(", ")
        ));
    }
    db::ensure_agent(conn, request.to).map_err(db_err)?;
    let execution = executions::open_next(conn, id, request.to, request.kind)?;
    questions::close_as(conn, id, "superseded")?;
    let ts = now();
    let not_before =
        (request.after_secs > 0).then(|| iso_ago_ms(-(request.after_secs as i64) * 1000));
    let text = format!(
        "{kind}: attempt {attempt} of this task goes to \"{to}\" ({why}). The task id, requester, requirements, \
         history and artifacts are unchanged: read them with get_task, do not ask for them again.",
        kind = request.kind,
        attempt = execution.attempt,
        to = request.to,
        why = request.why,
    );
    let message = json!({
        "messageId": Uuid::new_v4().to_string(), "role": "agent", "from": "hub", HUB_MARKER: request.kind,
        "parts": [{ "text": text }], "timestamp": ts, "taskId": id,
    });
    let mut history: Value = serde_json::from_str(&row.history).unwrap_or_else(|_| json!([]));
    if let Some(list) = history.as_array_mut() {
        list.push(message.clone());
    }
    let changed = conn
        .execute(
            "UPDATE tasks SET state='submitted', to_agent=?, claimed_by=NULL, lease_expires_at=NULL, lease_retried=0,
               dispatch_attempts=0, completed_at=NULL, not_before=?, status_message=?, history=?, updated_at=?,
               version=version+1 WHERE id=? AND version=?",
            params![request.to, not_before, message.to_string(), history.to_string(), ts, id, row.version],
        )
        .map_err(db_err)?;
    if changed != 1 {
        return Err(format!(
            "task {id} changed while it was being reopened; read it again"
        ));
    }
    let detail = json!({
        "from": row.to_agent, "to": request.to, "attempt": execution.attempt, "by": request.by,
        "reason": request.why, "notBefore": not_before, "executionId": execution.id,
    });
    let kind = if request.kind == executions::REASSIGN {
        "task_reassigned"
    } else {
        "task_retried"
    };
    db::record_event(
        conn,
        Some(id),
        Some(&row.context_id),
        kind,
        Some(request.by),
        Some(&detail.to_string()),
    );
    Ok(detail)
}

/// What the model use recorded for the task cost so far, estimated or billed, in millionths of a dollar. A backend
/// that reports no cost contributes nothing: unknown is not counted as free or as expensive.
fn spent_microusd(conn: &Connection, task_id: &str) -> Result<u64, String> {
    conn.query_row(
        "SELECT COALESCE(SUM(COALESCE(u.actual_cost_microusd, u.estimated_cost_microusd, 0)), 0)
         FROM model_usage u JOIN events e ON e.id = u.event_id WHERE e.task_id = ?",
        [task_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|total| total.max(0) as u64)
    .map_err(db_err)
}

/// What the hub knows about a failure when it decides.
pub struct Failed<'a> {
    pub code: &'a str,
    pub recoverable: bool,
    pub side_effects: SideEffects,
    pub observed: bool,
    pub missing_capabilities: &'a [String],
}

/// Apply the recovery policy to a task that just failed. Returns what was done; a failure that is left with the
/// requester says why. The decision is always written down as a `recovery_decision` event.
pub fn recover(
    conn: &Connection,
    row: &TaskRow,
    failed: &Failed,
    policy: &Policy,
) -> Result<Value, String> {
    let (retries_used, reassignments_used) = executions::used(conn, &row.id)?;
    let decision = recovery::decide(
        policy,
        &Failure {
            code: failed.code,
            recoverable: failed.recoverable,
            side_effects: failed.side_effects,
            retries_used,
            reassignments_used,
            observed: failed.observed,
            age_secs: ((db::parse_ms(&now()) - db::parse_ms(&row.created_at)).max(0) / 1000) as u64,
            cost_microusd: spent_microusd(conn, &row.id)?,
        },
    );
    let outcome = match decision {
        Decision::Notify(reason) => json!({ "action": "notify_requester", "reason": reason }),
        Decision::Retry { after_secs } => {
            let done = reopen(
                conn,
                row,
                &Reopen {
                    to: &row.to_agent,
                    kind: executions::RETRY,
                    why: failed.code,
                    by: "hub",
                    after_secs,
                },
            )?;
            json!({ "action": "retry", "detail": done })
        }
        Decision::Reassign => reassign_to_compatible(conn, row, failed)?,
    };
    let mut audit = outcome.clone();
    audit["code"] = json!(failed.code);
    audit["observed"] = json!(failed.observed);
    db::record_event(
        conn,
        Some(&row.id),
        Some(&row.context_id),
        "recovery_decision",
        Some("hub"),
        Some(&audit.to_string()),
    );
    Ok(outcome)
}

fn reassign_to_compatible(
    conn: &Connection,
    row: &TaskRow,
    failed: &Failed,
) -> Result<Value, String> {
    let mut required = required_capabilities(conn, &row.id)?;
    for missing in failed.missing_capabilities {
        if !required.contains(missing) {
            required.push(missing.clone());
        }
    }
    if required.is_empty() {
        return Ok(json!({
            "action": "notify_requester",
            "reason": "the task names no required capability, so the hub cannot choose another agent for it",
        }));
    }
    // What the assignee reported missing is kept on the task, so every later check uses the same list.
    conn.execute(
        "UPDATE tasks SET required_capabilities = ? WHERE id = ?",
        params![json!(required).to_string(), row.id],
    )
    .map_err(db_err)?;
    let mut excluded = vec![row.to_agent.as_str(), row.from_agent.as_str()];
    excluded.extend(NOT_ASSIGNEES);
    let found = capabilities::candidates(conn, &required, &excluded)?;
    let Some((agent, statuses)) = found.first() else {
        return Ok(json!({
            "action": "notify_requester",
            "reason": "no other agent is known to have every required capability",
            "requiredCapabilities": required,
        }));
    };
    let done = reopen(
        conn,
        row,
        &Reopen {
            to: agent,
            kind: executions::REASSIGN,
            why: failed.code,
            by: "hub",
            after_secs: 0,
        },
    )?;
    Ok(
        json!({ "action": "reassign", "detail": done, "capabilityCheck": capabilities::to_json(statuses) }),
    )
}

/// Failures the dispatcher wrote itself (a delivery that never reached anybody, a missing agent) are recovered here,
/// once per failed attempt: the code comes from the dispatcher's own message, never from an agent. Returns how many
/// tasks were looked at.
pub fn recover_observed(conn: &Connection, policy: &Policy) -> Result<usize, String> {
    let rows = db::tasks(
        conn,
        "WHERE state = 'failed' AND updated_at > ? AND NOT EXISTS (SELECT 1 FROM events e WHERE e.task_id = tasks.id
           AND e.kind = 'recovery_decision' AND e.ts >= tasks.updated_at) ORDER BY updated_at LIMIT 50",
        &[&iso_ago_ms(24 * 3600 * 1000)],
    )?;
    let mut seen = 0;
    for row in rows {
        let message: Value =
            serde_json::from_str(row.status_message.as_deref().unwrap_or("{}")).unwrap_or_default();
        if message["from"] != "dispatcher" {
            continue;
        }
        let text = message["parts"][0]["text"].as_str().unwrap_or_default();
        let Some(code) = failure::classify_system_text(text) else {
            continue;
        };
        seen += 1;
        // Only a failure in which no turn ever started is known to have changed nothing.
        let never_started = code == failure::SESSION_DISCONNECTED || text.starts_with("no_agent");
        conn.execute_batch("BEGIN IMMEDIATE").map_err(db_err)?;
        let execution = executions::ensure_current(conn, &row.id)
            .and_then(|e| executions::set_failure(conn, &e.id, code, text));
        let done = execution.and_then(|()| {
            recover(
                conn,
                &row,
                &Failed {
                    code,
                    recoverable: true,
                    side_effects: SideEffects::Unknown,
                    observed: never_started,
                    missing_capabilities: &[],
                },
                policy,
            )
        });
        match done {
            Ok(_) => conn.execute_batch("COMMIT").map_err(db_err)?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK");
                // written outside the rolled-back transaction, so the task is not looked at again every tick
                let detail = json!({ "action": "notify_requester", "reason": err, "code": code });
                db::record_event(
                    conn,
                    Some(&row.id),
                    Some(&row.context_id),
                    "recovery_decision",
                    Some("hub"),
                    Some(&detail.to_string()),
                );
            }
        }
    }
    Ok(seen)
}

pub use crate::store::notifications::Seen;

/// See `store::notifications::acknowledge`; kept under this name for the callers that predate the persistence API.
pub fn acknowledge(
    conn: &Connection,
    task_id: &str,
    seen: Seen,
    resolution: Option<&str>,
) -> Result<(), String> {
    Ok(crate::store::notifications::acknowledge(
        conn, task_id, seen, resolution,
    )?)
}

#[cfg(test)]
#[path = "../../tests/unit/hub/recover_ops_tests.rs"]
mod tests;
