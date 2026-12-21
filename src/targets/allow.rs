//! The exact tool ids an agent may call on the a2a hub, in each target's spelling. Nothing here is ever a wildcard:
//! a pattern like `*`, `mcp__*` or `a2a_*`, a whole-server entry, or an allow-all flag is refused, so a target can
//! only grant the hub tools listed in `A2A_TOOLS`. A test ties that list to the hub's real tool catalog.
//!
//! The Claude dispatcher still passes its own `mcp__a2a__*` (our own server, decided before this module existed);
//! it is left as it is so Claude behaviour stays byte-identical. New targets use `exact_ids` only.

/// Every tool the hub serves (`hub::server::tool_names`), by bare name.
pub const A2A_TOOLS: [&str; 24] = [
    "register_agent",
    "list_agents",
    "send_message",
    "inbox",
    "get_task",
    "list_tasks",
    "update_task",
    "claim_task",
    "cancel_task",
    "heartbeat_task",
    "get_current_task",
    "report_task_result",
    "ask_question",
    "answer_question",
    "get_questions",
    "retry_task",
    "reassign_task",
    "ack_event",
    "publish_artifact",
    "get_artifact",
    "wait_for_answer",
    "wait_for_tasks",
    "create_checkpoint",
    "verify_task",
];

/// Words that turn a permission entry into allow-everything, whatever the target calls the switch.
const ALLOW_ALL_WORDS: [&str; 6] = [
    "allow-all",
    "allowall",
    "trust-all",
    "dangerously",
    "force",
    "yolo",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `mcp__a2a__<tool>`
    Claude,
    /// `a2a_<tool>`
    Opencode,
    /// `a2a/<tool>`. UNVERIFIED against VS Code: the `<server>/<tool>` syntax inside an agent's `tools` list.
    Vscode,
}

impl Format {
    fn prefix(self) -> &'static str {
        match self {
            Format::Claude => "mcp__a2a__",
            Format::Opencode => "a2a_",
            Format::Vscode => "a2a/",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowError {
    Empty,
    /// A wildcard, whole-server entry, flag or anything else that grants more than one named tool.
    Broad(String),
    /// Not one of the hub's tools in this format.
    Unknown(String),
}

/// Every hub tool as an exact id of `format`.
pub fn exact_ids(format: Format) -> Vec<String> {
    A2A_TOOLS
        .iter()
        .map(|tool| format!("{}{tool}", format.prefix()))
        .collect()
}

fn is_broad(format: Format, entry: &str) -> bool {
    let lower = entry.to_lowercase();
    let prefix = format.prefix();
    let server_only = entry == prefix.trim_end_matches(['_', '/']) || entry == prefix;
    entry.starts_with('-')
        || entry.contains(['*', '?', ' '])
        || server_only
        || ALLOW_ALL_WORDS.iter().any(|w| lower.contains(w))
}

/// Accept `entry` only when it is exactly one hub tool in `format`.
pub fn validate(format: Format, entry: &str) -> Result<(), AllowError> {
    if entry.is_empty() {
        return Err(AllowError::Empty);
    }
    if is_broad(format, entry) {
        return Err(AllowError::Broad(entry.to_string()));
    }
    if exact_ids(format).iter().any(|id| id == entry) {
        Ok(())
    } else {
        Err(AllowError::Unknown(entry.to_string()))
    }
}

pub fn validate_all(format: Format, entries: &[String]) -> Result<(), AllowError> {
    entries.iter().try_for_each(|entry| validate(format, entry))
}

#[cfg(test)]
#[path = "../../tests/unit/targets/allow_tests.rs"]
mod tests;
