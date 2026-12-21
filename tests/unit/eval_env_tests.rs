use super::*;

#[test]
fn the_scenario_environment_does_not_inherit_the_callers_variables() {
    let dir = std::env::temp_dir().join(format!("a2a-eval-env-{}", std::process::id()));
    let mut command = Command::new("/usr/bin/env");
    // what a developer's shell would hand down
    command
        .env("CLAUDE_BIN", "/nonexistent/should-not-run")
        .env("DISPATCH_BACKEND", "claude")
        .env("A2A_CLAUDE_AUTH", "poisoned");
    apply_clean_env(&mut command, &dir);
    let out = String::from_utf8(command.output().unwrap().stdout).unwrap();
    for name in ["CLAUDE_BIN", "DISPATCH_BACKEND", "A2A_CLAUDE_AUTH"] {
        assert!(!out.contains(name), "{name} leaked:\n{out}");
    }
    assert!(
        out.contains(&format!("PATH={}", dir.join("bin").display())),
        "{out}"
    );
}
