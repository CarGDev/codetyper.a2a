//! The failure taxonomy: one closed list of codes, each with a default handling. A code is what lets the hub decide
//! what happens after a failure without a model reading prose. Pure: no I/O.

/// What the hub does by default with a failure of a given code. The recovery policy (`hub::recovery`) may only make
/// this stricter (budgets, side effects), never looser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handling {
    /// Give the task to another agent that has what was missing.
    Reassign,
    /// Send the task to the same agent again, after a wait.
    Retry,
    /// A decision only the requester or the user can take: the task waits for it.
    AskRequester,
    /// Needs a person or an explicit policy (permissions, scope, money): never settled automatically.
    Escalate,
    /// The task waits for another task; nothing to recover.
    Wait,
    /// Something may have been changed: nothing is retried until somebody looked.
    Inspect,
    /// Nothing safe to do automatically: the requester is told.
    Notify,
}

pub const REQUIRED_CAPABILITY_UNAVAILABLE: &str = "REQUIRED_CAPABILITY_UNAVAILABLE";
pub const SESSION_DISCONNECTED: &str = "SESSION_DISCONNECTED";
pub const LEASE_EXPIRED: &str = "LEASE_EXPIRED";
pub const MODEL_RATE_LIMITED: &str = "MODEL_RATE_LIMITED";
pub const MODEL_CONTEXT_EXHAUSTED: &str = "MODEL_CONTEXT_EXHAUSTED";
pub const TOOL_TEMPORARILY_UNAVAILABLE: &str = "TOOL_TEMPORARILY_UNAVAILABLE";
pub const PERMISSION_DENIED: &str = "PERMISSION_DENIED";
pub const REQUIREMENTS_AMBIGUOUS: &str = "REQUIREMENTS_AMBIGUOUS";
pub const DEPENDENCY_NOT_READY: &str = "DEPENDENCY_NOT_READY";
pub const VALIDATION_FAILED: &str = "VALIDATION_FAILED";
pub const USER_DECISION_REQUIRED: &str = "USER_DECISION_REQUIRED";
pub const UNKNOWN_SIDE_EFFECTS: &str = "UNKNOWN_SIDE_EFFECTS";
pub const UNRECOVERABLE_ERROR: &str = "UNRECOVERABLE_ERROR";

/// Every code and its default handling.
pub const TAXONOMY: [(&str, Handling); 13] = [
    (REQUIRED_CAPABILITY_UNAVAILABLE, Handling::Reassign),
    (SESSION_DISCONNECTED, Handling::Retry),
    (LEASE_EXPIRED, Handling::Retry),
    (MODEL_RATE_LIMITED, Handling::Retry),
    (MODEL_CONTEXT_EXHAUSTED, Handling::Retry),
    (TOOL_TEMPORARILY_UNAVAILABLE, Handling::Retry),
    (PERMISSION_DENIED, Handling::Escalate),
    (REQUIREMENTS_AMBIGUOUS, Handling::AskRequester),
    (DEPENDENCY_NOT_READY, Handling::Wait),
    (VALIDATION_FAILED, Handling::Notify),
    (USER_DECISION_REQUIRED, Handling::Escalate),
    (UNKNOWN_SIDE_EFFECTS, Handling::Inspect),
    (UNRECOVERABLE_ERROR, Handling::Notify),
];

/// The code as the hub spells it, or `None` for a code that is not in the list (never coerced to a known one).
pub fn known(code: &str) -> Option<&'static str> {
    TAXONOMY
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(code.trim()))
        .map(|(known, _)| *known)
}

/// The default handling of `code`; an unknown code is only ever told to the requester.
pub fn handling(code: &str) -> Handling {
    TAXONOMY
        .iter()
        .find(|(known, _)| *known == code)
        .map_or(Handling::Notify, |(_, handling)| *handling)
}

/// The code of a failure the dispatcher or a backend wrote as text (their messages start with a fixed word). This
/// is the backend error mapping: observable runtime events, not an agent's own claim. `None`: not one of them.
pub fn classify_system_text(text: &str) -> Option<&'static str> {
    let lower = text.trim_start().to_ascii_lowercase();
    let starts = |prefix: &str| lower.starts_with(prefix);
    if starts("lease expired") {
        return Some(LEASE_EXPIRED);
    }
    if starts("no_session") || starts("dead_letter") {
        return Some(SESSION_DISCONNECTED);
    }
    if starts("no_agent") || starts("capability_unavailable") {
        return Some(REQUIRED_CAPABILITY_UNAVAILABLE);
    }
    if starts("verification_failed") {
        return Some(VALIDATION_FAILED);
    }
    if starts("question_expired") {
        return Some(USER_DECISION_REQUIRED);
    }
    if starts("directory_missing") {
        return Some(UNRECOVERABLE_ERROR);
    }
    if starts("agent_error") {
        return Some(classify_agent_error(&lower));
    }
    None
}

fn classify_agent_error(lower: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&[
        "rate limit",
        "rate_limit",
        "429",
        "overloaded",
        "too many requests",
    ]) {
        MODEL_RATE_LIMITED
    } else if has(&[
        "context length",
        "context window",
        "prompt is too long",
        "max_tokens",
    ]) {
        MODEL_CONTEXT_EXHAUSTED
    } else if has(&["permission", "not allowed", "denied"]) {
        PERMISSION_DENIED
    } else {
        UNRECOVERABLE_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_is_known_case_insensitively_and_unknown_ones_are_not_coerced() {
        for (code, _) in TAXONOMY {
            assert_eq!(known(&code.to_lowercase()), Some(code));
        }
        assert_eq!(known("SOMETHING_ELSE"), None);
        assert_eq!(handling("SOMETHING_ELSE"), Handling::Notify);
    }

    #[test]
    fn only_infrastructure_failures_default_to_an_automatic_action() {
        let automatic: Vec<&str> = TAXONOMY
            .iter()
            .filter(|(_, h)| matches!(h, Handling::Retry | Handling::Reassign))
            .map(|(code, _)| *code)
            .collect();
        assert_eq!(automatic.len(), 6);
        for decision in [
            PERMISSION_DENIED,
            USER_DECISION_REQUIRED,
            UNKNOWN_SIDE_EFFECTS,
            UNRECOVERABLE_ERROR,
            VALIDATION_FAILED,
        ] {
            assert!(!automatic.contains(&decision), "{decision}");
        }
    }

    #[test]
    fn dispatcher_and_backend_messages_map_to_codes() {
        for (text, code) in [
            ("lease expired: build did not renew", LEASE_EXPIRED),
            ("no_session: could not open a session", SESSION_DISCONNECTED),
            ("dead_letter: could not deliver", SESSION_DISCONNECTED),
            (
                "no_agent: opencode has no agent",
                REQUIRED_CAPABILITY_UNAVAILABLE,
            ),
            (
                "agent_error: build's turn failed: 429 rate limit",
                MODEL_RATE_LIMITED,
            ),
            (
                "agent_error: x's turn failed: prompt is too long",
                MODEL_CONTEXT_EXHAUSTED,
            ),
            (
                "agent_error: x's turn failed: no licence",
                UNRECOVERABLE_ERROR,
            ),
        ] {
            assert_eq!(classify_system_text(text), Some(code), "{text}");
        }
        assert_eq!(classify_system_text("STATUS: failed, lease expired"), None);
    }
}
