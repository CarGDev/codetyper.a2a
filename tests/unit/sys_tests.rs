use super::is_dispatcher_command;

#[test]
fn dispatcher_is_recognised_under_both_names() {
    assert!(is_dispatcher_command(
        "/opt/homebrew/bin/codetypera2a dispatcher"
    ));
    assert!(is_dispatcher_command("/Users/me/.cargo/bin/oc dispatch"));
    assert!(!is_dispatcher_command("/Users/me/.cargo/bin/oc status"));
    assert!(!is_dispatcher_command("opencode dispatch"));
    assert!(!is_dispatcher_command(
        "/Users/me/.cargo/bin/codetypera2a hub"
    ));
}
