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
