//! The command layer while this release cannot mint credentials: writing the key list is refused
//! (`CREDENTIAL_MINTER_AVAILABLE` is false), and anything that already exists is reported loudly.
use super::enable::{Hooks, enable};
use super::keys::os_entropy;
use super::{dispatch, dispatch_init};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::status::{REFUSAL, WARNING};

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn names(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            out.push(entry.path().display().to_string());
            if entry.path().is_dir() {
                stack.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

fn enabled_home(name: &str) -> PathBuf {
    let h = home(name);
    enable(&h, true, &Hooks::new(os_entropy)).unwrap();
    h
}

#[test]
fn writing_is_refused_with_the_exact_message_and_nothing_is_written() {
    let h = home("refuse");
    let before = names(&h);
    let out = dispatch_init(&args(&["--identity", "--yes"]), &h, false);
    assert_eq!(out.code, 1);
    assert_eq!(out.err, [format!("identity: {REFUSAL}")]);
    assert_eq!(names(&h), before);
    let reissue = dispatch(&args(&["reissue", "orchestrator", "--yes"]), &h, false);
    assert_eq!(
        (reissue.code, reissue.err),
        (1, vec![format!("identity: {REFUSAL}")])
    );
    assert_eq!(names(&h), before);
}

#[test]
fn the_dry_runs_still_work_and_carry_the_warning() {
    let h = home("dry");
    let init = dispatch_init(&args(&["--identity"]), &h, false);
    assert_eq!(init.code, 0);
    let text = init.out.join("\n");
    assert!(
        text.contains("dry run") && text.contains("identity cannot be enabled yet:"),
        "{text}"
    );
    assert!(names(&h).is_empty());
    let enabled = enabled_home("dry-reissue");
    let reissue = dispatch(&args(&["reissue", "orchestrator"]), &enabled, false);
    assert_eq!(reissue.code, 0);
    assert!(
        reissue
            .out
            .join("\n")
            .contains("identity cannot be enabled yet:")
    );
}

#[test]
fn with_a_minter_the_write_path_works_through_the_parameter() {
    let h = home("minter");
    let out = dispatch_init(&args(&["--identity", "--yes"]), &h, true);
    assert_eq!(out.code, 0, "{:?}", out.err);
    assert!(h.join("auth/trusted-keys").exists());
}

#[test]
fn an_existing_list_can_be_disabled_and_status_warns_loudly_about_it() {
    let h = enabled_home("existing");
    let status = dispatch(&args(&["status"]), &h, false);
    assert_eq!(status.code, 0);
    assert!(status.out.iter().any(|l| l == WARNING), "{:?}", status.out);
    let with_minter = dispatch(&args(&["status"]), &h, true);
    assert!(!with_minter.out.iter().any(|l| l.contains("WARNING")));
    let disabled = dispatch(&args(&["disable", "--yes"]), &h, false);
    assert_eq!(disabled.code, 0, "{:?}", disabled.err);
    assert!(!h.join("auth/trusted-keys").exists());
}

#[test]
fn a_repeated_or_empty_dir_is_a_usage_error() {
    let h = home("dirs");
    for list in [
        vec!["--identity", "--dir", "/a", "--dir", "/b"],
        vec!["--identity", "--dir", ""],
        vec!["--identity", "--dir"],
        vec!["--identity", "--dir", "--yes"],
    ] {
        assert_eq!(dispatch_init(&args(&list), &h, true).code, 2, "{list:?}");
    }
}

#[test]
fn a_runtime_home_that_others_can_write_is_refused_even_for_a_dry_run() {
    let h = home("open-home");
    std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o777)).unwrap();
    for list in [vec!["--identity"], vec!["--identity", "--yes"]] {
        let out = dispatch_init(&args(&list), &h, true);
        assert_eq!(out.code, 1, "{list:?}");
        assert!(
            out.err.join(" ").contains("runtime home is not private"),
            "{:?}",
            out.err
        );
    }
    assert!(!h.join("auth").exists());
}
