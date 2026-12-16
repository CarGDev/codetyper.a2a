//! Queries: what the harness knows, read for a purpose. A query changes nothing (the one exception is said where
//! it happens: a requester reading its own task has thereby received its notification).
use super::Caller;
use crate::hub::db::TaskRow;
use crate::hub::project::same_project;
use crate::hub::{failure, recover_ops, recovery};
use crate::store::questions::broker;
use crate::store::{
    artifacts, capabilities, checkpoints, contracts, events, executions, reports, requirements,
    tasks,
};
use rusqlite::Connection;
use serde_json::{Value, json};

/// Is a task in the caller's project? A caller that names no folder, or a task without one, matches.
fn in_project(caller_dir: Option<&str>, task_dirs: &[Option<&str>]) -> bool {
    match caller_dir {
        None => true,
        Some(dir) => {
            task_dirs.iter().all(Option::is_none)
                || task_dirs
                    .iter()
                    .flatten()
                    .any(|other| same_project(dir, other))
        }
    }
}

fn text_of(message: &Value) -> String {
    message["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn first_message(row: &TaskRow) -> Value {
    serde_json::from_str::<Value>(&row.history)
        .ok()
        .and_then(|h| h.as_array().and_then(|list| list.first().cloned()))
        .unwrap_or_default()
}

/// The tasks a caller may be working on: the ones its proven session was handed, else the open ones assigned to it
/// in its project.
pub fn open_tasks(conn: &Connection, caller: &Caller) -> Result<Vec<TaskRow>, String> {
    let mut found = Vec::new();
    if let Some(session) = caller.session {
        for id in executions::tasks_of_session(conn, session)? {
            found.extend(
                tasks::find(conn, &id)
                    .ok()
                    .filter(|t| t.to_agent == caller.agent),
            );
        }
    }
    if found.is_empty() {
        found = tasks::open_for_agent(conn, caller.agent)?
            .into_iter()
            .filter(|t| {
                t.state != super::VERIFYING
                    && in_project(caller.directory, &[t.directory.as_deref()])
            })
            .collect();
    }
    Ok(found)
}

/// The original brief, whole, and every requirement the requester added since, in the order they apply.
pub fn requirements_of(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    let first = first_message(row);
    let task = requirements::For {
        task_id: &row.id,
        context_id: &row.context_id,
        requester: &row.from_agent,
        assignee: &row.to_agent,
        directory: row.directory.as_deref(),
    };
    let all = requirements::for_task(conn, &task, true)?;
    let (active, inactive): (Vec<Value>, Vec<Value>) =
        all.into_iter().partition(|r| r["active"] == true);
    Ok(json!({
        "original": { "messageId": first["messageId"], "text": text_of(&first) },
        "added": active,
        "superseded": inactive,
        "acceptanceCriteria": contracts::list(conn, &row.id)?,
        "precedence": "listed in the order they apply: workspace, context, agent, task; within a scope by priority, then time. A later entry outranks an earlier one. Only the requester sets them",
    }))
}

/// Everything an assignee needs to carry on with a task, from the harness's own records: the GetCurrentExecution
/// query.
pub fn current_execution(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    let execution = executions::ensure_current(conn, &row.id)?;
    let open_question = broker::list(conn, &[("taskId", row.id.as_str()), ("state", "open")], 1)?;
    let mut requirements = requirements_of(conn, row)?;
    if let Some(fields) = requirements.as_object_mut() {
        fields.remove("superseded");
    }
    Ok(json!({
        "task": {
            "id": row.id, "contextId": row.context_id, "revision": row.version, "state": row.state,
            "parentTaskId": tasks::parent_of(conn, &row.id)?, "directory": row.directory,
            "objective": text_of(&first_message(row)),
        },
        "execution": executions::to_json(&execution),
        "requester": row.from_agent,
        "requirements": requirements,
        "pendingQuestion": open_question.first(),
        "decisions": checkpoints::decisions(conn, &row.context_id, &row.from_agent)?,
        "checkpoint": checkpoints::latest(conn, &row.id)?,
        "artifacts": artifacts::list(conn, &row.id)?,
        "report": "finish with report_task_result (outcome, summary, files, evidence, blockers); ask with ask_question. The hub routes both to the requester: never look for a destination yourself.",
    }))
}

/// What an agent delegated and is not finished with, in its project.
pub fn delegated(conn: &Connection, caller: &Caller) -> Result<Vec<Value>, String> {
    Ok(tasks::delegated_by(conn, caller.agent)?
        .iter()
        .filter(|t| in_project(caller.directory, &[t.from_directory.as_deref().or(t.directory.as_deref())]))
        .map(|t| json!({ "id": t.id, "to": t.to_agent, "state": t.state, "contextId": t.context_id }))
        .collect())
}

/// The newest typed result of a task, marked as what it is: the assignee's claim.
pub fn latest_report(conn: &Connection, task_id: &str) -> Result<Option<Value>, String> {
    Ok(reports::latest(conn, task_id)?.map(|(mut report, execution, at)| {
        report["executionId"] = json!(execution);
        report["reportedAt"] = json!(at);
        report["evidenceNote"] = json!("evidence and side effects are the agent's own claims; the hub verified none of them");
        report
    }))
}

/// The failure code of a task that ended badly: the reported one, else the one the dispatcher's own message maps to.
pub fn failure_code(row: &TaskRow, report: Option<&Value>) -> Option<String> {
    if !matches!(row.state.as_str(), "failed" | "rejected") {
        return None;
    }
    let reported = report
        .and_then(|r| r["blockers"][0]["code"].as_str())
        .map(String::from);
    let message: Value =
        serde_json::from_str(row.status_message.as_deref().unwrap_or("{}")).unwrap_or_default();
    reported.or_else(|| {
        matches!(message["from"].as_str(), Some("dispatcher" | "hub"))
            .then(|| failure::classify_system_text(&text_of(&message)))
            .flatten()
            .map(String::from)
    })
}

/// What the caller may do next, from the task's state, the caller's role and the budgets: facts, not advice.
pub fn available_actions(
    conn: &Connection,
    row: &TaskRow,
    role: &str,
) -> Result<Vec<Value>, String> {
    let policy = recovery::Policy::from_env();
    let (retries, reassignments) = executions::used(conn, &row.id)?;
    let inspect = recover_ops::uninspected_side_effects(conn, &row.id)?;
    let action = |tool: &str, note: String| json!({ "tool": tool, "note": note });
    let mut out = Vec::new();
    match (role, row.state.as_str()) {
        ("requester", "failed" | "rejected") => {
            if retries < policy.max_retries {
                let note = if inspect {
                    "; side effects were reported: pass inspected=true once you looked"
                } else {
                    ""
                };
                out.push(action(
                    "retry_task",
                    format!("{retries} of {} retries used{note}", policy.max_retries),
                ));
            }
            if reassignments < policy.max_reassignments {
                out.push(action("reassign_task", format!(
                    "{reassignments} of {} reassignments used; list_agents {{requiredCapabilities}} finds who can take it",
                    policy.max_reassignments
                )));
            }
        }
        ("requester", "verifying") => {
            out.push(action("verify_task", "settle each acceptance criterion (passed, failed or waived) with evidence; a failed one sends the task back for repair".into()));
            out.push(action("cancel_task", "give the task up".into()));
        }
        ("requester", "input-required" | "auth-required") => {
            out.push(action(
                "answer_question",
                "answer the open question (get_task view=questions shows it whole)".into(),
            ));
            out.push(action("cancel_task", "give the task up".into()));
        }
        ("requester", "submitted" | "working") => {
            out.push(action("send_message", "taskId + requirement=true adds a requirement that survives retries and reassignment".into()));
            out.push(action(
                "reassign_task",
                "move the task to another agent; nothing is rebuilt".into(),
            ));
            out.push(action("cancel_task", "stop the task".into()));
        }
        ("assignee", "submitted" | "working") => {
            out.push(action(
                "report_task_result",
                "finish: completed, failed or blocked, with a typed result".into(),
            ));
            out.push(action(
                "ask_question",
                "a decision you cannot take: the task waits and the requester is told".into(),
            ));
            out.push(action(
                "create_checkpoint",
                "save where the task stands, so a later session resumes from it".into(),
            ));
        }
        ("assignee", "input-required" | "auth-required" | "verifying") => {
            out.push(action(
                "get_current_task",
                "what you wait for arrives as a new prompt; nothing to do until then".into(),
            ));
        }
        _ => {}
    }
    Ok(out)
}

/// The compact operational view of a task for `caller` (`None`: role unknown).
pub fn summary(conn: &Connection, row: &TaskRow, caller: Option<&str>) -> Result<Value, String> {
    let execution = executions::ensure_current(conn, &row.id)?;
    let report = latest_report(conn, &row.id)?;
    let role = match caller {
        Some(agent) if agent == row.from_agent => "requester",
        Some(agent) if agent == row.to_agent => "assignee",
        Some(_) => "observer",
        None => "unknown",
    };
    let message: Value =
        serde_json::from_str(row.status_message.as_deref().unwrap_or("{}")).unwrap_or_default();
    let open = broker::list(conn, &[("taskId", row.id.as_str()), ("state", "open")], 5)?;
    let blocked_by = tasks::blocked_by(conn, &row.id)?;
    let waiting = blocked_by
        .iter()
        .filter(|d| d["state"] != "completed")
        .count();
    let criteria = contracts::list(conn, &row.id)?;
    let messages = crate::store::messages::count(conn, &row.id)?;
    Ok(json!({
        "protocolVersion": "2.0",
        "task": {
            "id": row.id, "contextId": row.context_id, "revision": row.version, "state": row.state,
            "objective": text_of(&first_message(row)), "updatedAt": row.updated_at,
        },
        "routing": { "requester": row.from_agent, "assignee": row.to_agent, "callerRole": role },
        "execution": executions::to_json(&execution),
        "result": {
            "summary": report.as_ref().map(|r| r["summary"].clone()).unwrap_or_else(|| json!(text_of(&message))),
            "blockers": report.as_ref().map(|r| r["blockers"].clone()).unwrap_or_else(|| json!([])),
            "failureCode": failure_code(row, report.as_ref()),
            "structured": report.is_some(),
        },
        "verification": {
            "criteria": criteria.len(),
            "pending": criteria.iter().filter(|c| c["status"] == "pending").count(),
            "failed": criteria.iter().filter(|c| c["status"] == "failed").count(),
        },
        "questions": { "pendingCount": open.len(), "pending": open },
        "dependencies": {
            "blockedBy": blocked_by.iter().map(|d| d["id"].clone()).collect::<Vec<_>>(),
            "state": match (blocked_by.is_empty(), waiting) { (true, _) => "none", (false, 0) => "ready", _ => "waiting" },
        },
        "availableActions": available_actions(conn, row, role)?,
        "history": { "total": messages, "included": false, "read": "get_task view=history" },
        "artifacts": { "total": artifacts::list(conn, &row.id)?.len(), "included": false, "read": "get_task view=artifacts" },
    }))
}

/// A task's place among other tasks: what it waits for, what waits for it, its parent and its children.
pub fn dependencies(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    let blocked_by = tasks::blocked_by(conn, &row.id)?;
    let pending: Vec<&Value> = blocked_by
        .iter()
        .filter(|d| d["state"] != "completed")
        .collect();
    Ok(json!({
        "id": row.id, "parentTaskId": tasks::parent_of(conn, &row.id)?, "pending": pending, "blockedBy": blocked_by,
        "dependents": tasks::dependents(conn, &row.id)?, "children": tasks::children(conn, &row.id)?,
    }))
}

/// GetExecutionHistory: every attempt of a task, oldest first.
pub fn execution_history(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    Ok(json!({
        "id": row.id, "current": executions::to_json(&executions::ensure_current(conn, &row.id)?),
        "attempts": executions::history(conn, &row.id)?,
    }))
}

/// GetAgentCapabilities for the task's assignee against what the task requires.
pub fn capability_check(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    let required = recover_ops::required_capabilities(conn, &row.id)?;
    Ok(capabilities::to_json(&capabilities::evaluate(
        conn,
        &row.to_agent,
        &required,
    )?))
}

/// GetContextTree and GetWorkflowTrace.
pub fn context_tree(conn: &Connection, context: &str) -> Result<Value, String> {
    Ok(json!({ "contextId": context, "tasks": tasks::context_tree(conn, context)? }))
}

pub fn workflow_trace(conn: &Connection, task_id: &str) -> Result<Value, String> {
    Ok(events::workflow_trace(conn, task_id)?)
}
