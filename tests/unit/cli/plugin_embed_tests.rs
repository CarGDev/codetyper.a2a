use super::*;

#[test]
fn installed_dependencies_are_not_embeddable() {
    for rel in [
        "agent-capabilities/node_modules/x.js",
        "agent-capabilities/node_modules/@opentui/core/index.js",
        "agent-capabilities/node_modules/.bin/tsc",
        "node_modules/solid-js/package.json",
    ] {
        assert!(!is_embeddable(Path::new(rel)), "must be skipped: {rel}");
    }
}

#[test]
fn sources_and_lock_files_are_embeddable() {
    for rel in [
        "agent-capabilities/src/tui.tsx",
        "agent-capabilities/package.json",
        "agent-capabilities/package-lock.json",
        "a2a/panels.tsx",
    ] {
        assert!(is_embeddable(Path::new(rel)), "must be kept: {rel}");
    }
}

#[test]
fn a_name_that_only_contains_node_modules_is_kept() {
    assert!(is_embeddable(Path::new(
        "agent-capabilities/my_node_modules.md"
    )));
}

#[test]
fn retain_drops_only_the_dependency_files() {
    let mut files = vec![
        (PathBuf::from("agent-capabilities/package.json"), 1),
        (PathBuf::from("agent-capabilities/node_modules/x.js"), 2),
        (PathBuf::from("agent-capabilities/src/index.ts"), 3),
    ];
    retain_embeddable(&mut files);
    let kept: Vec<i32> = files.iter().map(|(_, value)| *value).collect();
    assert_eq!(kept, vec![1, 3]);
}
