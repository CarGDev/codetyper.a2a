use super::*;

fn args(v: Value) -> Args {
    v.as_object().unwrap().clone()
}

#[test]
fn a_completed_result_is_accepted_and_rendered_in_the_legacy_sections() {
    let report = validate(&args(json!({
        "outcome": "completed", "summary": "added the endpoint",
        "files": [{ "path": "src/api.rs", "operation": "modified", "lineStart": 10, "lineEnd": 42 }],
        "evidence": [{ "type": "test", "description": "cargo test api: 12 passed", "passed": true }],
        "artifacts": [{ "name": "api-notes" }], "sideEffects": { "occurred": false },
    })))
    .unwrap();
    assert_eq!(
        (report.state, report.side_effects, report.failure_code),
        ("completed", "none", None)
    );
    assert_eq!(
        report.payload["evidence"][0]["verified"], false,
        "evidence is a claim, never a verified fact"
    );
    let text = render(&report);
    for part in [
        "STATUS: completed",
        "SUMMARY: added the endpoint",
        "- src/api.rs:10-42 (modified)",
        "not verified by the hub",
        "[passed]",
        "ARTIFACTS:",
    ] {
        assert!(text.contains(part), "{part} missing in {text}");
    }
}

#[test]
fn outcomes_and_their_required_fields_are_checked() {
    let refused = |v: Value| validate(&args(v)).unwrap_err();
    assert!(
        refused(json!({ "outcome": "done", "summary": "x" })).contains("'outcome' must be one of")
    );
    assert!(refused(json!({ "outcome": "completed" })).contains("'summary' is required"));
    assert!(
        refused(json!({ "outcome": "failed", "summary": "x" })).contains("at least one blocker")
    );
    assert!(
        refused(json!({ "outcome": "input_required", "summary": "x" }))
            .contains("needs a 'question'")
    );
    let blocker = json!([{ "code": "VALIDATION_FAILED", "description": "d" }]);
    assert!(
        refused(json!({ "outcome": "completed", "summary": "x", "blockers": blocker }))
            .contains("no blockers")
    );
    assert!(refused(json!({ "outcome": "failed", "summary": "x", "blockers": [{ "code": "MADE_UP", "description": "d" }] })).contains("is not known"));
    assert!(refused(json!({ "outcome": "completed", "summary": "x", "files": [{ "path": "../../etc/passwd" }] })).contains("not an acceptable path"));
    assert!(
        refused(json!({ "outcome": "completed", "summary": "x", "files": "all of them" }))
            .contains("must be a list")
    );
}

#[test]
fn a_failure_keeps_its_code_missing_capabilities_and_unknown_side_effects() {
    let report = validate(&args(json!({
        "outcome": "failed", "summary": "no browser tools in this session",
        "blockers": [{ "code": "required_capability_unavailable", "category": "tools", "description": "playwright MCP is not loaded",
                       "recoverable": true, "missingCapabilities": ["browser.navigate", "browser.click"] }],
    })))
    .unwrap();
    assert_eq!(
        report.failure_code,
        Some(failure::REQUIRED_CAPABILITY_UNAVAILABLE)
    );
    assert!(report.recoverable);
    assert_eq!(
        report.side_effects, "unknown",
        "silence about side effects is not 'none'"
    );
    assert_eq!(
        report.missing_capabilities,
        ["browser.navigate", "browser.click"]
    );
    assert!(render(&report).contains("SIDE EFFECTS: unknown"));
}

#[test]
fn a_blocker_that_needs_a_decision_waits_for_it_instead_of_failing() {
    let report = validate(&args(json!({
        "outcome": "blocked", "summary": "two possible designs",
        "blockers": [{ "code": "USER_DECISION_REQUIRED", "description": "reuse the v1 contract or write v2?", "requiresUserDecision": true }],
    })))
    .unwrap();
    assert_eq!(report.state, "input-required");
    assert_eq!(
        report.question.as_deref(),
        Some("reuse the v1 contract or write v2?")
    );
    let plain = validate(&args(json!({ "outcome": "blocked", "summary": "x", "blockers": [{ "code": "VALIDATION_FAILED", "description": "d" }] }))).unwrap();
    assert_eq!((plain.state, plain.question), ("failed", None));
}

#[test]
fn a_secret_in_a_report_is_redacted_before_it_is_stored_or_rendered() {
    let report = validate(&args(json!({
        "outcome": "completed", "summary": "deployed with API_KEY=sk-live-abcdef1234567890abcdef",
        "evidence": [{ "description": "curl -H 'Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz0123456789' ok" }],
    })))
    .unwrap();
    let stored = format!("{}{}", report.payload, render(&report));
    assert!(
        !stored.contains("sk-live") && !stored.contains("ghp_"),
        "{stored}"
    );
    assert!(stored.contains("[redacted]"));
}
