//! `codetypera2a identity status`: read-only, never prints key bytes, runs against a temp runtime home.
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

const KEY: &str = "0f0e0d0c0b0a09080706050403020100ffeeddccbbaa99887766554433221100";

fn run(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .args(args)
        .env("CODETYPERA2A_HOME", home)
        .env("HOME", home)
        .env("A2A_NO_LINK", "1")
        .output()
        .expect("run binary")
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-idstatus-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("auth/signing")).unwrap();
    for sub in ["", "auth", "auth/signing"] {
        std::fs::set_permissions(dir.join(sub), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn disabled_is_reported_and_exits_zero() {
    let home = temp("off");
    let out = run(&home, &["identity", "status"]);
    assert!(out.status.success());
    assert!(text(&out.stdout).contains("identity: off (legacy trust)"));
}

#[test]
fn enabled_lists_key_ids_and_file_modes_but_never_key_bytes() {
    let home = temp("on");
    std::fs::write(home.join("auth/trusted-keys"), format!("k-one {KEY}\n")).unwrap();
    std::fs::set_permissions(
        home.join("auth/trusted-keys"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let seed = "ab".repeat(32);
    std::fs::write(
        home.join("auth/signing/orchestrator.key"),
        format!("{seed}\n"),
    )
    .unwrap();
    std::fs::set_permissions(
        home.join("auth/signing/orchestrator.key"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let out = run(&home, &["identity", "status"]);
    let all = format!("{}{}", text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{all}");
    assert!(all.contains("identity: on"), "{all}");
    assert!(all.contains("k-one"), "{all}");
    assert!(
        all.contains("orchestrator.key") && all.contains("0600"),
        "{all}"
    );
    assert!(
        !all.contains(KEY) && !all.contains(&seed),
        "no key bytes: {all}"
    );
}

#[test]
fn an_unsafe_list_is_reported_and_exits_one() {
    let home = temp("bad");
    std::fs::write(home.join("auth/trusted-keys"), format!("k-one {KEY}\n")).unwrap();
    std::fs::set_permissions(
        home.join("auth/trusted-keys"),
        std::fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    let out = run(&home, &["identity", "status"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("writable"));
}

#[test]
fn usage_errors_exit_two_and_help_lists_the_command() {
    let home = temp("usage");
    assert_eq!(run(&home, &["identity"]).status.code(), Some(2));
    assert_eq!(run(&home, &["identity", "bogus"]).status.code(), Some(2));
    assert_eq!(
        run(&home, &["identity", "status", "--bogus"]).status.code(),
        Some(2)
    );
    let help = text(&run(&home, &["help"]).stdout);
    assert!(help.contains("identity status"));
}
