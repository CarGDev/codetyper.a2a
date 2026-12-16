//! The hub's tool catalog (MCP `tools/list`) and the allow-list of tool names.
use super::*;

pub(super) fn str_prop(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

/// The names of every tool the hub serves, for the allow-list check.
pub(crate) fn tool_names() -> Vec<String> {
    tools()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

pub(super) fn tools() -> Value {
    let mut all = base_tools();
    if let Some(list) = all.as_array_mut() {
        list.iter_mut()
            .for_each(super::server_catalog_orchestration::extend);
        list.iter_mut()
            .for_each(super::server_catalog_model::extend);
        list.extend(super::server_catalog_orchestration::tools());
        list.extend(super::server_catalog_model::tools());
    }
    all
}

fn base_tools() -> Value {
    let states = json!(STATES);
    let part_arr = json!({ "type": "array", "items": { "type": "object" } });
    json!([
        {
            "name": "register_agent",
            "description": "Register or update your AgentCard (name, description, skills) so other agents can discover you.",
            "inputSchema": { "type": "object", "required": ["name"], "properties": {
                "name": str_prop("your agent name"), "description": str_prop("what you do"),
                "skills": { "type": "array", "items": { "type": "string" } },
                "tags": { "type": "array", "items": { "type": "string" } },
                "sessionId": str_prop("your OpenCode session id, if known"),
                "directory": str_prop("project folder (cwd)"),
            }},
        },
        {
            "name": "list_agents",
            "description": "List every agent opencode knows (built-in, your own, project agents, plugin agents) plus agents registered here. Optional text filter. Any listed agent can be a task assignee.",
            "inputSchema": { "type": "object", "properties": {
                "query": str_prop("filter text"),
                "directory": str_prop("project folder, to include that project's own agents"),
                "includeHidden": { "type": "boolean", "description": "also list hidden/internal agents" },
            }},
        },
        {
            "name": "send_message",
            "description": "Send work or a reply. Without taskId: creates a new Task (state submitted) for agent 'to' ('any' = first agent to claim it). With taskId: appends a message; a requester reply re-opens the task for the assignee. Use contextId to group related tasks, referenceTaskIds to link earlier ones. Replies with the task id, state and version, not its text.",
            "inputSchema": { "type": "object", "required": ["from"], "properties": {
                "from": str_prop("your agent name"),
                "to": str_prop("target agent name, or 'any'"),
                "text": str_prop("message text"),
                "data": { "description": "structured JSON payload" },
                "parts": { "type": "array", "items": { "type": "object" }, "description": "raw A2A parts ({text}|{data}|{url,filename,mediaType})" },
                "taskId": str_prop("existing task to reply to"),
                "contextId": str_prop("group id for related tasks"),
                "referenceTaskIds": { "type": "array", "items": { "type": "string" } },
                "blockedBy": { "type": "array", "items": { "type": "string" }, "description": "ids of tasks this one waits for (visible to you: yours or in the same contextId); it is not delivered until they are done. Optional; also accepted as data.blockedBy" },
                "size": { "type": "string", "enum": ["trivial", "small", "medium", "large"], "description": "new tasks only: your estimate. trivial (a value, a port, a typo, a one-line fix) and small (under ~100 lines, one module) tell the assignee that this message is the approved task: no plan, design or tasks documents, and it may ask at most once (trivial)" },
                "sessionId": str_prop("your OpenCode session id, if you know it (auto-detected otherwise)"),
                "directory": str_prop("TARGET project folder: only agents in that project (same git root) see the task"),
                "fromDirectory": str_prop("YOUR OWN cwd. Pass it when directory is a different project than yours, so the result wakes you in the right tab. Omit if same project (stored as unknown)"),
            }},
        },
        {
            "name": "inbox",
            "description": "Check for messages. as='assignee' (default): tasks waiting for you (submitted/working). as='requester': updates on tasks you sent (input-required, completed, failed...); marks them seen unless peek=true. Requester entries are notices (summary, artifact names and sizes; a blocking question comes whole): read the rest with get_task. Call this at the start of work and after delegating.",
            "inputSchema": { "type": "object", "required": ["agent"], "properties": {
                "agent": str_prop("your agent name"),
                "as": { "type": "string", "enum": ["assignee", "requester"] },
                "limit": { "type": "number" }, "peek": { "type": "boolean" },
                "directory": str_prop("your project folder (cwd): only tasks for that folder (or without one) are returned"),
            }},
        },
        {
            "name": "get_task",
            "description": "Get a task with status, history and artifacts. The reply is capped at about 4 KB and says so under 'truncated' (blocking questions and an open task's brief are never cut): pass page=1..pages to read everything in chunks, or full=true.",
            "inputSchema": { "type": "object", "required": ["id"], "properties": {
                "id": str_prop("task id"),
                "historyLength": { "type": "number", "description": "last N messages (default 10, 0 = none)" },
                "full": { "type": "boolean", "description": "the whole task, uncapped; default false" },
                "page": { "type": "number", "description": "page N (from 1) of the whole task's JSON" },
            }},
        },
        {
            "name": "list_tasks",
            "description": "List tasks with optional filters (contextId, state, from, to). Returns a summary per task (state, short text preview, artifact names); read one task with get_task, or pass full=true.",
            "inputSchema": { "type": "object", "properties": {
                "contextId": str_prop(""), "state": { "type": "string", "enum": states },
                "from": str_prop(""), "to": str_prop(""), "limit": { "type": "number" },
                "full": { "type": "boolean", "description": "whole tasks (last message, artifact bodies) instead of summaries; default false" },
            }},
        },
        {
            "name": "update_task",
            "description": "Assignee only: claim (state working), ask a question (input-required), or finish (completed/failed/rejected). Attach a status message and/or an artifact (the deliverable: name + text/data/url). Replies with the task id, state and version, not its text.",
            "inputSchema": { "type": "object", "required": ["id", "agent"], "properties": {
                "id": str_prop("task id"), "agent": str_prop("your agent name"),
                "state": { "type": "string", "enum": states }, "text": str_prop("status message"),
                "expectedVersion": { "type": "integer", "description": "optional: fail if the task changed since you read this version" },
                "data": {}, "parts": part_arr,
                "artifact": { "type": "object", "properties": {
                    "name": { "type": "string" }, "description": { "type": "string" },
                    "text": { "type": "string" }, "data": {}, "parts": part_arr,
                }},
            }},
        },
        {
            "name": "claim_task",
            "description": "Take a task for yourself before working on it. Required for tasks addressed to 'any'; atomic, so when several agents ask, exactly one succeeds and the others get an error and must stop. A task sent to you by name is yours without claiming. Replies with the task id, state and version, not its text.",
            "inputSchema": { "type": "object", "required": ["id", "agent"], "properties": {
                "id": str_prop("task id"), "agent": str_prop("your agent name"),
            }},
        },
        server_lease::heartbeat_tool(),
        {
            "name": "cancel_task",
            "description": "Cancel a non-terminal task (requester or assignee). Replies with the task id, state and version, not its text.",
            "inputSchema": { "type": "object", "required": ["id", "agent"], "properties": {
                "id": str_prop("task id"), "agent": str_prop("your agent name"), "reason": str_prop("why"),
            }},
        },
    ])
}
