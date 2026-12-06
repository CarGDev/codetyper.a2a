//! `Gate::load` reads `auth/trusted-keys` through a safe reader: a list or directory that others
//! can write, a link, a FIFO, an oversized or malformed list all fail closed (`Enforced(None)`),
//! while an absent list stays `Gate::Open` whatever state the directory is in.
use super::test_support::mint;
use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

fn mode(path: &Path, bits: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
}

fn write(path: &Path, text: &str, bits: u32) {
    std::fs::write(path, text).unwrap();
    mode(path, bits);
}

/// A runtime home with a valid list and a fresh credential file; returns (home, credential).
fn fresh_home(name: &str) -> (PathBuf, PathBuf) {
    let home = std::env::temp_dir().join(format!("a2a-trusted-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("auth")).unwrap();
    mode(&home, 0o700);
    mode(&home.join("auth"), 0o700);
    let now = chrono::Utc::now().timestamp();
    let minted = mint("s1", "/p", now, now + 600, "j-trusted");
    write(&home.join("auth/trusted-keys"), &minted.keys_line, 0o600);
    let credential = home.join("credential");
    write(&credential, &minted.credential, 0o600);
    (home, credential)
}

fn load(home: &Path, credential: &Path) -> Gate {
    Gate::load(home, Some(credential), chrono::Utc::now().timestamp())
}

fn is_authenticated(gate: &Gate) -> bool {
    matches!(gate, Gate::Enforced(Some(_)))
}

fn is_fail_closed(gate: &Gate) -> bool {
    matches!(gate, Gate::Enforced(None))
}

#[test]
fn a_private_list_in_a_private_directory_is_accepted() {
    let (home, cred) = fresh_home("valid");
    assert!(is_authenticated(&load(&home, &cred)));
}

#[test]
fn a_world_readable_but_not_writable_list_is_accepted() {
    let (home, cred) = fresh_home("readable");
    mode(&home.join("auth/trusted-keys"), 0o644);
    assert!(is_authenticated(&load(&home, &cred)));
}

#[test]
fn a_list_others_can_write_is_refused() {
    for bits in [0o666, 0o620, 0o602] {
        let (home, cred) = fresh_home(&format!("writable-{bits:o}"));
        mode(&home.join("auth/trusted-keys"), bits);
        assert!(is_fail_closed(&load(&home, &cred)), "{bits:o}");
    }
}

#[test]
fn a_symlinked_list_is_refused() {
    let (home, cred) = fresh_home("link");
    let list = home.join("auth/trusted-keys");
    let real = home.join("real-keys");
    std::fs::rename(&list, &real).unwrap();
    symlink(&real, &list).unwrap();
    assert!(is_fail_closed(&load(&home, &cred)));
}

#[test]
fn a_directory_or_fifo_in_place_of_the_list_is_refused() {
    let (home, cred) = fresh_home("kinds");
    let list = home.join("auth/trusted-keys");
    std::fs::remove_file(&list).unwrap();
    std::fs::create_dir(&list).unwrap();
    assert!(is_fail_closed(&load(&home, &cred)));
    std::fs::remove_dir(&list).unwrap();
    let path = std::ffi::CString::new(list.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let (home2, cred2) = (home.clone(), cred.clone());
    let done = std::thread::spawn(move || load(&home2, &cred2));
    let gate = done.join().expect("a FIFO must not hang or panic the load");
    assert!(is_fail_closed(&gate));
}

#[test]
fn a_group_or_world_writable_or_linked_auth_directory_is_refused() {
    let (home, cred) = fresh_home("dir-mode");
    mode(&home.join("auth"), 0o777);
    assert!(is_fail_closed(&load(&home, &cred)));
    mode(&home.join("auth"), 0o770);
    assert!(is_fail_closed(&load(&home, &cred)));

    let (home, cred) = fresh_home("dir-link");
    let real = home.join("auth-real");
    std::fs::rename(home.join("auth"), &real).unwrap();
    symlink(&real, home.join("auth")).unwrap();
    assert!(is_fail_closed(&load(&home, &cred)));
}

#[test]
fn an_oversized_three_key_duplicate_or_empty_list_is_refused() {
    let line = |kid: &str, n: u8| {
        let key = ed25519_dalek::SigningKey::from_bytes(&[n; 32]).verifying_key();
        let hex: String = key.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("{kid} {hex}\n")
    };
    let valid = fresh_home("seed").0.join("auth/trusted-keys");
    let first = std::fs::read_to_string(valid).unwrap();
    let cases: Vec<(&str, String)> = vec![
        (
            "oversized",
            format!("{first}\n{}", "# padding\n".repeat(2_000)),
        ),
        (
            "three",
            format!("{first}\n{}{}", line("k2", 2), line("k3", 3)),
        ),
        ("duplicate", format!("{first}\n{first}")),
        ("empty", String::new()),
        ("garbage", "not a key list\n".into()),
    ];
    for (name, text) in cases {
        let (home, cred) = fresh_home(&format!("content-{name}"));
        write(&home.join("auth/trusted-keys"), &text, 0o600);
        assert!(is_fail_closed(&load(&home, &cred)), "{name}");
    }
}

#[test]
fn an_absent_list_stays_open_whatever_the_directory_looks_like() {
    let (home, cred) = fresh_home("absent");
    std::fs::remove_file(home.join("auth/trusted-keys")).unwrap();
    assert!(matches!(load(&home, &cred), Gate::Open));
    mode(&home.join("auth"), 0o777);
    assert!(matches!(load(&home, &cred), Gate::Open));
    std::fs::remove_dir_all(home.join("auth")).unwrap();
    assert!(matches!(load(&home, &cred), Gate::Open));
    symlink(home.join("nowhere"), home.join("auth")).unwrap();
    assert!(matches!(load(&home, &cred), Gate::Open));
}
