use super::shows_session;

#[test]
fn a_claude_follow_window_opens_for_every_delivery() {
    let dir = std::env::temp_dir().display().to_string();
    assert!(shows_session("claude", &dir, Some(&dir)), "same project");
    assert!(shows_session("claude", &dir, None), "requester unknown");
    assert!(shows_session(
        "claude",
        &dir,
        Some("/elsewhere/other-project")
    ));
}

#[test]
fn an_opencode_tab_opens_only_for_a_delivery_to_another_project() {
    let dir = std::env::temp_dir().display().to_string();
    assert!(
        !shows_session("opencode", &dir, Some(&dir)),
        "same project: no tab"
    );
    assert!(
        !shows_session("opencode", &dir, None),
        "requester unknown: no tab"
    );
    assert!(
        shows_session("opencode", &dir, Some("/elsewhere/other-project")),
        "another project: tab"
    );
}
