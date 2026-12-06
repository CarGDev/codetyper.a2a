//! The environment of an `oc eval` sandbox: empty but for what the scenario needs.
use std::process::Command;

/// Start the child from an EMPTY environment and give it only a sandbox `PATH` (the stub folder), a throw-away `HOME`
/// and config folders: nothing of the caller's shell (`CLAUDE_BIN`, `DISPATCH_BACKEND*`, credentials) is inherited, so a
/// scenario can never run a real claude, opencode or tmux. Must run before the other `.env` calls.
pub(crate) fn apply_clean_env(command: &mut Command, dir: &std::path::Path) {
    command
        .env_clear()
        .env("PATH", dir.join("bin"))
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("OPENCODE_CONFIG_DIR", dir.join("opencode-config"))
        .env("TMPDIR", std::env::temp_dir());
}

/// With `PATH` set to `bin`, `opencode` must be the stub and `claude` and `tmux` must not exist at all.
pub(crate) fn check_only_the_stub_is_reachable(bin: &std::path::Path) -> Result<(), String> {
    let out = Command::new("/bin/sh")
        .args([
            "-c",
            "command -v opencode; command -v claude; command -v tmux",
        ])
        .env("PATH", bin)
        .output()
        .map_err(|e| e.to_string())?;
    let found = String::from_utf8_lossy(&out.stdout);
    let expected = bin.join("opencode").display().to_string();
    match found.trim() == expected {
        true => Ok(()),
        false => Err(format!(
            "the sandbox PATH reaches more than its stub: {}",
            found.trim()
        )),
    }
}

#[cfg(test)]
mod tests {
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
}
