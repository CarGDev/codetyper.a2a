use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-oneshot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, mode: u32) {
    std::fs::write(path, "credential-text").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_private_regular_file_is_read_once_and_unlinked() {
    let dir = temp("ok");
    let file = dir.join("cred");
    write(&file, 0o600);
    assert_eq!(
        take_one_shot(&file, &dir).as_deref(),
        Some("credential-text")
    );
    assert!(!file.exists());
    assert_eq!(take_one_shot(&file, &dir), None);
}

#[test]
fn a_symlink_is_refused_and_removed_but_its_target_is_left_alone() {
    let dir = temp("link");
    let (target, link) = (dir.join("target"), dir.join("cred"));
    write(&target, 0o600);
    symlink(&target, &link).unwrap();
    assert_eq!(take_one_shot(&link, &dir), None);
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "the link is unlinked"
    );
    assert!(target.exists(), "the target is untouched");
}

#[test]
fn a_group_readable_file_and_a_directory_are_refused_and_unlinked() {
    let dir = temp("mode");
    let file = dir.join("cred");
    write(&file, 0o640);
    assert_eq!(take_one_shot(&file, &dir), None);
    assert!(!file.exists());
    let sub = dir.join("subdir");
    std::fs::create_dir(&sub).unwrap();
    assert_eq!(take_one_shot(&sub, &dir), None);
}

#[test]
fn a_path_swapped_between_open_and_unlink_is_not_deleted() {
    let dir = temp("unlink-swap");
    let (file, other) = (dir.join("cred"), dir.join("other"));
    write(&file, 0o600);
    write(&other, 0o600);
    let swap = || {
        std::fs::remove_file(&file).unwrap();
        std::fs::rename(&other, &file).unwrap();
    };
    assert_eq!(take_one_shot_with(&file, &dir, &swap), None, "fail closed");
    assert!(file.exists(), "the swapped-in file is not ours to delete");
}

#[test]
fn a_path_swapped_after_the_open_does_not_change_what_was_checked() {
    let dir = temp("swap");
    let (file, other) = (dir.join("cred"), dir.join("other"));
    write(&file, 0o600);
    write(&other, 0o600);
    // The checks use the descriptor: the file that was opened is the one read, even if the
    // path is replaced by a link to another file straight after.
    let opened = std::fs::File::open(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    symlink(&other, &file).unwrap();
    assert!(opened.metadata().unwrap().is_file());
    assert_eq!(
        take_one_shot(&file, &dir),
        None,
        "the swapped-in link is refused"
    );
    assert!(other.exists());
}
