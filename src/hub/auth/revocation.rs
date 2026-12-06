//! Live revocation lists (`auth/revoked-jti`, `auth/revoked-kid`).
//!
//! Each gated call re-checks the caller's jti and kid against the lists, so a revocation written
//! while the hub runs takes effect on the next call. A list is parsed only when its file changed:
//! the cache key is the opened descriptor's device, inode, size, mtime, ctime and a hash of the
//! first 4 KiB, never the mtime alone (ctime cannot be set by a writer, so an in-place rewrite
//! inside one mtime tick is still noticed). A missing file is an empty list; anything else wrong
//! with a file (unreadable, a symlink, not a regular file, another owner, group/world-writable,
//! over 64 KiB or 4096 entries) fails closed for credentials. A writer of these files can only
//! deny, so the mode check is on write bits, not on read bits.
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(super) const MAX_LIST_BYTES: u64 = 64 * 1024;
pub(super) const MAX_LIST_ENTRIES: usize = 4096;
const FINGERPRINT_BYTES: usize = 4096;

/// Entries of a list: trimmed lines, blank lines and `#` comments skipped. `None` when the list
/// has more than `MAX_LIST_ENTRIES` lines (duplicates count: the cap bounds the work).
pub(super) fn parse_list(text: &str) -> Option<HashSet<String>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if lines.len() > MAX_LIST_ENTRIES {
        return None;
    }
    Some(lines.into_iter().map(String::from).collect())
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Stamp {
    Missing,
    File {
        device: u64,
        inode: u64,
        size: u64,
        mtime: (i64, i64),
        ctime: (i64, i64),
        head_hash: u64,
    },
}

struct Cached {
    stamp: Option<Stamp>,
    ids: HashSet<String>,
}

struct List {
    path: PathBuf,
    cache: Mutex<Cached>,
}

impl List {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            cache: Mutex::new(Cached {
                stamp: None,
                ids: HashSet::new(),
            }),
        }
    }

    /// The current entries, re-parsed only when the file changed. `Err` means fail closed.
    fn ids(&self, owner_of: &Path) -> Result<HashSet<String>, ()> {
        let opened = open_checked(&self.path, owner_of)?;
        let mut cache = self.cache.lock().map_err(|_| ())?;
        let Some((file, head)) = opened else {
            *cache = Cached {
                stamp: Some(Stamp::Missing),
                ids: HashSet::new(),
            };
            return Ok(HashSet::new());
        };
        let stamp = stamp_of(&file, &head)?;
        if cache.stamp.as_ref() == Some(&stamp) {
            return Ok(cache.ids.clone());
        }
        let ids = parse_list(&read_all(file)?).ok_or(())?;
        *cache = Cached {
            stamp: Some(stamp),
            ids: ids.clone(),
        };
        Ok(ids)
    }
}

/// Open without following links and check the descriptor. `Ok(None)` is "no such file".
#[cfg(unix)]
fn open_checked(path: &Path, owner_of: &Path) -> Result<Option<(std::fs::File, Vec<u8>)>, ()> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    let owner = std::fs::metadata(owner_of).map_err(|_| ())?.uid();
    if !meta.is_file()
        || meta.uid() != owner
        || meta.permissions().mode() & 0o022 != 0
        || meta.len() > MAX_LIST_BYTES
    {
        return Err(());
    }
    let mut head = Vec::new();
    (&file)
        .take(FINGERPRINT_BYTES as u64)
        .read_to_end(&mut head)
        .map_err(|_| ())?;
    Ok(Some((file, head)))
}

#[cfg(not(unix))]
fn open_checked(_path: &Path, _owner_of: &Path) -> Result<Option<(std::fs::File, Vec<u8>)>, ()> {
    Err(())
}

#[cfg(unix)]
fn stamp_of(file: &std::fs::File, head: &[u8]) -> Result<Stamp, ()> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|_| ())?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    head.hash(&mut hasher);
    Ok(Stamp::File {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.len(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        ctime: (meta.ctime(), meta.ctime_nsec()),
        head_hash: hasher.finish(),
    })
}

#[cfg(not(unix))]
fn stamp_of(_file: &std::fs::File, _head: &[u8]) -> Result<Stamp, ()> {
    Err(())
}

fn read_all(mut file: std::fs::File) -> Result<String, ()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut text = String::new();
    file.seek(SeekFrom::Start(0)).map_err(|_| ())?;
    file.take(MAX_LIST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| ())?;
    if text.len() as u64 > MAX_LIST_BYTES {
        return Err(());
    }
    Ok(text)
}

struct Lists {
    home: PathBuf,
    jti: List,
    kid: List,
}

/// The revocation lists of one runtime home, shared by every gated call of a connection.
#[derive(Clone)]
pub struct LiveRevocations(Arc<Lists>);

impl LiveRevocations {
    pub(super) fn new(home: &Path) -> Self {
        let dir = home.join("auth");
        Self(Arc::new(Lists {
            home: home.to_path_buf(),
            jti: List::new(dir.join("revoked-jti")),
            kid: List::new(dir.join("revoked-kid")),
        }))
    }

    /// Both lists as they are now, or `Err` (fail closed) when either is unusable.
    pub(super) fn snapshot(&self) -> Result<(HashSet<String>, HashSet<String>), ()> {
        Ok((self.0.jti.ids(&self.0.home)?, self.0.kid.ids(&self.0.home)?))
    }

    /// Whether the credential's jti or kid is listed; `Err` fails closed.
    pub(super) fn revokes(&self, jti: &str, kid: &str) -> Result<bool, ()> {
        let (jtis, kids) = self.snapshot()?;
        Ok(jtis.contains(jti) || kids.contains(kid))
    }
}

impl std::fmt::Debug for LiveRevocations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveRevocations")
    }
}

impl PartialEq for LiveRevocations {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LiveRevocations {}
