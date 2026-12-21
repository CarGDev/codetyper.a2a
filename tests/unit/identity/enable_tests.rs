//! Enable, reissue and disable over temp runtime homes: what is written, with which modes and in
//! which order, what a crash leaves behind, and that no output ever carries key bytes.
use super::enable::*;
use super::keys::*;
use crate::hub::auth::test_support::{claims, sign_payload_with};
use crate::hub::auth::{Gate, TrustedKeys, authenticate_connection};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

fn fill(byte: u8, buf: &mut [u8]) -> bool {
    buf.fill(byte);
    true
}
fn entropy_a(buf: &mut [u8]) -> bool {
    fill(0xA1, buf)
}
fn entropy_b(buf: &mut [u8]) -> bool {
    fill(0xB2, buf)
}
fn entropy_c(buf: &mut [u8]) -> bool {
    fill(0xC3, buf)
}
fn entropy_fail(_buf: &mut [u8]) -> bool {
    false
}

fn hooks(entropy: Entropy) -> Hooks {
    Hooks::new(entropy)
}

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-enable-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

/// Path, mode and content of every entry below `root`, in order.
fn tree(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let body = if meta.is_file() {
                std::fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            out.push(format!(
                "{} {:o} {:x?}",
                path.display(),
                meta.permissions().mode() & 0o7777,
                body
            ));
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn list(home: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(home.join("auth/trusted-keys"))
        .unwrap()
        .lines()
        .map(|l| {
            let mut f = l.split_whitespace();
            (f.next().unwrap().to_string(), f.next().unwrap().to_string())
        })
        .collect()
}

fn seed_hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

fn public_hex(byte: u8) -> String {
    let seed = Seed::from_bytes([byte; 32]);
    hex(&public_key(&seed))
}

fn no_secrets(lines: &[String], bytes: &[u8]) {
    let text = lines.join("\n");
    assert!(!text.contains(&seed_hex(bytes[0])), "seed leaked: {text}");
    assert!(
        !text.contains(&public_hex(bytes[0])),
        "public key leaked: {text}"
    );
}

#[test]
fn a_dry_run_writes_nothing_not_even_the_auth_folder() {
    let h = home("dry");
    let before = tree(&h);
    let out = enable(&h, false, &hooks(entropy_a)).unwrap().join("\n");
    assert_eq!(tree(&h), before);
    assert!(!h.join("auth").exists());
    assert!(
        out.contains("dry run") && out.contains("orchestrator.key") && out.contains("0600"),
        "{out}"
    );
}

#[test]
fn enabling_creates_exactly_the_files_with_the_right_modes() {
    let h = home("create");
    let out = enable(&h, true, &hooks(entropy_a)).unwrap();
    no_secrets(&out, &[0xA1]);
    assert_eq!(mode_of(&h.join("auth")), 0o700);
    assert_eq!(mode_of(&h.join("auth/signing")), 0o700);
    let key = h.join("auth/signing/orchestrator.key");
    assert_eq!(mode_of(&key), 0o600);
    assert_eq!(
        std::fs::read_to_string(&key).unwrap(),
        format!("{}\n", seed_hex(0xA1))
    );
    let entries = list(&h);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].1, public_hex(0xA1));
    let kid = entries[0].0.clone();
    assert_eq!(
        kid,
        super::keys::kid(&public_key(&Seed::from_bytes([0xA1; 32])))
    );
    assert_eq!(
        std::fs::read_to_string(h.join("auth/signing/orchestrator.kid")).unwrap(),
        format!("{kid}\n")
    );
    assert_eq!(mode_of(&h.join("auth/signing/orchestrator.kid")), 0o600);
    assert_eq!(mode_of(&h.join("auth/trusted-keys")), 0o600);
    let mut names: Vec<String> = ["auth", "auth/signing"]
        .iter()
        .flat_map(|d| {
            std::fs::read_dir(h.join(d))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            ".lock",
            "orchestrator.key",
            "orchestrator.kid",
            "signing",
            "trusted-keys"
        ]
    );
    assert!(out.join("\n").contains(&kid));
    assert!(
        out.join("\n").contains("ENFORCED for the primary agent"),
        "{out:?}"
    );
}

#[test]
fn a_second_run_changes_nothing() {
    let h = home("twice");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let before = tree(&h);
    let out = enable(&h, true, &hooks(entropy_b)).unwrap().join("\n");
    assert!(out.contains("already enabled"), "{out}");
    assert_eq!(tree(&h), before);
}

#[test]
fn a_failed_entropy_source_refuses_and_writes_nothing() {
    let h = home("entropy");
    let before = tree(&h);
    let err = enable(&h, true, &hooks(entropy_fail)).unwrap_err();
    assert!(err.contains("randomness"), "{err}");
    assert_eq!(tree(&h), before);
}

#[test]
fn a_crash_after_the_key_is_written_is_completed_by_the_next_run_without_a_new_key() {
    let h = home("crash");
    let crash = Hooks::crashing(entropy_a);
    assert!(enable(&h, true, &crash).is_err());
    let key = h.join("auth/signing/orchestrator.key");
    let written = std::fs::read(&key).unwrap();
    assert!(!h.join("auth/trusted-keys").exists());
    let out = enable(&h, true, &hooks(entropy_b)).unwrap().join("\n");
    assert_eq!(
        std::fs::read(&key).unwrap(),
        written,
        "the key is not regenerated"
    );
    assert_eq!(list(&h)[0].1, public_hex(0xA1));
    assert!(out.contains("completed"), "{out}");
}

#[test]
fn a_list_entry_without_its_key_file_is_refused_with_recovery_text() {
    let h = home("nokey");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    std::fs::remove_file(h.join("auth/signing/orchestrator.key")).unwrap();
    let err = enable(&h, true, &hooks(entropy_b)).unwrap_err();
    assert!(err.contains("recover") || err.contains("disable"), "{err}");
}

#[test]
fn a_full_list_without_this_key_points_to_reissue() {
    let h = home("full");
    std::fs::create_dir_all(h.join("auth")).unwrap();
    std::fs::set_permissions(h.join("auth"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let text = format!("one {}\ntwo {}\n", public_hex(1), public_hex(2));
    std::fs::write(h.join("auth/trusted-keys"), text).unwrap();
    std::fs::set_permissions(
        h.join("auth/trusted-keys"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let err = enable(&h, true, &hooks(entropy_a)).unwrap_err();
    assert!(err.contains("identity reissue orchestrator"), "{err}");
}

#[test]
fn symlinks_and_loose_folders_are_refused() {
    let h = home("links");
    let elsewhere = home("links-elsewhere");
    symlink(&elsewhere, h.join("auth")).unwrap();
    assert!(enable(&h, true, &hooks(entropy_a)).is_err());
    assert!(
        std::fs::read_dir(&elsewhere).unwrap().next().is_none(),
        "nothing written through the link"
    );

    let h = home("loose");
    std::fs::create_dir_all(h.join("auth")).unwrap();
    std::fs::set_permissions(h.join("auth"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(enable(&h, true, &hooks(entropy_a)).is_err());
    std::fs::set_permissions(h.join("auth"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir_all(h.join("auth/signing")).unwrap();
    std::fs::set_permissions(
        h.join("auth/signing"),
        std::fs::Permissions::from_mode(0o750),
    )
    .unwrap();
    assert!(enable(&h, true, &hooks(entropy_a)).is_err());

    let h = home("keylink");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let key = h.join("auth/signing/orchestrator.key");
    let moved = h.join("moved.key");
    std::fs::rename(&key, &moved).unwrap();
    symlink(&moved, &key).unwrap();
    assert!(enable(&h, true, &hooks(entropy_a)).is_err());
}

#[test]
fn two_enables_at_once_create_once_and_the_other_sees_it_enabled() {
    let h = home("race");
    let results: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let h = h.clone();
                scope.spawn(move || enable(&h, true, &hooks(entropy_a)).unwrap().join("\n"))
            })
            .collect();
        handles.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(
        results
            .iter()
            .filter(|r| r.contains("already enabled"))
            .count(),
        1,
        "{results:?}"
    );
    assert_eq!(list(&h).len(), 1);
}

#[test]
fn reissue_rotates_keeping_the_previous_kid_and_backs_the_old_key_up() {
    let h = home("rotate");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let first = list(&h)[0].0.clone();
    let out = reissue(&h, "orchestrator", true, &hooks(entropy_b)).unwrap();
    no_secrets(&out, &[0xB2]);
    no_secrets(&out, &[0xA1]);
    let entries = list(&h);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].1, public_hex(0xB2), "the new key is first");
    assert_eq!(
        entries[1].0, first,
        "the previous kid is kept as the second key"
    );
    let signing = h.join("auth/signing");
    assert_eq!(
        std::fs::read_to_string(signing.join("orchestrator.key")).unwrap(),
        format!("{}\n", seed_hex(0xB2))
    );
    let backups: Vec<_> = std::fs::read_dir(&signing)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().contains(".key.bak-"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(mode_of(&backups[0]), 0o600);
    assert_eq!(
        std::fs::read_to_string(&backups[0]).unwrap(),
        format!("{}\n", seed_hex(0xA1))
    );
    let sidecar = std::fs::read_to_string(signing.join("orchestrator.kid")).unwrap();
    assert_eq!(sidecar.lines().count(), 2);
    assert_eq!(mode_of(&signing.join("orchestrator.kid")), 0o600);

    reissue(&h, "orchestrator", true, &hooks(entropy_c)).unwrap();
    let entries = list(&h);
    assert_eq!(entries.len(), 2);
    assert!(
        entries.iter().all(|(kid, _)| *kid != first),
        "the oldest kid is dropped"
    );
}

#[test]
fn old_backups_are_pruned_to_five_and_only_strict_names() {
    let h = home("prune");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let signing = h.join("auth/signing");
    std::fs::write(signing.join("orchestrator.key.bak-notes"), "mine").unwrap();
    for _ in 0..8 {
        reissue(&h, "orchestrator", true, &hooks(os_entropy)).unwrap();
    }
    let names: Vec<String> = std::fs::read_dir(&signing)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let strict = names
        .iter()
        .filter(|n| n.starts_with("orchestrator.key.bak-2"))
        .count();
    assert!(strict <= 5, "{names:?}");
    assert!(
        names.iter().any(|n| n == "orchestrator.key.bak-notes"),
        "a name outside the pattern is never pruned"
    );
}

#[test]
fn a_slot_held_by_another_agents_key_blocks_a_reissue() {
    let h = home("slots");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    reissue(&h, "build", true, &hooks(entropy_b)).unwrap();
    assert_eq!(list(&h).len(), 2);
    let err = reissue(&h, "mentor", true, &hooks(entropy_a)).unwrap_err();
    assert!(err.contains("another") || err.contains("slot"), "{err}");
    let err = reissue(&h, "orchestrator", true, &hooks(entropy_a)).unwrap_err();
    assert!(err.contains("another") || err.contains("slot"), "{err}");
    assert!(reissue(&h, "../x", true, &hooks(entropy_a)).is_err());
}

#[test]
fn a_reissue_dry_run_writes_nothing_and_needs_identity_on() {
    let h = home("reissue-dry");
    assert!(
        reissue(&h, "orchestrator", true, &hooks(entropy_a))
            .unwrap_err()
            .contains("off")
    );
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let before = tree(&h);
    let out = reissue(&h, "orchestrator", false, &hooks(entropy_b))
        .unwrap()
        .join("\n");
    assert!(out.contains("dry run"));
    assert_eq!(tree(&h), before);
}

#[test]
fn disable_moves_the_list_away_and_enabling_again_rebuilds_it() {
    let h = home("disable");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let key_before = std::fs::read(h.join("auth/signing/orchestrator.key")).unwrap();
    let before = tree(&h);
    assert!(disable(&h, false).unwrap().join("\n").contains("dry run"));
    assert_eq!(tree(&h), before);
    let out = disable(&h, true).unwrap().join("\n");
    assert!(out.contains("init --identity"), "{out}");
    assert!(!h.join("auth/trusted-keys").exists());
    assert!(
        std::fs::read_dir(h.join("auth"))
            .unwrap()
            .flatten()
            .any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with("trusted-keys.disabled-"))
    );
    assert!(matches!(Gate::load(&h, None, 0), Gate::Open));
    assert_eq!(
        std::fs::read(h.join("auth/signing/orchestrator.key")).unwrap(),
        key_before
    );
    assert!(disable(&h, true).is_err(), "already off");

    let out = enable(&h, true, &hooks(entropy_b)).unwrap().join("\n");
    assert_eq!(
        std::fs::read(h.join("auth/signing/orchestrator.key")).unwrap(),
        key_before,
        "the key is reused"
    );
    assert_eq!(list(&h)[0].1, public_hex(0xA1));
    assert!(
        out.contains("completed") || out.contains("rebuilt"),
        "{out}"
    );
}

#[test]
fn a_credential_signed_with_the_generated_key_authenticates_against_the_generated_list() {
    let h = home("e2e");
    enable(&h, true, &hooks(entropy_a)).unwrap();
    let (kid, _) = list(&h).remove(0);
    let owner = &h;
    let seed = read_signing_key(&h.join("auth/signing/orchestrator.key"), owner).unwrap();
    let signing = ed25519_dalek::SigningKey::from_bytes(seed.expose());
    let now = chrono::Utc::now().timestamp();
    let mut c = claims("s1", "/p", now, now + 600, "j-e2e");
    c["kid"] = kid.into();
    let cred = sign_payload_with(&signing, &c.to_string());
    let text = std::fs::read_to_string(h.join("auth/trusted-keys")).unwrap();
    let keys = TrustedKeys::parse(&text, "").unwrap();
    let caller = authenticate_connection(
        &cred,
        &keys,
        &crate::hub::auth::Registry::default(),
        now,
        &|_, _| true,
    );
    assert_eq!(caller.unwrap().agent(), "orchestrator");
}

#[test]
fn generated_keys_differ_between_runs() {
    let (a, b) = (home("diff-a"), home("diff-b"));
    let real = Hooks::new(os_entropy);
    enable(&a, true, &real).unwrap();
    enable(&b, true, &real).unwrap();
    assert_ne!(
        std::fs::read(a.join("auth/signing/orchestrator.key")).unwrap(),
        std::fs::read(b.join("auth/signing/orchestrator.key")).unwrap()
    );
}
