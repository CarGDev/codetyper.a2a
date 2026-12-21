//! Is an installed file the release's, an older release's, or the user's own? One read-only answer for `init` and
//! `doctor`: it only reads, never writes.
use crate::targets::claude::{Manifest, hash};
use std::path::Path;

/// What an installed file is, compared with the release content and with what `init` last recorded for it.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FileState {
    /// Not on disk.
    Missing,
    /// On disk but it cannot be read (permissions, a folder, ...): never treat it as absent or replace it.
    Unreadable,
    /// Equal to the release content.
    Current,
    /// Still exactly what `init` wrote, but the release has moved on: a newer `init` may replace it.
    Stale,
    /// Differs from the release and is not what `init` wrote (edited by the user, or installed before the manifest).
    Edited,
}

/// Classify `root/rel` against the `release` bytes and the manifest. Reads one file; the manifest is never changed.
pub fn classify(root: &Path, rel: &str, release: &[u8], manifest: &Manifest) -> FileState {
    let bytes = match std::fs::read(root.join(rel)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FileState::Missing,
        Err(_) => return FileState::Unreadable,
    };
    let on_disk = hash(&bytes);
    if on_disk == hash(release) {
        return FileState::Current;
    }
    match manifest.recorded(rel) {
        Some(written) if written == on_disk => FileState::Stale,
        _ => FileState::Edited,
    }
}

#[cfg(test)]
#[path = "../tests/unit/stale_tests.rs"]
mod tests;
