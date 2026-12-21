//! Project identity shared by the hub and the dispatcher. Same project = same git root.
//! A folder outside git is its own project and only matches the exact same path.
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Long-lived hub process: a folder may become a repo later.
const TTL: Duration = Duration::from_secs(30);

/// Caller-supplied directories reach the cache: it is bounded (oldest entry evicted) and a path longer
/// than `MAX_PROBE_DIR_BYTES` is never probed.
const MAX_CACHE_ENTRIES: usize = 256;
const MAX_PROBE_DIR_BYTES: usize = 4096;

type GitCache = HashMap<String, (Option<String>, Instant)>;

static GIT_CACHE: LazyLock<Mutex<GitCache>> = LazyLock::new(Default::default);

pub fn git_root(dir: &str) -> Option<String> {
    if dir.is_empty() || dir.len() > MAX_PROBE_DIR_BYTES {
        // Caller-supplied and unbounded: an oversized path is never probed or cached (exact match only).
        return None;
    }
    let mut cache = GIT_CACHE.lock().unwrap();
    if let Some((root, at)) = cache.get(dir)
        && at.elapsed() < TTL
    {
        return root.clone();
    }
    // not a git repo or folder is gone -> None
    let root = Command::new("git")
        .args(["-C", dir, "rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(dir) {
        let oldest = cache
            .iter()
            .min_by_key(|(_, (_, at))| *at)
            .map(|(k, _)| k.clone());
        if let Some(oldest) = oldest {
            cache.remove(&oldest);
        }
    }
    cache.insert(dir.to_string(), (root.clone(), Instant::now()));
    root
}

#[cfg(test)]
fn cache_len() -> usize {
    GIT_CACHE.lock().unwrap().len()
}

pub fn clear_project_cache() {
    GIT_CACHE.lock().unwrap().clear();
}

pub fn same_project(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    match (git_root(a), git_root(b)) {
        (Some(ra), Some(rb)) => ra == rb, // outside git a folder is its own project: exact path only
        _ => false,
    }
}

/// Grouping root for display/logging: git toplevel, else the folder itself.
pub fn project_root(dir: &str) -> Option<String> {
    if dir.is_empty() {
        None
    } else {
        Some(git_root(dir).unwrap_or_else(|| dir.to_string()))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/hub/project_tests.rs"]
mod tests;
