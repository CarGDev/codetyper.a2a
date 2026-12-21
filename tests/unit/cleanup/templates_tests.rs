use super::*;

#[test]
fn the_installed_templates_are_listed_by_relative_path() {
    assert!(agent_files().iter().any(|name| name == "orchestrator.md"));
    assert!(agent_files().len() >= 22);
    assert!(command_files().iter().any(|name| name == "plan-new.md"));
    for name in ["a2a-answer.md", "a2a-continue.md", "a2a-cancel.md"] {
        assert!(
            command_files().iter().any(|n| n == name),
            "uninstall must know {name}"
        );
    }
}
