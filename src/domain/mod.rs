//! The domain API: what the harness does, as commands that change operational state and queries that read it.
//! Every transport (the MCP tools, the CLI, the dispatcher's follow-up stages, a future HTTP API) calls these and
//! nothing else; none of them decides a rule or writes a row of its own.
//!
//! A command checks who is calling and whether the change is allowed, then asks the persistence API (`store`) to
//! make it. It runs inside one `store::transaction`, so a result, its state change, its event and whatever recovery
//! it triggers are committed together or not at all. A command never talks to a model, a person or a network.
//!
//! The pure rules live here too: `results` (what a valid task result is), `failure` (the closed list of failure
//! codes) and `recovery` (what may happen automatically after a failure).
pub mod commands;
#[path = "commands_questions.rs"]
mod commands_questions;
#[path = "commands_recovery.rs"]
mod commands_recovery;
pub mod queries;
pub mod verification;

pub use crate::hub::{failure, results};

use crate::hub::db::{TaskRow, now};
use serde_json::{Value, json};
use uuid::Uuid;

/// Who is calling: the agent it acts as, the session its transport proved (if any) and the folder it works in.
#[derive(Debug, Clone, Copy, Default)]
pub struct Caller<'a> {
    pub agent: &'a str,
    pub session: Option<&'a str>,
    pub directory: Option<&'a str>,
}

/// The transport's own access check for a task (project scope under a credential). The domain decides roles; this
/// decides whether the caller may touch the task at all.
pub type Authorize<'a> = &'a dyn Fn(&TaskRow) -> Result<(), String>;

pub const TERMINAL: [&str; 4] = ["completed", "failed", "canceled", "rejected"];
/// A result was submitted and waits for its acceptance criteria to be settled.
pub const VERIFYING: &str = "verifying";

/// A message of a task's conversation, as every writer stores it.
pub fn message(role: &str, from: &str, task_id: &str, parts: Vec<Value>) -> Value {
    json!({
        "messageId": Uuid::new_v4().to_string(), "role": role, "from": from, "parts": parts,
        "timestamp": now(), "taskId": task_id,
    })
}

/// A note the harness itself adds to a task. The marker field cannot be set by an agent: an agent's message is
/// built from its name and its parts only.
pub fn hub_note(task_id: &str, reason: &str, text: &str) -> Value {
    let mut note = message("agent", "hub", task_id, vec![json!({ "text": text })]);
    note[crate::hub::recover_ops::HUB_MARKER] = json!(reason);
    note
}

/// The acknowledgment every command answers with: identity and state, never stored text.
pub fn ack(row: &TaskRow) -> Value {
    json!({
        "id": row.id, "contextId": row.context_id, "from": row.from_agent, "to": row.to_agent,
        "state": row.state, "version": row.version,
    })
}
