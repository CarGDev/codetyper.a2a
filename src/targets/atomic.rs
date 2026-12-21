//! Safe file writes shared by the installers: a temp file in the same folder, synced, renamed over the target, and the
//! folder synced too (best effort). Backups never overwrite an older backup. Callers have already checked the path for
//! symlinks; these helpers never follow one at the temp name (`create_new` refuses an existing file).
use std::io::Write;
use std::path::{Path, PathBuf};

/// The rename step, injectable so a test can make it fail.
pub(crate) type Rename<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

pub(crate) fn create_new(path: &Path, mode: u32) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
}

fn temp_name(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.a2a-tmp-{}", std::process::id()))
}

/// Make the rename itself durable. Ignored where a folder cannot be opened or synced.
fn sync_folder(path: &Path) {
    if let Some(dir) = path.parent()
        && let Ok(folder) = std::fs::File::open(dir)
    {
        let _ = folder.sync_all();
    }
}

/// Write `bytes` next to `path`, sync, then rename over it. The temp file is removed on any failure, and the old file
/// stays as it was.
pub(crate) fn write_atomic(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    rename: Rename,
) -> Result<(), String> {
    let tmp = temp_name(path);
    // `create_new` fails on a file that is already there, which is then not ours and is never removed
    let mut file =
        create_new(&tmp, mode).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| rename(&tmp, path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    sync_folder(path);
    Ok(())
}

/// `<name>.bak-<UTC>` next to `path`.
pub(crate) fn backup(path: &Path) -> Result<PathBuf, String> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    backup_stamped(path, &stamp)
}

/// `<name>.bak-<stamp>`; an existing backup is never overwritten (a counter is added instead).
pub(crate) fn backup_stamped(path: &Path, stamp: &str) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    for n in 0..100 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let target = path.with_file_name(format!("{name}.bak-{stamp}{suffix}"));
        match create_new(&target, 0o600) {
            Ok(mut f) => {
                f.write_all(&bytes).map_err(|e| e.to_string())?;
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot back up {}: {e}", path.display())),
        }
    }
    Err(format!("too many backups of {}", path.display()))
}

#[cfg(test)]
#[path = "../../tests/unit/targets/atomic_tests.rs"]
mod tests;
