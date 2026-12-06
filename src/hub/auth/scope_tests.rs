//! Smaller U1d checks of the auth module: the one-shot credential is consumed even when the
//! revocation lists are unusable, and the invisible-character set is explicit and bounded.
use super::test_support::mint;
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_one_shot_file_is_consumed_even_when_the_revocation_lists_fail() {
    let home = std::env::temp_dir().join(format!("a2a-consume-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("auth")).unwrap();
    for dir in [home.clone(), home.join("auth")] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let now = chrono::Utc::now().timestamp();
    let minted = mint("s1", "/p", now, now + 600, "j-consume");
    let write = |path: std::path::PathBuf, text: &str| {
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write(home.join("auth/trusted-keys"), &minted.keys_line);
    std::fs::create_dir(home.join("auth/revoked-jti")).unwrap();
    let credential = home.join("credential");
    write(credential.clone(), &minted.credential);
    assert!(matches!(
        Gate::load(&home, Some(&credential), now),
        Gate::Enforced(None)
    ));
    assert!(
        !credential.exists(),
        "a failed start must not leave the credential on disk"
    );
}

/// (first, last) of every range of the explicit set refused in agent names.
const INVISIBLE: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

fn refused(c: char) -> bool {
    Gate::Enforced(None)
        .may_register(&format!("a{c}b"), None, None, 0, &|_, _| false)
        .is_err()
}

#[test]
fn every_range_of_the_explicit_invisible_set_is_refused_and_its_neighbours_are_not() {
    for &(first, last) in INVISIBLE {
        for code in [first, (first + last) / 2, last] {
            let c = char::from_u32(code).unwrap();
            assert!(refused(c), "U+{code:04X} must be refused");
        }
        for code in [first - 1, last + 1] {
            let inside_other = INVISIBLE.iter().any(|&(f, l)| (f..=l).contains(&code));
            if inside_other {
                continue;
            }
            let c = char::from_u32(code).unwrap();
            assert!(
                !refused(c),
                "U+{code:04X} is outside the set and stays allowed"
            );
        }
    }
}
