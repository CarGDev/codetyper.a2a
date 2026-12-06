//! The spawn helper of the integration tests starts children from an EMPTY environment: nothing of the developer's
//! shell (a `CLAUDE_BIN`, a `DISPATCH_BACKEND`, credentials) can reach a spawned dispatcher or `oc`, so a test can never
//! run a real claude, opencode or tmux. This crate holds one test and poisons its own process environment first.
mod common;

use std::process::Command;

#[test]
fn a_poisoned_parent_environment_is_invisible_to_a_spawned_child() {
    let dir = std::env::temp_dir().join(format!("a2a-spawn-env-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    // SAFETY: this crate runs a single test, so no other thread reads the environment meanwhile.
    unsafe {
        std::env::set_var("CLAUDE_BIN", "/nonexistent/should-not-run");
        std::env::set_var("DISPATCH_BACKEND", "claude");
        std::env::set_var("A2A_CLAUDE_AUTH", "poisoned");
        std::env::set_var("A2A_CREDENTIAL_FILE", "/nonexistent/credentials");
    }
    let mut command = Command::new("/usr/bin/env");
    common::isolate(&mut command, &dir, dir.join("bin"));
    let out = String::from_utf8(command.output().unwrap().stdout).unwrap();
    for poisoned in [
        "CLAUDE_BIN",
        "DISPATCH_BACKEND",
        "A2A_CLAUDE_AUTH",
        "A2A_CREDENTIAL_FILE",
    ] {
        assert!(
            !out.contains(poisoned),
            "{poisoned} leaked into the child:\n{out}"
        );
    }
    assert!(
        out.contains(&format!("PATH={}", dir.join("bin").display())),
        "{out}"
    );
    assert!(out.contains(&format!("HOME={}", dir.display())), "{out}");
    // tmux never reaches the developer's server: a private socket folder and no inherited pane
    unsafe {
        std::env::set_var("TMUX", "/tmp/developer-tmux,1,0");
        std::env::set_var("TMUX_PANE", "%9");
    }
    let mut tmux = Command::new("/usr/bin/env");
    common::isolate(&mut tmux, &dir, dir.join("bin"));
    common::isolate_tmux(&mut tmux, &dir);
    let out = String::from_utf8(tmux.output().unwrap().stdout).unwrap();
    assert!(
        out.contains(&format!("TMUX_TMPDIR={}", dir.join("tmux").display())),
        "{out}"
    );
    assert!(
        !out.lines()
            .any(|l| l.starts_with("TMUX=") || l.starts_with("TMUX_PANE=")),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
