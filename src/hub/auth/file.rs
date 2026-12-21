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
#[path = "../../../tests/unit/hub/auth/file_tests.rs"]
mod tests;
