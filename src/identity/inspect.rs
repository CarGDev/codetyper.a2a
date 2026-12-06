//! Read-only look at the identity files of one runtime home.
use crate::hub::auth::{TrustedKeys, read_trusted_keys};
use std::path::Path;

/// A signing key file, described from its metadata only (`lstat`): its contents are never opened.
/// (`trusted-keys`, the public list, is opened, through the checked reader.)
pub(crate) struct KeyFile {
    pub(crate) name: String,
    pub(crate) mode: u32,
    pub(crate) problem: Option<&'static str>,
}

pub(crate) struct Inspection {
    /// A `trusted-keys` list exists (the identity feature is on for the primary agent).
    pub(crate) enabled: bool,
    /// Why the list cannot be trusted, as fixed text.
    pub(crate) problem: Option<&'static str>,
    /// The key ids (the labels in the list), never the keys.
    pub(crate) kids: Vec<String>,
    pub(crate) key_files: Vec<KeyFile>,
}

const MALFORMED: &str = "the key list is malformed (more than 2 keys, a duplicate id or a bad key)";

pub(crate) fn inspect(home: &Path) -> Inspection {
    let mut out = Inspection {
        enabled: false,
        problem: None,
        kids: Vec::new(),
        key_files: Vec::new(),
    };
    match read_trusted_keys(home) {
        Ok(None) => return out,
        Ok(Some(text)) => {
            out.enabled = true;
            if TrustedKeys::parse(&text, "").is_err() {
                out.problem = Some(MALFORMED);
            } else {
                out.kids = kids(&text);
            }
        }
        Err(problem) => {
            out.enabled = true;
            out.problem = Some(problem.label());
        }
    }
    out.key_files = key_files(home);
    out
}

/// The first field of each list line: an id, not key material.
fn kids(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .map(String::from)
        .collect()
}

fn printable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[cfg(unix)]
fn key_files(home: &Path) -> Vec<KeyFile> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = home.join("auth").join("signing");
    let owner = std::fs::metadata(home).map(|m| m.uid()).ok();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<KeyFile> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let shown = if printable(&name) {
                name
            } else {
                "<odd name>".to_string()
            };
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            let mode = meta.permissions().mode() & 0o777;
            let problem = if meta.file_type().is_symlink() {
                Some("symlink")
            } else if !meta.is_file() {
                Some("not a regular file")
            } else if Some(meta.uid()) != owner {
                Some("wrong owner")
            } else if mode & 0o077 != 0 {
                Some("mode too open (must be 0600)")
            } else {
                None
            };
            Some(KeyFile {
                name: shown,
                mode,
                problem,
            })
        })
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}

#[cfg(not(unix))]
fn key_files(_home: &Path) -> Vec<KeyFile> {
    Vec::new()
}
