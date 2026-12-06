//! The identity files under `<runtime home>/auth/`: the layout, the safe-directory checks, the
//! advisory lock, the key list (`trusted-keys`), the per-agent kid sidecar and signing key backups.
//! Every function refuses a symlinked or loosely-permissioned location with a fixed message; no
//! message ever carries a path component supplied by an attacker or any key material.
use super::keys::{read_signing_key, wipe};
use crate::hub::auth::read_trusted_keys;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LOCK_WAIT: Duration = Duration::from_secs(2);
const LOCK_POLL: Duration = Duration::from_millis(25);
pub(crate) const MAX_KEYS: usize = 2;
const KEEP_BACKUPS: usize = 5;

pub(crate) struct Layout {
    pub(crate) home: PathBuf,
    pub(crate) auth: PathBuf,
    pub(crate) signing: PathBuf,
    pub(crate) list: PathBuf,
}

/// One line of `trusted-keys`: the key id and the public key (hex).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    pub(crate) label: String,
    pub(crate) public_hex: String,
}

impl Layout {
    pub(crate) fn new(home: &Path) -> Layout {
        let auth = home.join("auth");
        Layout {
            home: home.to_path_buf(),
            signing: auth.join("signing"),
            list: auth.join("trusted-keys"),
            auth,
        }
    }

    pub(crate) fn key(&self, agent: &str) -> PathBuf {
        self.signing.join(format!("{agent}.key"))
    }

    fn kid_file(&self, agent: &str) -> PathBuf {
        self.signing.join(format!("{agent}.kid"))
    }
}

/// `~` for the user's home in a path shown to the user.
pub(crate) fn tilde(path: &Path) -> String {
    let shown = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && shown.starts_with(&home) => {
            format!("~{}", &shown[home.len()..])
        }
        _ => shown,
    }
}

#[cfg(unix)]
fn my_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// A real directory (never a link) owned by this user with none of the `forbidden` permission bits.
/// `Ok(false)` = it does not exist.
#[cfg(unix)]
fn check_dir(path: &Path, forbidden: u32, what: &str) -> Result<bool, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(format!("cannot inspect the {what} folder")),
    };
    if !meta.is_dir() {
        return Err(format!(
            "the {what} folder is a symlink or not a folder: refusing"
        ));
    }
    if meta.uid() != my_uid() {
        return Err(format!(
            "the {what} folder belongs to another user: refusing"
        ));
    }
    if meta.permissions().mode() & forbidden != 0 {
        if what == "runtime home" {
            return Err(
                "runtime home is not private (it is writable by everyone): refusing".into(),
            );
        }
        return Err(format!(
            "the {what} folder is accessible to others: refusing (chmod it to 0700)"
        ));
    }
    Ok(true)
}

#[cfg(not(unix))]
fn check_dir(_path: &Path, _forbidden: u32, _what: &str) -> Result<bool, String> {
    Err("identity keys are not supported on this platform".into())
}

/// Check the existing folders; with `create`, make the missing ones private (0700) from the start.
pub(crate) fn ensure_dirs(l: &Layout, create: bool) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    let make = |path: &Path, recursive: bool| {
        std::fs::DirBuilder::new()
            .recursive(recursive)
            .mode(0o700)
            .create(path)
            .or_else(|e| match e.kind() {
                // Another command made it first: the checks below judge what is there.
                std::io::ErrorKind::AlreadyExists => Ok(()),
                _ => Err(e),
            })
            .map_err(|_| "cannot create the identity folders".to_string())
    };
    if !check_dir(&l.home, 0o002, "runtime home")? {
        if !create {
            return Ok(());
        }
        make(&l.home, true)?;
    }
    for (dir, forbidden, what) in [(&l.auth, 0o022, "auth"), (&l.signing, 0o077, "signing key")] {
        if !check_dir(dir, forbidden, what)? && create {
            make(dir, false)?;
        }
    }
    Ok(())
}

/// Held while alive; the lock is released when the file closes.
pub(crate) struct LockGuard(File);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Exclusive advisory lock on `auth/.lock`: all identity writers take it; two commands at once
/// serialize, a stuck holder makes the second give up after two seconds.
pub(crate) fn lock(l: &Layout) -> Result<LockGuard, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(l.auth.join(".lock"))
        .map_err(|_| "cannot open the identity lock file".to_string())?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(LockGuard(file)),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                std::thread::sleep(LOCK_POLL)
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("identity files are busy, try again".into());
            }
            Err(std::fs::TryLockError::Error(_)) => {
                return Err("cannot lock the identity files".into());
            }
        }
    }
}

/// The current key list: `None` when identity is off, the checked entries otherwise.
pub(crate) fn read_list(home: &Path) -> Result<Option<Vec<Entry>>, String> {
    let text = match read_trusted_keys(home) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(problem) => return Err(problem.label().to_string()),
    };
    let mut entries = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut fields = line.split_whitespace();
        let (Some(label), Some(public_hex), None) = (fields.next(), fields.next(), fields.next())
        else {
            return Err("the key list is malformed".into());
        };
        entries.push(Entry {
            label: label.into(),
            public_hex: public_hex.into(),
        });
    }
    if entries.len() > MAX_KEYS {
        return Err("the key list holds more than 2 keys".into());
    }
    Ok(Some(entries))
}

/// Replace the key list atomically (temp file, sync, rename), private from creation.
pub(crate) fn write_list(l: &Layout, entries: &[Entry]) -> Result<(), String> {
    let text: String = entries
        .iter()
        .map(|e| format!("{} {}\n", e.label, e.public_hex))
        .collect();
    crate::targets::atomic::write_atomic(&l.list, text.as_bytes(), 0o600, &|a, b| {
        std::fs::rename(a, b)
    })
    .map_err(|_| "cannot write the key list".to_string())
}

/// A small text file of ours, opened without following links; `None` for a link, a non-regular
/// file, another owner or anything unreadable.
fn read_small_private(path: &Path) -> Option<String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != my_uid() || meta.len() > 4096 {
        return None;
    }
    let mut text = String::new();
    file.take(4096).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The agent's key ids, newest first (at most the current and the previous one).
pub(crate) fn read_sidecar(l: &Layout, agent: &str) -> Vec<String> {
    let Some(text) = read_small_private(&l.kid_file(agent)) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|k| k.len() == 16 && k.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
        .take(2)
        .map(String::from)
        .collect()
}

pub(crate) fn write_sidecar(l: &Layout, agent: &str, kids: &[String]) -> Result<(), String> {
    let text: String = kids.iter().map(|k| format!("{k}\n")).collect();
    crate::targets::atomic::write_atomic(&l.kid_file(agent), text.as_bytes(), 0o600, &|a, b| {
        std::fs::rename(a, b)
    })
    .map_err(|_| "cannot write the key id file".to_string())
}

/// Every `<agent>.key` file with a valid name, sorted by name.
pub(crate) fn key_agents(l: &Layout) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(&l.signing) else {
        return Vec::new();
    };
    let mut agents: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".key").map(String::from))
        .filter(|a| super::keys::valid_agent_name(a))
        .collect();
    agents.sort();
    agents
}

/// Copy the agent's key file to `<agent>.key.bak-<UTC>[-n]` (mode 0600, never over a backup).
pub(crate) fn backup_key(l: &Layout, agent: &str) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut secret = Vec::new();
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(l.key(agent))
        .and_then(|f| f.take(4096).read_to_end(&mut secret))
        .map_err(|_| {
            "cannot read the old signing key for its backup (is it a symlink?)".to_string()
        })?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut result = Err("cannot create the signing key backup".to_string());
    for n in 0..1000 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let path = l.signing.join(format!("{agent}.key.bak-{stamp}{suffix}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
        {
            Ok(mut file) => {
                result = file
                    .write_all(&secret)
                    .and_then(|()| file.sync_all())
                    .map_err(|_| "cannot write the signing key backup".to_string());
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    wipe(&mut secret);
    result
}

/// Keep the newest `KEEP_BACKUPS` backups of the agent; only names that match the strict backup
/// pattern are ever removed.
pub(crate) fn prune_backups(l: &Layout, agent: &str) {
    let prefix = format!("{agent}.key.bak-");
    let Ok(entries) = std::fs::read_dir(&l.signing) else {
        return;
    };
    let mut backups: Vec<(String, u32, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let rest = name.strip_prefix(&prefix)?;
            let (stamp, counter) = match rest.split_once('-') {
                Some((stamp, n)) => (stamp, n.parse::<u32>().ok()?),
                None => (rest, 0),
            };
            let well_formed = stamp.len() == 16
                && stamp.ends_with('Z')
                && stamp[..8].chars().all(|c| c.is_ascii_digit())
                && stamp[9..15].chars().all(|c| c.is_ascii_digit())
                && stamp.as_bytes()[8] == b'T';
            well_formed.then(|| (stamp.to_string(), counter, e.path()))
        })
        .collect();
    backups.sort();
    let excess = backups.len().saturating_sub(KEEP_BACKUPS);
    for (_, _, path) in backups.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

/// The public key and id of an existing key file, or the fixed problem text.
pub(crate) fn derived(l: &Layout, agent: &str) -> Result<Option<Entry>, String> {
    let path = l.key(agent);
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(None);
    }
    let seed = read_signing_key(&path, &l.home).map_err(|p| p.label().to_string())?;
    let public = super::keys::public_key(&seed);
    Ok(Some(Entry {
        label: super::keys::kid(&public),
        public_hex: super::keys::hex(&public),
    }))
}

/// `trusted-keys.disabled-<UTC>[-n]` next to the list.
pub(crate) fn disabled_name(l: &Layout) -> PathBuf {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    for n in 0..1000 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let path = l
            .auth
            .join(format!("trusted-keys.disabled-{stamp}{suffix}"));
        if std::fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
    l.auth.join(format!("trusted-keys.disabled-{stamp}-x"))
}

/// Remove `<agent>.key.new` files an interrupted reissue left behind: owner-only regular files with
/// a valid agent name that are older than ten minutes (a recent one may belong to a running
/// command, which holds the lock we hold now, so this is only a safety margin).
pub(crate) fn clean_stale_staged(l: &Layout) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    const STALE_AFTER: Duration = Duration::from_secs(10 * 60);
    let Ok(entries) = std::fs::read_dir(&l.signing) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(agent) = name.strip_suffix(".key.new") else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        let ours =
            meta.is_file() && meta.uid() == my_uid() && meta.permissions().mode() & 0o077 == 0;
        if super::keys::valid_agent_name(agent) && ours && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
