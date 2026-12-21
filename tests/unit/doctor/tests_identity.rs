//! The `identity` check: off is a PASS that says how to enable it, a safe list is a PASS with the
//! key ids, an unsafe one is a WARN naming the class of problem. Nothing is ever created or read
//! beyond the list's own lines, and never key bytes.
use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

const KEY: &str = "0f0e0d0c0b0a09080706050403020100ffeeddccbbaa99887766554433221100";

fn fixture(name: &str) -> (PathBuf, Env) {
    let dir = std::env::temp_dir().join(format!("a2a-doctor-id-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("runtime/auth")).unwrap();
    std::fs::set_permissions(dir.join("runtime"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(
        dir.join("runtime/auth"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let env = Env {
        db: dir.join("hub.db"),
        pid_file: dir.join("dispatcher.pid"),
        lease_var: None,
        max_hops: 40,
        host: Host::isolated(&dir),
    };
    (dir, env)
}

fn list(dir: &std::path::Path, text: &str, bits: u32) {
    let path = dir.join("runtime/auth/trusted-keys");
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(bits)).unwrap();
}

#[test]
fn off_is_a_pass_that_says_how_to_enable() {
    let (_dir, env) = fixture("off");
    let check = checks_identity::identity(&env);
    assert_eq!((check.id, check.status), ("identity", Status::Pass));
    assert_eq!(
        check.detail,
        "off (legacy trust); enable with `codetypera2a init --identity`"
    );
}

#[test]
fn a_safe_list_is_a_pass_with_the_key_ids_and_never_the_key() {
    let (dir, env) = fixture("safe");
    list(&dir, &format!("# note\nk-one {KEY}\n"), 0o600);
    let check = checks_identity::identity_with(&env, true);
    assert_eq!(check.status, Status::Pass);
    assert!(check.detail.contains("k-one"), "{}", check.detail);
    assert!(!check.detail.contains(KEY));
}

#[test]
fn unsafe_files_are_a_warn_naming_the_problem_class() {
    for (name, expect) in [
        ("writable", "writable"),
        ("link", "symlink"),
        ("three", "keys"),
        ("dir", "directory"),
    ] {
        let (dir, env) = fixture(name);
        match name {
            "writable" => list(&dir, &format!("k1 {KEY}\n"), 0o666),
            "link" => {
                std::fs::write(dir.join("elsewhere"), format!("k1 {KEY}\n")).unwrap();
                symlink(dir.join("elsewhere"), dir.join("runtime/auth/trusted-keys")).unwrap();
            }
            "three" => list(&dir, &format!("a {KEY}\nb {KEY}\nc {KEY}\n"), 0o600),
            _ => {
                list(&dir, &format!("k1 {KEY}\n"), 0o600);
                std::fs::set_permissions(
                    dir.join("runtime/auth"),
                    std::fs::Permissions::from_mode(0o777),
                )
                .unwrap();
            }
        }
        let check = checks_identity::identity(&env);
        assert_eq!(check.status, Status::Warn, "{name}");
        assert!(check.detail.contains(expect), "{name}: {}", check.detail);
    }
}

#[test]
fn the_check_reads_only_and_creates_nothing() {
    let (dir, env) = fixture("readonly");
    let before: Vec<_> = std::fs::read_dir(dir.join("runtime/auth"))
        .unwrap()
        .collect();
    let _ = checks_identity::identity(&env);
    let after: Vec<_> = std::fs::read_dir(dir.join("runtime/auth"))
        .unwrap()
        .collect();
    assert_eq!(before.len(), after.len());
}

#[test]
fn an_existing_list_is_a_warn_while_the_release_cannot_mint_credentials() {
    let (dir, env) = fixture("no-minter");
    list(&dir, &format!("k-one {KEY}\n"), 0o600);
    let check = checks_identity::identity_with(&env, false);
    assert_eq!(check.status, Status::Warn);
    assert!(
        check.detail.contains("cannot mint credentials"),
        "{}",
        check.detail
    );
    assert!(
        check.detail.contains("codetypera2a identity disable --yes"),
        "{}",
        check.detail
    );
    assert_eq!(
        checks_identity::identity(&env).status,
        Status::Warn,
        "the release constant is false"
    );
}
