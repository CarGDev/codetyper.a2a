//! One-shot credential file read.
use super::MAX_CREDENTIAL_BYTES;
use std::path::Path;

/// Read a credential file once. The file is opened with `O_NOFOLLOW` (a symlink is refused) and
/// `O_NONBLOCK` (a FIFO cannot stall the start), and every check runs on the opened descriptor,
/// never on the path, so what was checked is what is read: a regular file,
/// owner-only, owned by the runtime home's owner. The path is unlinked only if it still names the
/// file that was opened (a name swapped in meanwhile is left alone and the read fails closed).
#[cfg(unix)]
pub(super) fn take_one_shot(path: &Path, owner_of: &Path) -> Option<String> {
    take_one_shot_with(path, owner_of, &|| {})
}

/// `take_one_shot` with a hook that runs between the open and the unlink (tests use it to swap
/// the path at exactly that moment).
#[cfg(unix)]
pub(super) fn take_one_shot_with(
    path: &Path,
    owner_of: &Path,
    between_open_and_unlink: &dyn Fn(),
) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok();
    between_open_and_unlink();
    let Some(file) = opened else {
        let _ = std::fs::remove_file(path);
        return None;
    };
    // Unlink only the file that was opened: if the name now points elsewhere (swapped in between),
    // that file is not ours to delete and the read fails closed. A window remains between this
    // comparison and the unlink (unlink-by-name cannot be made conditional on the inode): it needs
    // a same-user process that wins a race of microseconds, and can only delete a file in the
    // runtime home, never read the credential.
    let same_file = std::fs::symlink_metadata(path)
        .ok()
        .zip(file.metadata().ok())
        .is_some_and(|(named, opened)| named.dev() == opened.dev() && named.ino() == opened.ino());
    if !same_file {
        return None;
    }
    let _ = std::fs::remove_file(path);
    let meta = file.metadata().ok()?;
    let owner = std::fs::metadata(owner_of).ok()?.uid();
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.uid() != owner {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_CREDENTIAL_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

#[cfg(not(unix))]
pub(super) fn take_one_shot(_path: &Path, _owner_of: &Path) -> Option<String> {
    None
}

#[cfg(all(test, unix))]
mod tests {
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
}
