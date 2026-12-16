//! Catalog entries of the orchestration tools (schema v10): identity recovery, typed results, questions, retry and
//! reassignment, acknowledgment. Kept apart from the base catalog so neither file grows past a screenful of JSON.
use super::server_catalog::str_prop;
use super::*;
use crate::hub::{failure, questions::broker, results};

fn list_of(items: Value, description: &str) -> Value {
    json!({ "type": "array", "items": items, "description": description })
}

/// Parameters added to tools that already existed.
pub(super) fn extend(tool: &mut Value) {
    let add =
        |tool: &mut Value, key: &str, value: Value| tool["inputSchema"]["properties"][key] = value;
    let capabilities = list_of(
        json!({ "type": "string" }),
        "capabilities the assignee must have, e.g. browser.navigate or a tool id like playwright_browser_click",
    );
    match tool["name"].as_str().unwrap_or_default() {
        "send_message" => {
            add(tool, "requiredCapabilities", capabilities);
            add(
                tool,
                "capabilityPolicy",
                json!({ "type": "string", "enum": ["strict", "prefer", "auto"], "description": "strict (default): refuse an agent known not to have a required capability. auto: the hub picks an agent that has them all ('to' may be omitted). prefer: only report the check" }),
            );
            add(
                tool,
                "requirement",
                json!({ "type": "boolean", "description": "requester only: store this text as a requirement that survives compaction, retries and reassignment. With taskId it holds for that task (and is sent to its assignee); with only contextId it holds for every task of the context" }),
            );
            add(
                tool,
                "supersedes",
                str_prop("with requirement=true: the id of the requirement this one replaces"),
            );
        }
        "get_task" => {
            add(
                tool,
                "view",
                json!({ "type": "string", "enum": server_views::VIEWS, "description": "one purpose per read, nothing operational cut: summary (state, routing, execution, result, pending questions, the actions you may take), requirements (the whole brief and every added requirement), result, questions, execution (every attempt), history and artifacts (paged with cursor/limit), dependencies (blockers, dependents, children), full" }),
            );
            add(
                tool,
                "agent",
                str_prop(
                    "your agent name: sets your role in the view; a requester reading its own task has received its notification",
                ),
            );
            add(
                tool,
                "cursor",
                str_prop("history/artifacts views: the nextCursor of the page before"),
            );
            add(
                tool,
                "limit",
                json!({ "type": "number", "description": "history/artifacts views: entries per page (default 10, max 50)" }),
            );
        }
        "list_agents" => {
            add(tool, "requiredCapabilities", capabilities);
            add(
                tool,
                "compatibleOnly",
                json!({ "type": "boolean", "description": "with requiredCapabilities: only agents known to have them all" }),
            );
        }
        "register_agent" => add(
            tool,
            "availableTools",
            list_of(
                json!({ "type": "string" }),
                "the tool ids this session can actually call right now; kept as this session's report and used for capability checks until it goes stale",
            ),
        ),
        "update_task" => add(
            tool,
            "executionId",
            str_prop("optional: the execution you act for; a stale one is refused"),
        ),
        _ => {}
    }
}

pub(super) fn tools() -> Vec<Value> {
    let agent = || str_prop("your agent name");
    let task = || str_prop("task id; omit it and the hub uses your one open task");
    let execution = || {
        str_prop(
            "optional: the execution you act for (from get_current_task); a stale one is refused",
        )
    };
    let codes: Vec<&str> = failure::TAXONOMY.iter().map(|(code, _)| *code).collect();
    vec![
        json!({
            "name": "get_current_task",
            "description": "Lost track of what you are doing (long session, compaction, restart)? This returns it from the hub's records: your open task, its execution, the requester, the whole original brief, every requirement added since and any open question, plus the tasks you delegated that are not finished. Never guess a task id or a destination: call this.",
            "inputSchema": { "type": "object", "required": ["agent"], "properties": {
                "agent": agent(), "directory": str_prop("your project folder (cwd)"),
                "taskId": str_prop("choose one when several tasks are open"),
            }},
        }),
        json!({
            "name": "report_task_result",
            "description": "Assignee only: finish (or block) your task with a typed result. You only report; the hub stores it, changes the task state, tells the requester and decides any recovery. Calling it twice with the same outcome is harmless. Evidence and side effects are recorded as your claims. Replies with the task id, state, version, where it was routed and what recovery was started.",
            "inputSchema": { "type": "object", "required": ["agent", "outcome", "summary"], "properties": {
                "agent": agent(), "taskId": task(), "executionId": execution(),
                "outcome": { "type": "string", "enum": results::OUTCOMES },
                "summary": str_prop("what was done, or why it could not be"),
                "files": list_of(json!({ "type": "object", "required": ["path"], "properties": {
                    "path": { "type": "string" }, "operation": { "type": "string", "enum": ["created", "modified", "deleted", "reviewed"] },
                    "lineStart": { "type": "integer" }, "lineEnd": { "type": "integer" } }}), "files touched or reviewed"),
                "evidence": list_of(json!({ "type": "object", "required": ["description"], "properties": {
                    "type": { "type": "string" }, "description": { "type": "string" }, "passed": { "type": "boolean" }, "reference": { "type": "string" } }}), "what you ran and saw (a command and its result)"),
                "blockers": list_of(json!({ "type": "object", "required": ["code", "description"], "properties": {
                    "code": { "type": "string", "enum": codes }, "category": { "type": "string" }, "description": { "type": "string" },
                    "recoverable": { "type": "boolean" }, "requiresUserDecision": { "type": "boolean" },
                    "missingCapabilities": { "type": "array", "items": { "type": "string" } } }}), "required for failed and blocked: the code decides what the hub does next"),
                "artifacts": list_of(json!({ "type": "object", "required": ["name"], "properties": {
                    "name": { "type": "string" }, "description": { "type": "string" }, "uri": { "type": "string" } }}), "deliverables, by name"),
                "sideEffects": { "type": "object", "description": "did the attempt change anything outside the task's result? occurred=false lets the hub retry safely; absent means unknown", "properties": {
                    "occurred": { "type": "boolean" }, "description": { "type": "string" }, "cleanupRequired": { "type": "boolean" } }},
                "question": str_prop("for input_required: the question for the requester"),
                "expectedVersion": { "type": "integer" },
            }},
        }),
        json!({
            "name": "ask_question",
            "description": "Assignee only: a decision you cannot take yourself. The hub stores the whole question with its options, parks your task and tells whoever may decide; you do not need to know who that is. Then stop: the answer arrives as a new prompt. Asking the same open question again returns the same question.",
            "inputSchema": { "type": "object", "required": ["agent", "question"], "properties": {
                "agent": agent(), "taskId": task(), "executionId": execution(),
                "question": str_prop("the question, complete"), "context": str_prop("what the reader needs to decide"),
                "category": { "type": "string", "enum": broker::CATEGORIES, "description": "permission, scope_change and business_decision need a person; the hub decides the authority, not you" },
                "options": list_of(json!({ "type": "object", "required": ["label"], "properties": {
                    "id": { "type": "string" }, "label": { "type": "string" }, "description": { "type": "string" }, "consequences": { "type": "string" } }}), "the choices, if there are fixed ones; free text is always accepted"),
                "recommendedOptionId": str_prop("your recommendation; it does not decide anything"),
                "mechanism": { "type": "string", "enum": broker::MECHANISMS, "description": "how the question was captured (default a2a); adapters use native or permission" },
                "nativeQuestionId": str_prop("the backend's own id of the question, so a repeated event is one question"),
            }},
        }),
        json!({
            "name": "answer_question",
            "description": "Requester only: answer, escalate or cancel a question on a task you sent. The answer is stored and the task reopened, so the execution that asked receives it. A question that needs a person (authority human) is refused without userConfirmed=true: put it to the user first. The same answer twice is harmless; a different one cannot replace it; an answer for a finished task is refused.",
            "inputSchema": { "type": "object", "required": ["from"], "properties": {
                "from": agent(), "questionId": { "type": "number" }, "taskId": str_prop("instead of questionId: the task's one open question"),
                "action": { "type": "string", "enum": ["answer", "escalate", "cancel"] },
                "answer": str_prop("the answer, in the decider's own words"), "optionId": str_prop("one of the question's options"),
                "userConfirmed": { "type": "boolean", "description": "the user took this decision (recorded on the audit trail)" },
                "reason": str_prop("for escalate and cancel"),
            }},
        }),
        json!({
            "name": "get_questions",
            "description": "Questions, whole (text, context, options, authority, state). By questionId, or filtered: agent (questions on tasks you sent), taskId, contextId, askedBy, state (open by default, or answered, closed, all).",
            "inputSchema": { "type": "object", "properties": {
                "questionId": { "type": "number" }, "agent": str_prop("the requester whose tasks' questions to list"),
                "taskId": str_prop(""), "contextId": str_prop(""), "askedBy": str_prop(""),
                "state": { "type": "string", "enum": ["open", "answered", "closed", "all"] },
                "directory": str_prop("your project folder (cwd)"), "limit": { "type": "number" },
            }},
        }),
        json!({
            "name": "retry_task",
            "description": "Requester only: send a failed (or stuck) task to the same agent again as a new execution attempt. The task keeps its id, brief, requirements, history, dependencies and artifacts: never rebuild it by hand. Bounded by a per-task budget; refused after reported side effects until you pass inspected=true.",
            "inputSchema": { "type": "object", "required": ["id", "agent"], "properties": {
                "id": str_prop("task id"), "agent": agent(), "reason": str_prop("why"),
                "expectedRevision": { "type": "integer" }, "inspected": { "type": "boolean", "description": "you looked at what the last attempt changed" },
            }},
        }),
        json!({
            "name": "reassign_task",
            "description": "Requester only: move a task to another agent as a new execution attempt. Same task id, brief, requirements, history, dependencies and artifacts; the old attempt can no longer change the task. Refused for an agent known to lack a required capability (find one with list_agents {requiredCapabilities}). Bounded by a per-task budget.",
            "inputSchema": { "type": "object", "required": ["id", "agent", "to"], "properties": {
                "id": str_prop("task id"), "agent": agent(), "to": str_prop("the new assignee"), "reason": str_prop("why"),
                "expectedRevision": { "type": "integer" }, "inspected": { "type": "boolean", "description": "you looked at what the last attempt changed" },
            }},
        }),
        json!({
            "name": "ack_event",
            "description": "Requester only: confirm you received a task notification (the eventId of an inbox notice, or the taskId), so it is not sent again; with resolution, also record what you did about it. Reading the inbox, answering, retrying or reassigning acknowledge on their own.",
            "inputSchema": { "type": "object", "required": ["agent"], "properties": {
                "agent": agent(), "eventId": str_prop("from the inbox notice"), "taskId": str_prop("instead of eventId"),
                "resolution": str_prop("what was done (e.g. accepted, retried, escalated to the user)"),
            }},
        }),
    ]
}
