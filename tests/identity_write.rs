//! The identity commands through the binary, over a temp runtime home: exit codes, that plain
//! `init` never creates identity files, and that no output ever carries a 64-hex secret.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-idwrite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    dir
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .args(args)
        .env("HOME", root.join("home"))
        .env("CODETYPERA2A_HOME", root.join("runtime"))
        .env("OPENCODE_CONFIG_DIR", root.join("oc"))
        .env("PATH", "/usr/bin:/bin")
        .env("A2A_NO_LINK", "1")
        .output()
        .expect("run binary")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A run of 64 or more hex characters: a seed or a public key.
fn has_long_hex(s: &str) -> bool {
    let mut run = 0;
    for c in s.chars() {
        run = if c.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= 64 {
            return true;
        }
    }
    false
}

#[test]
fn a_dry_run_writes_nothing_and_exits_zero() {
    let root = temp("dry");
    let out = run(&root, &["init", "--identity"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains("dry run"));
    assert!(
        !root.join("runtime").exists(),
        "not even the runtime home is created"
    );
}

const REFUSAL: &str = "identity cannot be enabled yet: this release cannot mint credentials for the orchestrator, so it would be unable to create tasks. Per-agent credentials arrive with unit U6; nothing was written.";

#[test]
fn writing_is_refused_in_this_release_and_nothing_is_created() {
    let root = temp("refused");
    for args in [
        vec!["init", "--identity", "--yes"],
        vec!["identity", "reissue", "orchestrator", "--yes"],
    ] {
        let out = run(&root, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", text(&out));
        assert!(text(&out).contains(REFUSAL), "{}", text(&out));
    }
    assert!(!root.join("runtime").exists(), "nothing was written");
    let dry = run(&root, &["init", "--identity"]);
    assert_eq!(dry.status.code(), Some(0));
    assert!(text(&dry).contains("identity cannot be enabled yet:"));
}

#[test]
fn an_existing_list_is_reported_and_can_be_disabled_without_printing_a_key() {
    let root = temp("existing");
    let auth = root.join("runtime/auth");
    std::fs::create_dir_all(auth.join("signing")).unwrap();
    for dir in [root.join("runtime"), auth.clone(), auth.join("signing")] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let public = "0f0e0d0c0b0a09080706050403020100ffeeddccbbaa99887766554433221100";
    std::fs::write(
        auth.join("trusted-keys"),
        format!("0123456789abcdef {public}\n"),
    )
    .unwrap();
    std::fs::set_permissions(
        auth.join("trusted-keys"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let mut all = String::new();
    for (args, code) in [
        (vec!["identity", "status"], 0),
        (vec!["doctor"], 0),
        (vec!["identity", "disable"], 0),
        (vec!["identity", "disable", "--yes"], 0),
        (vec!["identity", "status"], 0),
    ] {
        let out = run(&root, &args);
        let shown = text(&out);
        if args[0] != "doctor" {
            assert_eq!(out.status.code(), Some(code), "{args:?}: {shown}");
        }
        all.push_str(&shown);
    }
    assert!(
        all.contains("WARNING: identity is enabled but this release cannot mint credentials"),
        "{all}"
    );
    assert!(all.contains("identity: off (legacy trust)"), "{all}");
    assert!(!has_long_hex(&all), "a 64-hex value was printed");
    assert!(!auth.join("trusted-keys").exists());
}

#[test]
fn usage_errors_exit_two_and_write_nothing() {
    let root = temp("usage");
    for args in [
        vec!["init", "--identity", "--claude"],
        vec!["init", "--identity", "--diff"],
        vec!["init", "--identity", "--vscode"],
        vec!["init", "--identity", "--policy-migrate"],
        vec!["init", "--identity", "--bogus"],
        vec!["init", "--identity", "--dir"],
        vec!["identity", "bogus"],
        vec!["identity", "disable", "--bogus"],
        vec!["identity", "reissue"],
        vec!["identity", "reissue", "--yes"],
    ] {
        let out = run(&root, &args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
    assert!(!root.join("runtime").exists());
    let bad_name = run(&root, &["identity", "reissue", "../evil", "--yes"]);
    assert_eq!(bad_name.status.code(), Some(1));
}

#[test]
fn plain_init_never_creates_identity_files() {
    let root = temp("plain");
    let out = run(
        &root,
        &[
            "init",
            "--opencode",
            "--yes",
            "--no-models",
            "--no-link",
            "--no-ollama",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!root.join("runtime/auth").exists());
    assert!(!root.join("home/.codetypera2a/auth").exists());
}

#[test]
fn help_lists_the_commands() {
    let root = temp("help");
    let help = text(&run(&root, &["help"]));
    for needle in [
        "--identity",
        "identity reissue",
        "identity disable",
        "identity status",
    ] {
        assert!(help.contains(needle), "{needle}");
    }
}
