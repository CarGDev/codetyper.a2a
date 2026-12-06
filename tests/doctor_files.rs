//! `codetypera2a doctor` end to end on a temp HOME, a temp hub and a PATH of stub scripts: the new option, the
//! exit codes and the promise that nothing outside the sandbox is read or written.
mod common;
use common::BIN;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const TOKEN: &str = "sk-live-planted-token-9f8e7d";

fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-doctor-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("home")).unwrap();
    dir
}

fn doctor(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("doctor")
        .args(args)
        .env_clear()
        .env("HOME", dir.join("home"))
        .env("A2A_DB", dir.join("hub.db"))
        .env("CODETYPERA2A_HOME", dir.join("runtime"))
        .env("OPENCODE_CONFIG_DIR", dir.join("opencode"))
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("PATH", dir.join("bin"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(here) = stack.pop() {
        for entry in std::fs::read_dir(&here).unwrap().flatten() {
            let path = entry.path();
            found.push(path.strip_prefix(dir).unwrap().display().to_string());
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn help_lists_the_workspace_option() {
    let out = Command::new(BIN).arg("help").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("doctor [--json] [--workspace <dir>]"),
        "{text}"
    );
}

#[test]
fn unknown_options_and_a_workspace_without_a_folder_exit_2() {
    let dir = sandbox("args");
    for args in [
        &["--bogus"][..],
        &["--workspace"][..],
        &["--workspace", "--json"][..],
    ] {
        let out = doctor(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("usage: codetypera2a doctor"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_run_on_an_empty_sandbox_lists_every_check_creates_nothing_and_leaks_nothing() {
    let dir = sandbox("run");
    std::fs::write(
        dir.join("home/.claude.json"),
        format!("{{\"mcpServers\":{{\"x\":{{\"env\":\"{TOKEN}\"}}}}}}"),
    )
    .unwrap();
    let before = listing(&dir);
    let out = doctor(
        &dir,
        &["--json", "--workspace", dir.join("home").to_str().unwrap()],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the hub check fails: there is no database"
    );
    assert!(
        text.contains("\"id\": \"claude-mcp\"") && text.contains("vscode-agents"),
        "{text}"
    );
    assert!(!text.contains(TOKEN) && !String::from_utf8_lossy(&out.stderr).contains(TOKEN));
    assert_eq!(listing(&dir), before, "doctor created something");
    let plain = doctor(&dir, &[]);
    let plain = String::from_utf8_lossy(&plain.stdout);
    assert!(plain.contains("skipped: pass --workspace"), "{plain}");
    let _ = std::fs::remove_dir_all(&dir);
}
