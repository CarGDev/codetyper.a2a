use super::*;

static UNKNOWN: CallerIdentity = CallerIdentity::Unknown;

fn input<'a>() -> ResolveInput<'a> {
    ResolveInput {
        agent: "x",
        per_agent: None,
        global: None,
        stored: None,
        explicit_session: None,
        identity: &UNKNOWN,
        detected_opencode_session: None,
        claude_available: true,
    }
}

#[test]
fn precedence_and_stored_conversion() {
    let identity = CallerIdentity::from_transport(Some("claude"), Some("opaque".into()));
    let mut value = input();
    value.per_agent = Some("claude");
    value.global = Some("opencode");
    value.identity = &identity;
    assert_eq!(
        resolve_backend(value).source,
        ResolutionSource::AgentOverride
    );
    assert_eq!(BackendKind::from_stored(None), Some(BackendKind::Opencode));
    assert_eq!(BackendKind::Claude.stored_name(), Some("claude"));
}

#[test]
fn unknown_invalid_and_unavailable_are_safe() {
    let mut value = input();
    value.per_agent = Some("secret");
    value.explicit_session = Some("opaque-session");
    let result = resolve_backend(value);
    assert_eq!(result.source, ResolutionSource::SafeDefault);
    assert!(!result.diagnostic.contains("secret") && !result.diagnostic.contains("opaque-session"));
    let identity = CallerIdentity::from_transport(Some("claude"), None);
    let mut value = input();
    value.identity = &identity;
    value.claude_available = false;
    assert_eq!(resolve_backend(value).source, ResolutionSource::SafeDefault);
}

#[test]
fn metadata_conflicts_become_unknown_and_explicit_session_wins() {
    assert_eq!(
        CallerIdentity::from_mcp_meta(Some(
            &serde_json::json!({"runtime":"claude", "backend":"opencode"})
        )),
        CallerIdentity::Unknown
    );
    assert_eq!(
        CallerIdentity::from_mcp_meta(Some(
            &serde_json::json!({"runtime":"claude", "backend":123})
        )),
        CallerIdentity::Unknown
    );
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("detected".into()));
    let mut value = input();
    value.identity = &identity;
    value.explicit_session = Some("explicit");
    value.detected_opencode_session = Some("detected");
    assert_eq!(
        resolve_backend(value).caller_session.as_deref(),
        Some("explicit")
    );
}

#[test]
fn trusted_identity_rejects_conflicting_adapter_metadata() {
    let identity = CallerIdentity::from_transport(Some("claude"), None);
    assert_eq!(
        identity.merge_mcp_meta(Some(&serde_json::json!({"runtime": "claude"}))),
        identity
    );
    assert_eq!(
        identity.merge_mcp_meta(Some(&serde_json::json!({"runtime": "opencode"}))),
        CallerIdentity::Unknown
    );
    assert_eq!(
        CallerIdentity::Unknown.merge_mcp_meta(Some(&serde_json::json!({"runtime": "claude"}))),
        CallerIdentity::Unknown
    );
}

#[test]
fn marker_diagnostics_are_categories_only() {
    let identity = CallerIdentity::from_transport(Some("claude"), None);
    let mut value = input();
    value.identity = &identity;
    value.claude_available = false;
    let result = resolve_backend(value);
    assert_eq!(result.source, ResolutionSource::SafeDefault);
    assert!(!result.diagnostic.contains("session"));
}
