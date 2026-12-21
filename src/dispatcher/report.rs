//! The compact report an A2A worker sends back, as the dispatcher states it in the task prompt. The same
//! five fields are pinned in every agent template by `docs/report-back.md`.

pub const REPORT_FIELDS: &str =
    "STATUS, SUMMARY (<=8 lines), FILES (path:line), EVIDENCE (command: result), BLOCKERS";

/// Only the orchestrator talks to the user: every other agent's chat reply is one token.
pub const CHAT_RULE: &str = "Chat reply: exactly one lowercase token (send | failed | updated | done); everything else via A2A.";

/// Longest assignee-prompt tail, in bytes; keeps every task prompt short.
pub const ASSIGNEE_TAIL_MAX_BYTES: usize = 360;

/// Appended to the assignee prompt: how to report and that a blocking choice is relayed complete.
pub fn assignee_tail() -> String {
    format!(
        " Report as {REPORT_FIELDS}; ask only when no safe default exists, and relay any blocking choice complete. {CHAT_RULE}"
    )
}

/// Appended to the requester wake.
pub fn requester_tail() -> &'static str {
    " Relay any blocking choice to the user complete."
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/report_tests.rs"]
mod tests;
