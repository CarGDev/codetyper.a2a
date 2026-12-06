//! Two real processes racing `enable`, and the wrong-owner case (which needs root to set up).
use super::enable::{Hooks, enable};
use super::keys::{KeyProblem, os_entropy, read_signing_key};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

const WORKER_HOME: &str = "A2A_IDENTITY_WORKER_HOME";

/// Runs as a child of `two_processes_racing_enable_create_exactly_once`; a no-op in a normal run.
#[test]
fn worker_for_the_process_test() {
    let Some(home) = std::env::var_os(WORKER_HOME) else {
        return;
    };
    let result = enable(std::path::Path::new(&home), true, &Hooks::new(os_entropy));
    match result {
        Ok(lines) if lines.join(" ").contains("already enabled") => {
            println!("IDENTITY-RESULT already")
        }
        Ok(lines) if lines.join(" ").contains("created") => println!("IDENTITY-RESULT created"),
        Ok(_) => println!("IDENTITY-RESULT other"),
        Err(e) => println!("IDENTITY-RESULT error {e}"),
    }
}

#[test]
fn two_processes_racing_enable_create_exactly_once() {
    let home = std::env::temp_dir().join(format!("a2a-idrace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let exe = std::env::current_exe().unwrap();
    let spawn = || {
        Command::new(&exe)
            .args([
                "identity::process_tests::worker_for_the_process_test",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(WORKER_HOME, &home)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let children = [spawn(), spawn(), spawn()];
    let mut results = Vec::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        results.extend(
            text.lines()
                .filter_map(|l| l.split("IDENTITY-RESULT ").nth(1))
                .map(String::from),
        );
    }
    assert_eq!(results.len(), 3, "{results:?}");
    assert_eq!(
        results.iter().filter(|r| *r == "created").count(),
        1,
        "{results:?}"
    );
    assert_eq!(
        results.iter().filter(|r| *r == "already").count(),
        2,
        "{results:?}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join("auth/trusted-keys"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn a_key_file_owned_by_another_user_is_refused_when_run_as_root() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("skipped: setting up a file owned by another user needs root");
        return;
    }
    let dir = std::env::temp_dir().join(format!("a2a-idowner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("k.key");
    std::fs::write(&key, format!("{}\n", "ab".repeat(32))).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let path = std::ffi::CString::new(key.to_str().unwrap()).unwrap();
    // SAFETY: the path is a valid C string; uid 1 is another user.
    assert_eq!(unsafe { libc::chown(path.as_ptr(), 1, 1) }, 0);
    assert_eq!(
        read_signing_key(&key, &dir).err(),
        Some(KeyProblem::WrongOwner)
    );
}
