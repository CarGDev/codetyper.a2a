//! Catalog entries of the tools over the normalized model: versioned artifacts, bounded waits, context summaries,
//! and the parameters they add to tools that already existed.
use super::server_catalog::str_prop;
use super::*;

fn strings(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

/// Parameters added to tools that already existed.
pub(super) fn extend(tool: &mut Value) {
    let add =
        |tool: &mut Value, key: &str, value: Value| tool["inputSchema"]["properties"][key] = value;
    match tool["name"].as_str().unwrap_or_default() {
        "send_message" => {
            add(
                tool,
                "scope",
                json!({ "type": "string", "enum": ["context", "workspace", "agent"], "description": "with requirement=true and no taskId: context (default, needs contextId), workspace (every task of yours in 'directory') or agent (every task you give 'to')" }),
            );
            add(
                tool,
                "expiresAt",
                str_prop("with requirement=true: ISO-8601 time after which it no longer applies"),
            );
            add(
                tool,
                "idempotencyKey",
                str_prop(
                    "new tasks only: sending the same key again returns the task already created instead of a second one",
                ),
            );
            add(
                tool,
                "deadlineAt",
                str_prop(
                    "new tasks only: ISO-8601 time the result is needed by (recorded; nothing is canceled by it)",
                ),
            );
            add(
                tool,
                "optionalBlockedBy",
                strings(
                    "ids of tasks this one waits for but does not need to succeed: it is delivered once they have ended, even failed",
                ),
            );
            add(
                tool,
                "acceptanceCriteria",
                json!({ "type": "array", "items": {}, "description": "new tasks only: what must be true for the task to count as done. A list of texts, or of {text, kind: acceptance|deliverable|constraint, check: a shell command whose exit code decides it}. With criteria, a completed result is verified first (state verifying) and only then completes" }),
            );
        }
        "get_task" => add(
            tool,
            "messageId",
            str_prop("view=message: the one message to read, whole"),
        ),
        "ask_question" => add(
            tool,
            "expiresInSecs",
            json!({ "type": "number", "description": "optional: after this many seconds without an answer the question expires and the task fails with what it was waiting for" }),
        ),
        _ => {}
    }
}

pub(super) fn tools() -> Vec<Value> {
    let agent = || str_prop("your agent name");
    let task = || str_prop("task id; omit it and the hub uses your one open task");
    vec![
        json!({
            "name": "publish_artifact",
            "description": "Assignee only: publish a named deliverable on your task. Publishing the same name again adds a version; an earlier version is never overwritten and stays readable. Replies with the artifact id and the new version number.",
            "inputSchema": { "type": "object", "required": ["agent", "name"], "properties": {
                "agent": agent(), "taskId": task(),
                "executionId": str_prop("optional: the execution you act for; a stale one is refused"),
                "name": str_prop("the artifact's name within the task"), "description": str_prop("what it is"),
                "text": str_prop("its content, as text"), "data": {},
                "parts": { "type": "array", "items": { "type": "object" } },
                "changeSummary": str_prop("what changed since the version before"),
            }},
        }),
        json!({
            "name": "get_artifact",
            "description": "Read a task's artifacts. Without name: the list (name, number of versions). With name: that artifact whole, the current version or the one you ask for, with the history of its versions and their checksums.",
            "inputSchema": { "type": "object", "required": ["taskId"], "properties": {
                "taskId": str_prop("task id"), "name": str_prop("artifact name"),
                "version": { "type": "integer", "description": "a version number; default the current one" },
            }},
        }),
        json!({
            "name": "wait_for_answer",
            "description": "Wait, for a bounded time, until a question is answered or closed. Returns the answer, or timedOut=true after timeoutSecs (default 20, at most 50). Not waiting loses nothing: the answer also arrives as a new prompt on the task.",
            "inputSchema": { "type": "object", "required": ["questionId"], "properties": {
                "questionId": { "type": "number" }, "timeoutSecs": { "type": "number" },
            }},
        }),
        json!({
            "name": "wait_for_tasks",
            "description": "Requester only: wait, for a bounded time, until tasks you sent need you (finished, failed, or asking). Give taskIds, or a contextId for every task you sent in it. Returns ready and pending lists; timedOut=true when some are still running after timeoutSecs (default 20, at most 50).",
            "inputSchema": { "type": "object", "required": ["agent"], "properties": {
                "agent": agent(), "taskIds": strings("the tasks to wait for"),
                "contextId": str_prop("every task you sent in this context"), "timeoutSecs": { "type": "number" },
            }},
        }),
        json!({
            "name": "create_checkpoint",
            "description": "Requester or assignee: save where a task stands (what is done, what is left, the evidence for it, a short summary), so a later session, yours after compaction or a replacement after a retry, resumes from there instead of starting over; get_current_task returns the newest one. It is your own account and never replaces the brief or a requirement.",
            "inputSchema": { "type": "object", "required": ["agent", "summary"], "properties": {
                "agent": agent(), "taskId": task(), "summary": str_prop("where the task stands and what is left"),
                "completedSteps": strings("steps that are done"), "remainingSteps": strings("steps that are left, in order"),
                "evidence": strings("what shows the done steps are done (a commit, a passing test, a file)"),
                "tokenCount": { "type": "integer" },
            }},
        }),
        json!({
            "name": "verify_task",
            "description": "Requester only: record the verdict on the acceptance criteria of a task that waits for verification (state verifying). Each criterion is passed, failed or waived, with evidence. All passed or waived completes the task; a failed one sends it back to its assignee for repair (bounded), then fails it. The assignee can never verify its own work. Criteria with a check command may also be settled by the harness when that is switched on.",
            "inputSchema": { "type": "object", "required": ["from", "id", "results"], "properties": {
                "from": agent(), "id": str_prop("task id"),
                "results": { "type": "array", "items": { "type": "object", "required": ["criterionId", "status"], "properties": {
                    "criterionId": { "type": "string" }, "status": { "type": "string", "enum": ["passed", "failed", "waived"] },
                    "evidence": { "type": "string" } }}, "description": "one verdict per criterion (get_task view=criteria lists them)" },
            }},
        }),
    ]
}
