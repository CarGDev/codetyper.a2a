//! Commands: the operations that change operational state. Each one is a typed request, checks the caller's role
//! and the task's state, and makes its change through the persistence API. Each is meant to run inside one
//! `store::transaction`, so its rows, its state change and its events are one unit.
use super::results::Report;
use super::{Authorize, Caller, TERMINAL, VERIFYING, ack, message, verification};
use crate::hub::db::TaskRow;
use crate::hub::recover_ops;
use crate::hub::recovery::{Policy, SideEffects};
use crate::hub::server_deps;
use crate::store::questions::{self, broker};
use crate::store::{artifacts, checkpoints, events, executions, reports, tasks};
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

pub use super::commands_questions::{
    AnswerQuestion, RegisterQuestion, answer_question, register_question,
};
pub use super::commands_recovery::{ReopenTask, acknowledge_event, reopen_task};

/// The one task an assignee's call is about: the named one, else its only open task. Several are never guessed
/// between.
pub fn resolve_task(
    conn: &Connection,
    caller: &Caller,
    task: Option<&str>,
) -> Result<TaskRow, String> {
    if let Some(id) = task {
        return Ok(tasks::find(conn, id)?);
    }
    let mut open = super::queries::open_tasks(conn, caller)?;
    match open.len() {
        1 => Ok(open.remove(0)),
        0 => Err(format!(
            "'{}' has no open task: nothing to report on",
            caller.agent
        )),
        _ => Err(format!(
            "'{}' has {} open tasks ({}): pass taskId",
            caller.agent,
            open.len(),
            open.iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The checks every assignee command shares: it is the assignee, the task is open, and it acts for the current
/// attempt.
pub(super) fn as_assignee(
    conn: &Connection,
    row: &TaskRow,
    caller: &Caller,
    execution: Option<&str>,
    doing: &str,
) -> Result<executions::Execution, String> {
    if row.to_agent != caller.agent {
        return Err(format!(
            "only the assignee '{}' may {doing} task {} (you are '{}')",
            row.to_agent, row.id, caller.agent
        ));
    }
    executions::check_fence(conn, &row.id, execution, caller.session)
}

pub struct CompleteExecution<'a> {
    pub caller: Caller<'a>,
    pub task: Option<&'a str>,
    pub execution: Option<&'a str>,
    pub expected_version: Option<i64>,
    pub report: &'a Report,
}

/// An assignee reports its result. Stored, applied, routed and (on failure) put through the recovery policy as one
/// unit. Reporting the same outcome on a task that already ended with it is the same completion.
pub fn complete_execution(
    conn: &Connection,
    cmd: &CompleteExecution,
    authorize: Authorize,
) -> Result<Value, String> {
    let (report, agent) = (cmd.report, cmd.caller.agent);
    let row = resolve_task(conn, &cmd.caller, cmd.task)?;
    let id = row.id.as_str();
    authorize(&row)?;
    if row.to_agent != agent {
        return Err(format!(
            "only the assignee '{}' may report on task {id} (you are '{agent}')",
            row.to_agent
        ));
    }
    if TERMINAL.contains(&row.state.as_str()) || row.state == VERIFYING {
        return match reports::already_reported(conn, id, report.outcome)? {
            true => {
                let mut reply = ack(&row);
                reply["duplicate"] = json!(true);
                reply["routedTo"] = json!(row.from_agent);
                Ok(reply)
            }
            false if row.state == VERIFYING => Err(format!(
                "task {id} waits for verification; it cannot change until that is settled"
            )),
            false => Err(format!(
                "task {id} is {} (terminal); it cannot change",
                row.state
            )),
        };
    }
    if server_deps::is_blocked(conn, id) {
        return Err(format!("task {id} is waiting for its dependencies"));
    }
    if let Some(owner) = row.claimed_by.as_deref().filter(|o| *o != agent) {
        return Err(format!("task {id} is claimed by '{owner}', not '{agent}'"));
    }
    if let Some(want) = cmd.expected_version.filter(|want| *want != row.version) {
        return Err(format!(
            "version conflict on task {id}: expected {want}, current {}",
            row.version
        ));
    }
    let execution = as_assignee(conn, &row, &cmd.caller, cmd.execution, "report on")?;
    let state = verification::state_after_report(conn, id, report.state)?;
    let msg = message(
        "agent",
        agent,
        id,
        vec![
            json!({ "text": super::results::render(report) }),
            json!({ "data": { "taskResult": report.payload } }),
        ],
    );
    let mut list: Value = serde_json::from_str(&row.artifacts).unwrap_or_else(|_| json!([]));
    if let Some(entries) = list.as_array_mut() {
        entries.push(json!({
            "artifactId": Uuid::new_v4().to_string(), "name": "task-result", "createdAt": crate::hub::db::now(),
            "description": format!("structured result of attempt {}", execution.attempt),
            "parts": [{ "data": report.payload }],
        }));
    }
    let report_id = Uuid::new_v4().to_string();
    reports::insert(
        conn,
        &reports::NewReport {
            id: &report_id,
            task_id: id,
            execution_id: &execution.id,
            agent,
            outcome: report.outcome,
            summary: &report.summary,
            failure_code: report.failure_code,
            recoverable: report.recoverable,
            side_effects: report.side_effects,
            payload: &report.payload,
        },
    )?;
    if let Some(question) = report.question.as_deref() {
        let asked = broker::Question {
            question: question.to_owned(),
            context: Some(report.summary.clone()),
            category: match report.failure_code == Some(super::failure::PERMISSION_DENIED) {
                true => "permission",
                false => "clarification",
            },
            options: Vec::new(),
            recommended: None,
            mechanism: "blocker",
            native_id: None,
        };
        broker::register(
            conn,
            id,
            &row.context_id,
            Some(&execution.id),
            agent,
            &asked,
        )?;
    }
    if TERMINAL.contains(&state) {
        questions::close(conn, id)?;
    }
    tasks::append(
        conn,
        &row,
        &msg,
        &tasks::Change {
            state: Some(state),
            artifacts: Some(&list),
            claim_as: Some(agent),
            clear_lease: true,
            ..Default::default()
        },
    )?;
    artifacts::sync(
        conn,
        id,
        &artifacts::Origin {
            agent: Some(agent),
            execution_id: Some(&execution.id),
            message_id: msg["messageId"].as_str(),
            change_summary: None,
        },
    )?;
    events::record_once(
        conn,
        &format!("task_result:{report_id}"),
        id,
        &row.context_id,
        "task_result",
        agent,
        Some(report.outcome),
    );
    events::record(
        conn,
        Some(id),
        Some(&row.context_id),
        "state_change",
        Some(agent),
        Some(state),
    );
    let mut recovery = Value::Null;
    if let (true, Some(code)) = (state == "failed", report.failure_code) {
        executions::set_failure(conn, &execution.id, code, &report.summary)?;
        recovery = recover_ops::recover(
            conn,
            &tasks::find(conn, id)?,
            &recover_ops::Failed {
                code,
                recoverable: report.recoverable,
                side_effects: SideEffects::from_text(report.side_effects),
                observed: false,
                missing_capabilities: &report.missing_capabilities,
            },
            &Policy::from_env(),
        )?;
    }
    let mut reply = ack(&tasks::find(conn, id)?);
    reply["reportId"] = json!(report_id);
    reply["execution"] = executions::to_json(&execution);
    reply["routedTo"] = json!(row.from_agent);
    reply["recovery"] = recovery;
    if state == VERIFYING {
        reply["verification"] = json!(
            "pending: the result is checked against the task's acceptance criteria before it counts as done"
        );
    }
    Ok(reply)
}

pub struct PublishArtifact<'a> {
    pub caller: Caller<'a>,
    pub task: Option<&'a str>,
    pub execution: Option<&'a str>,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub parts: Vec<Value>,
    pub change_summary: Option<&'a str>,
}

/// An assignee publishes a deliverable: a new version of the named artifact, never over an earlier one.
pub fn publish_artifact(
    conn: &Connection,
    cmd: &PublishArtifact,
    authorize: Authorize,
) -> Result<Value, String> {
    let agent = cmd.caller.agent;
    let row = resolve_task(conn, &cmd.caller, cmd.task)?;
    let id = row.id.as_str();
    authorize(&row)?;
    if row.to_agent != agent {
        return Err(format!(
            "only the assignee '{}' may publish on task {id} (you are '{agent}')",
            row.to_agent
        ));
    }
    if TERMINAL.contains(&row.state.as_str()) {
        return Err(format!(
            "task {id} is {} (terminal); it takes no more artifacts",
            row.state
        ));
    }
    let execution = as_assignee(conn, &row, &cmd.caller, cmd.execution, "publish on")?;
    let mut list: Value = serde_json::from_str(&row.artifacts).unwrap_or_else(|_| json!([]));
    let version_id = Uuid::new_v4().to_string();
    if let Some(entries) = list.as_array_mut() {
        entries.push(json!({
            "artifactId": version_id, "name": cmd.name, "description": cmd.description.unwrap_or(""),
            "parts": cmd.parts, "createdAt": crate::hub::db::now(),
        }));
    }
    tasks::set_artifacts(conn, id, &list)?;
    artifacts::sync(
        conn,
        id,
        &artifacts::Origin {
            agent: Some(agent),
            execution_id: Some(&execution.id),
            message_id: None,
            change_summary: cmd.change_summary,
        },
    )?;
    events::record(
        conn,
        Some(id),
        Some(&row.context_id),
        "artifact_published",
        Some(agent),
        Some(cmd.name),
    );
    let stored = artifacts::get(conn, id, cmd.name, None)?.unwrap_or_default();
    Ok(
        json!({ "taskId": id, "name": cmd.name, "artifactId": stored["artifactId"], "version": stored["version"]["version"], "versionId": version_id }),
    )
}

pub struct CreateCheckpoint<'a> {
    pub caller: Caller<'a>,
    pub task: Option<&'a str>,
    pub summary: &'a str,
    pub completed_steps: Value,
    pub remaining_steps: Value,
    pub evidence: Value,
    pub token_count: Option<i64>,
}

/// The assignee (or the requester) saves where a task stands, so the next session or attempt resumes from there.
pub fn create_checkpoint(
    conn: &Connection,
    cmd: &CreateCheckpoint,
    authorize: Authorize,
) -> Result<Value, String> {
    let agent = cmd.caller.agent;
    let row = resolve_task(conn, &cmd.caller, cmd.task)?;
    authorize(&row)?;
    if agent != row.to_agent && agent != row.from_agent {
        return Err(format!(
            "only the requester or the assignee of task {} may checkpoint it",
            row.id
        ));
    }
    for (name, list) in [
        ("completedSteps", &cmd.completed_steps),
        ("remainingSteps", &cmd.remaining_steps),
        ("evidence", &cmd.evidence),
    ] {
        if !list.is_array() {
            return Err(format!("'{name}' must be a list"));
        }
    }
    let execution = executions::ensure_current(conn, &row.id)?;
    let (id, sequence) = checkpoints::save(
        conn,
        &checkpoints::NewCheckpoint {
            task_id: &row.id,
            context_id: &row.context_id,
            execution_id: &execution.id,
            agent,
            summary: cmd.summary,
            completed_steps: &cmd.completed_steps,
            remaining_steps: &cmd.remaining_steps,
            evidence: &cmd.evidence,
            token_count: cmd.token_count,
        },
    )?;
    events::record(
        conn,
        Some(&row.id),
        Some(&row.context_id),
        "checkpoint_created",
        Some(agent),
        Some(&sequence.to_string()),
    );
    Ok(json!({ "checkpointId": id, "taskId": row.id, "sequence": sequence }))
}
