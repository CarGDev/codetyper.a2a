use super::{needs_tmux, tmux_problem};

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a2a_needs_tmux_installed_and_a_pane() {
    assert!(tmux_problem(true, false).is_some_and(|m| m.contains("not installed")));
    assert!(tmux_problem(false, true).is_some_and(|m| m.contains("not inside tmux")));
    assert_eq!(tmux_problem(true, true), None);
}

#[test]
fn plain_opencode_commands_do_not_need_tmux() {
    assert!(needs_tmux(&v(&[])));
    assert!(needs_tmux(&v(&["/some/folder"])));
    assert!(needs_tmux(&v(&["-c"])));
    assert!(needs_tmux(&v(&["--session", "ses_1"])));
    assert!(!needs_tmux(&v(&["models"])));
    assert!(!needs_tmux(&v(&["run", "hi"])));
    assert!(!needs_tmux(&v(&["--version"])));
}
