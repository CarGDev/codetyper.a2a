//! The backups `init --policy-migrate` and `--policy-rollback` make next to the policy: `model-policy.json.bak-<stamp>`
//! with an optional `-<n>` when several fall in the same second. Only names of exactly that shape count; anything else
//! is left alone, never chosen and never deleted.
use std::path::{Path, PathBuf};

pub(super) const BACKUP_MARK: &str = "model-policy.json.bak-";
/// At most this many backups are kept; the oldest go first.
pub(super) const MAX_BACKUPS: usize = 20;
/// `YYYYMMDDTHHMMSSZ`
const STAMP_LEN: usize = 16;
/// A folder with more entries than this is not scanned further.
const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Backup {
    /// The UTC stamp, which sorts like time; then the same-second counter, as a number.
    stamp: String,
    counter: u64,
    pub(super) path: PathBuf,
}

fn stamp_shaped(stamp: &str) -> bool {
    stamp.len() == STAMP_LEN
        && stamp.char_indices().all(|(i, c)| match i {
            8 => c == 'T',
            15 => c == 'Z',
            _ => c.is_ascii_digit(),
        })
}

/// `(stamp, counter)` of a file name, `None` when it is not a backup name.
fn parse_name(name: &str) -> Option<(String, u64)> {
    let rest = name.strip_prefix(BACKUP_MARK)?;
    let (stamp, tail) = rest.split_at_checked(STAMP_LEN)?;
    if !stamp_shaped(stamp) {
        return None;
    }
    if tail.is_empty() {
        return Some((stamp.to_string(), 0));
    }
    let digits = tail.strip_prefix('-')?;
    let counter = digits
        .chars()
        .all(|c| c.is_ascii_digit())
        .then(|| digits.parse().ok())??;
    Some((stamp.to_string(), counter))
}

/// What a look into the policy folder found.
#[derive(Default)]
pub(super) struct Listing {
    /// Regular-file backups of the exact shape, oldest first.
    pub(super) backups: Vec<Backup>,
    /// Files carrying the backup prefix but not the exact shape.
    pub(super) ignored: usize,
    /// Symlinks and folders named like backups: never chosen, never deleted.
    pub(super) unusual: usize,
    /// The folder has more entries than `MAX_ENTRIES`: the listing is incomplete.
    pub(super) truncated: bool,
}

pub(super) const TOO_MANY: &str = "too many files in the policy folder, backups not pruned";

pub(super) fn list(policy: &Path) -> Listing {
    let mut found = Listing::default();
    let Some(dir) = policy.parent() else {
        return found;
    };
    let mut entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    for entry in entries.by_ref().take(MAX_ENTRIES) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(BACKUP_MARK) {
            continue;
        }
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            found.unusual += 1;
            continue;
        }
        match parse_name(&name) {
            Some((stamp, counter)) => found.backups.push(Backup {
                stamp,
                counter,
                path: entry.path(),
            }),
            None => found.ignored += 1,
        }
    }
    found.truncated = entries.next().is_some();
    found.backups.sort();
    found
}

/// Delete the oldest backups beyond `MAX_BACKUPS`, never `keep` (the one just made). Best effort. With an incomplete
/// listing nothing is deleted and the reason is returned.
pub(super) fn prune(policy: &Path, keep: &Path) -> Option<&'static str> {
    let all = list(policy);
    if all.truncated {
        return Some(TOO_MANY);
    }
    let excess = all.backups.len().saturating_sub(MAX_BACKUPS);
    for old in all.backups.iter().filter(|b| b.path != keep).take(excess) {
        let _ = std::fs::remove_file(&old.path);
    }
    None
}
