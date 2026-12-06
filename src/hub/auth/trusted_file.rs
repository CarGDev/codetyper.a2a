//! Safe read of `auth/trusted-keys`.
//!
//! The list is public keys, not a secret, but a list that others can write lets them add a key
//! and sign credentials, so it is read like a security file: opened with `O_NOFOLLOW|O_NONBLOCK`
//! (no link followed, a FIFO cannot stall the start), every check on the opened descriptor
//! (regular file, owned by the runtime home's owner, not group/world-writable, at most 16 KiB;
//! read bits are not checked because the content is public), and the `auth/` directory must be a
//! real directory of the same owner that others cannot write. An absent list is not a problem:
//! it means the identity feature is off (`Gate::Open`), whatever state the directory is in.
use std::path::Path;

const MAX_LIST_BYTES: u64 = 16 * 1024;

/// Why a list that exists cannot be trusted. The labels are fixed text, safe to show.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeyListProblem {
    Symlink,
    NotRegular,
    WrongOwner,
    Writable,
    TooLarge,
    Unreadable,
    DirectoryUnsafe,
}

impl KeyListProblem {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Symlink => "the key list is a symlink",
            Self::NotRegular => "the key list is not a regular file",
            Self::WrongOwner => "the key list belongs to another user",
            Self::Writable => "the key list is writable by others (group or world)",
            Self::TooLarge => "the key list is too large",
            Self::Unreadable => "the key list cannot be read",
            Self::DirectoryUnsafe => {
                "the auth directory is a symlink, belongs to another user or is writable by others"
            }
        }
    }
}

/// `Ok(None)`: no list (feature off). `Ok(Some(text))`: the list, checked. `Err`: it exists but
/// cannot be trusted (callers fail closed).
#[cfg(unix)]
pub(crate) fn read_trusted_keys(home: &Path) -> Result<Option<String>, KeyListProblem> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let dir = home.join("auth");
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("trusted-keys"))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(KeyListProblem::Symlink),
        Err(_) => return Err(KeyListProblem::Unreadable),
    };
    let owner = std::fs::metadata(home)
        .map_err(|_| KeyListProblem::Unreadable)?
        .uid();
    let dir_meta = std::fs::symlink_metadata(&dir).map_err(|_| KeyListProblem::DirectoryUnsafe)?;
    if !dir_meta.is_dir() || dir_meta.uid() != owner || dir_meta.permissions().mode() & 0o022 != 0 {
        return Err(KeyListProblem::DirectoryUnsafe);
    }
    let meta = file.metadata().map_err(|_| KeyListProblem::Unreadable)?;
    if !meta.is_file() {
        return Err(KeyListProblem::NotRegular);
    }
    if meta.uid() != owner {
        return Err(KeyListProblem::WrongOwner);
    }
    if meta.permissions().mode() & 0o022 != 0 {
        return Err(KeyListProblem::Writable);
    }
    if meta.len() > MAX_LIST_BYTES {
        return Err(KeyListProblem::TooLarge);
    }
    let mut text = String::new();
    file.take(MAX_LIST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| KeyListProblem::Unreadable)?;
    if text.len() as u64 > MAX_LIST_BYTES {
        return Err(KeyListProblem::TooLarge);
    }
    Ok(Some(text))
}

#[cfg(not(unix))]
pub(crate) fn read_trusted_keys(home: &Path) -> Result<Option<String>, KeyListProblem> {
    match std::fs::read_to_string(home.join("auth").join("trusted-keys")) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(KeyListProblem::Unreadable),
    }
}
