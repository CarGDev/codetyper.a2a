//! `codetypera2a help` documents the lease setting and no longer the removed stall setting.
use std::process::Command;

#[test]
fn help_lists_the_lease_setting_not_the_stall_one() {
    let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .arg("help")
        .env("A2A_NO_DISPATCHER", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("DISPATCH_LEASE_SECS"), "{text}");
    assert!(
        text.contains("0 = only the sweep is off"),
        "the kill switch is documented: {text}"
    );
    assert!(
        text.contains("a2a_heartbeat_task"),
        "agents are told how to keep a lease alive: {text}"
    );
    assert!(!text.contains("DISPATCH_STALL_SECS"), "{text}");
}

#[test]
fn help_and_docs_state_the_default_lease_of_sixty_seconds() {
    let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .arg("help")
        .env("A2A_NO_DISPATCHER", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Default 60."), "{text}");
    assert!(
        !text.contains("Default 600"),
        "the interim default is gone: {text}"
    );
    assert!(
        text.contains("at least 1 h"),
        "the mid-turn cap floor is documented: {text}"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for file in ["README.md", "a2a/PROTOCOL.md"] {
        let doc = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(
            !doc.contains("600 s by default") && !doc.contains("default 600 s"),
            "{file} still names the interim default"
        );
        assert!(doc.contains("60 s"), "{file} names the default lease");
        assert!(doc.contains("lease expired"), "{file} explains the failure");
    }
}
