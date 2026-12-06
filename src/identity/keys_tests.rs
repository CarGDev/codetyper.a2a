use super::keys::*;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-keys-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put(path: &Path, bytes: &[u8], mode: u32) {
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn fixed(buf: &mut [u8]) -> bool {
    buf.fill(0x5A);
    true
}

fn failing(_buf: &mut [u8]) -> bool {
    false
}

#[test]
fn the_kid_is_the_first_sixteen_hex_chars_of_the_sha256_of_the_public_key() {
    // SHA-256 of 32 zero bytes is 66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925.
    assert_eq!(kid(&[0u8; 32]), "66687aadf862bd77");
    assert_eq!(hex(&[0x00, 0xAB, 0xff]), "00abff");
}

#[test]
fn wipe_zeroes_the_whole_buffer() {
    let mut secret = vec![0xFFu8; 97];
    wipe(&mut secret);
    assert!(secret.iter().all(|b| *b == 0));
}

#[test]
fn the_seed_comes_from_the_injected_entropy_and_a_failure_means_none() {
    let seed = generate_seed(fixed).expect("seed");
    assert_eq!(seed.expose(), &[0x5A; 32]);
    assert!(
        generate_seed(failing).is_none(),
        "never fall back to anything else"
    );
    let expected = ed25519_dalek::SigningKey::from_bytes(&[0x5A; 32]).verifying_key();
    assert_eq!(public_key(&seed), *expected.as_bytes());
}

#[test]
fn the_os_entropy_gives_different_seeds() {
    let a = generate_seed(os_entropy).unwrap();
    let b = generate_seed(os_entropy).unwrap();
    assert_ne!(a.expose(), b.expose());
    assert_ne!(a.expose(), &[0u8; 32]);
}

#[test]
fn agent_names_are_validated() {
    for good in ["orchestrator", "build", "a", "a.b_c-d", &"x".repeat(64)] {
        assert!(valid_agent_name(good), "{good}");
    }
    for bad in [
        "",
        ".hidden",
        "..",
        "a/b",
        "a b",
        "a\n",
        "é",
        "../x",
        &"x".repeat(65),
        "a\0b",
    ] {
        assert!(!valid_agent_name(bad), "{bad:?}");
    }
}

#[test]
fn a_written_key_is_private_from_creation_65_bytes_and_never_overwritten() {
    let dir = temp("write");
    let path = dir.join("orchestrator.key");
    let seed = generate_seed(fixed).unwrap();
    write_signing_key_new(&path, &seed).unwrap();
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(meta.len(), 65);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{}\n", "5a".repeat(32))
    );
    assert!(
        write_signing_key_new(&path, &seed).is_err(),
        "create_new refuses an existing file"
    );
    let back = read_signing_key(&path, &dir).unwrap();
    assert_eq!(back.expose(), seed.expose());
}

#[test]
fn the_reader_refuses_every_unsafe_or_malformed_file() {
    let dir = temp("read");
    let good = format!("{}\n", "ab".repeat(32));
    let key = dir.join("k.key");
    for mode in [0o644, 0o640, 0o604, 0o660] {
        put(&key, good.as_bytes(), mode);
        assert_eq!(
            read_signing_key(&key, &dir).err(),
            Some(KeyProblem::Mode),
            "{mode:o}"
        );
    }
    put(&key, good.as_bytes(), 0o600);
    assert!(read_signing_key(&key, &dir).is_ok());
    for (bytes, want) in [
        (good.trim_end().as_bytes().to_vec(), KeyProblem::Size),
        (format!("{good}\n").into_bytes(), KeyProblem::Size),
        (vec![b'a'; 200], KeyProblem::Size),
        (
            format!("{}\n", "zz".repeat(32)).into_bytes(),
            KeyProblem::NotHex,
        ),
        (
            format!("{}\n", "AB".repeat(32)).into_bytes(),
            KeyProblem::NotHex,
        ),
        (
            format!("{}x", "ab".repeat(32)).into_bytes(),
            KeyProblem::NotHex,
        ),
    ] {
        put(&key, &bytes, 0o600);
        assert_eq!(read_signing_key(&key, &dir).err(), Some(want));
    }
    let link = dir.join("link.key");
    put(&key, good.as_bytes(), 0o600);
    symlink(&key, &link).unwrap();
    assert_eq!(
        read_signing_key(&link, &dir).err(),
        Some(KeyProblem::Symlink)
    );
    let fifo = dir.join("fifo.key");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert_eq!(
        read_signing_key(&fifo, &dir).err(),
        Some(KeyProblem::NotRegular)
    );
    let sub = dir.join("dir.key");
    std::fs::create_dir(&sub).unwrap();
    assert_eq!(
        read_signing_key(&sub, &dir).err(),
        Some(KeyProblem::NotRegular)
    );
    assert_eq!(
        read_signing_key(&dir.join("absent.key"), &dir).err(),
        Some(KeyProblem::Unreadable)
    );
    let _ = std::fs::OpenOptions::new().mode(0o600);
}
