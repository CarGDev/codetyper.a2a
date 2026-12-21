//! Hardening found by review: sixteen-hex key ids, links never followed when reading the sidecar or
//! copying a key for backup, and stale staged keys cleaned up under the lock.
use super::enable::{Hooks, enable, reissue};
use super::files::{Layout, backup_key, read_sidecar};
use super::keys::os_entropy;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-harden-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    enable(&dir, true, &Hooks::new(os_entropy)).unwrap();
    dir
}

fn age(path: &std::path::Path, minutes: u64) {
    let when = SystemTime::now() - Duration::from_secs(minutes * 60);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn key_ids_are_sixteen_hex_characters_everywhere() {
    let h = home("kid");
    let l = Layout::new(&h);
    let listed = std::fs::read_to_string(h.join("auth/trusted-keys")).unwrap();
    let label = listed.split_whitespace().next().unwrap().to_string();
    assert_eq!(label.len(), 16);
    assert_eq!(read_sidecar(&l, "orchestrator"), [label]);
    reissue(&h, "orchestrator", true, &Hooks::new(os_entropy)).unwrap();
    let kids = read_sidecar(&l, "orchestrator");
    assert_eq!(kids.len(), 2);
    assert!(kids.iter().all(|k| k.len() == 16));
}

#[test]
fn a_symlink_is_never_followed_for_the_sidecar_or_a_backup() {
    let h = home("links");
    let l = Layout::new(&h);
    let sidecar = h.join("auth/signing/orchestrator.kid");
    let elsewhere = h.join("elsewhere");
    std::fs::write(&elsewhere, "0123456789abcdef\n").unwrap();
    std::fs::remove_file(&sidecar).unwrap();
    symlink(&elsewhere, &sidecar).unwrap();
    assert!(read_sidecar(&l, "orchestrator").is_empty());
    let key = h.join("auth/signing/orchestrator.key");
    let moved = h.join("moved.key");
    std::fs::rename(&key, &moved).unwrap();
    symlink(&moved, &key).unwrap();
    assert!(backup_key(&l, "orchestrator").is_err());
    assert!(
        !std::fs::read_dir(h.join("auth/signing"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".bak-"))
    );
}

#[test]
fn stale_staged_keys_are_cleaned_up_and_nothing_else_is_touched() {
    let h = home("stale");
    let signing = h.join("auth/signing");
    let write = |name: &str| {
        let path = signing.join(name);
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    };
    let stale = write("build.key.new");
    age(&stale, 11);
    let fresh = write("mentor.key.new");
    age(&fresh, 1);
    let other = write("notes.txt");
    age(&other, 60);
    let odd = write(".hidden.key.new");
    age(&odd, 60);
    let linked = signing.join("linked.key.new");
    symlink(&other, &linked).unwrap();
    let out = enable(&h, true, &Hooks::new(os_entropy))
        .unwrap()
        .join("\n");
    assert!(out.contains("already enabled"), "{out}");
    assert!(!stale.exists(), "a stale staged key is removed");
    assert!(
        fresh.exists() && other.exists() && odd.exists(),
        "recent files and other names stay"
    );
    assert!(
        std::fs::symlink_metadata(&linked).is_ok(),
        "a link is not ours to remove"
    );
}
