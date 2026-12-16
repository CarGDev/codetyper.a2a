//! One row of `tool_executions` per hub tool call: who called which tool on which task, how it ended and how long it
//! took. Best effort like `events`: recording can never fail a call. Arguments are stored as a short list of
//! identifying fields only (ids, names, states), never message text, so the audit trail cannot hold a secret or a
//! prompt.
use super::*;

/// Argument fields that identify what a call was about. Everything else (text, parts, data, summaries) is left out.
const KEPT_ARGUMENTS: [&str; 16] = [
    "id",
    "taskId",
    "contextId",
    "agent",
    "from",
    "to",
    "state",
    "outcome",
    "view",
    "action",
    "questionId",
    "executionId",
    "name",
    "eventId",
    "as",
    "capabilityPolicy",
];
/// Reads that happen all the time and say nothing about a workflow.
const NOT_RECORDED: [&str; 4] = ["list_agents", "inbox", "list_tasks", "heartbeat_task"];
const ERROR_MAX_CHARS: usize = 300;

pub(super) fn record(
    conn: &Connection,
    tool: &str,
    a: &Args,
    identity: &CallerIdentity,
    started: std::time::Instant,
    outcome: &Result<Value, String>,
) {
    if NOT_RECORDED.contains(&tool) {
        return;
    }
    let kept: Map<String, Value> = KEPT_ARGUMENTS
        .iter()
        .filter_map(|key| {
            a.get(*key)
                .filter(|v| v.is_string() || v.is_number())
                .map(|v| ((*key).to_owned(), v.clone()))
        })
        .collect();
    let task = match outcome {
        Ok(reply) => reply["id"]
            .as_str()
            .or(reply["taskId"].as_str())
            .map(String::from),
        Err(_) => None,
    }
    .or_else(|| s(a, "taskId").or(s(a, "id")).map(String::from));
    let (state, result, error) = match outcome {
        Ok(reply) => ("completed", reply["state"].as_str().map(String::from), None),
        Err(err) => (
            "failed",
            None,
            Some(crate::launcher::sanitize::line(err, ERROR_MAX_CHARS)),
        ),
    };
    let ended = now();
    let millis = started.elapsed().as_millis() as i64;
    let _ = conn.execute(
        "INSERT INTO tool_executions (id, execution_id, session_id, task_id, agent, tool_name, state, arguments, result, error, started_at, completed_at, duration_ms)
         VALUES (?1, (SELECT current_execution_id FROM tasks WHERE id = ?2), ?3, (SELECT id FROM tasks WHERE id = ?2), ?4, ?5, ?6, ?7, ?8, ?9,
                 strftime('%Y-%m-%dT%H:%M:%fZ', ?10, ?11), ?10, ?12)",
        params![
            uuid(), task, identity.session(), s(a, "agent").or(s(a, "from")), tool, state,
            Value::Object(kept).to_string(), result, error, ended, format!("-{:.3} seconds", millis as f64 / 1000.0), millis
        ],
    );
}
