//! What `init` last wrote (content hashes), the keep-or-replace rule for each file, and the markdown install.
//! Stale and edited-file detection lives here so other commands can reuse it.
use super::*;
/// FNV-1a 64: a small stable content hash (it only has to tell "unchanged" from "edited").
pub(crate) fn hash(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

pub(crate) const MANIFEST: &str = ".a2a-manifest.json";

/// What `init` last wrote, per file relative to the Claude dir (`path -> content hash`). A file whose
/// current hash is the recorded one was never edited by the user, so a newer release may replace it.
#[derive(Default)]
pub struct Manifest {
    pub(super) files: std::collections::BTreeMap<String, String>,
    /// The file exists but cannot be read or understood (truncated, not JSON, wrong shape): `files` is then empty,
    /// and callers that act on it should say so instead of treating every file as edited without a word.
    corrupt: bool,
}

impl Manifest {
    /// A missing manifest is an empty one. One that exists but cannot be read or understood is empty too, and
    /// `is_corrupt` says so.
    pub fn load(root: &Path) -> Manifest {
        let text = match std::fs::read_to_string(root.join(MANIFEST)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Manifest::default(),
            Err(_) => {
                return Manifest {
                    corrupt: true,
                    ..Manifest::default()
                };
            }
        };
        let files = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| serde_json::from_value(v.get("files")?.clone()).ok());
        Manifest {
            corrupt: files.is_none(),
            files: files.unwrap_or_default(),
        }
    }

    pub(crate) fn is_corrupt(&self) -> bool {
        self.corrupt
    }

    pub(crate) fn recorded(&self, rel: &str) -> Option<&str> {
        self.files.get(rel).map(String::as_str)
    }

    /// Every path the manifest has a hash for, relative to its folder.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// Drop what is recorded for `rel` (a file that was uninstalled).
    pub(crate) fn forget(&mut self, rel: &str) {
        self.files.remove(rel);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(crate) fn record(&mut self, rel: &str, hash: String) {
        self.files.insert(rel.to_string(), hash);
    }

    /// Whether `save` could write the manifest of `root`: refused when it is a symlink or not a regular file.
    pub fn check_writable(root: &Path) -> Result<(), String> {
        match std::fs::symlink_metadata(root.join(MANIFEST)) {
            Ok(meta) if meta.file_type().is_symlink() => Err(format!(
                "{MANIFEST} is a symlink; nothing is written through it"
            )),
            Ok(meta) if !meta.is_file() => Err(format!("{MANIFEST} is not a regular file")),
            _ => Ok(()),
        }
    }

    /// Write the manifest atomically (temp file, sync, rename; mode 0644), never through a symlink.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        Self::check_writable(root)?;
        let text = serde_json::to_string_pretty(&json!({ "files": self.files }))
            .map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root)
            .map_err(|e| format!("cannot create {}: {e}", root.display()))?;
        crate::targets::atomic::write_atomic(
            &root.join(MANIFEST),
            (text + "\n").as_bytes(),
            0o644,
            &|from, to| std::fs::rename(from, to),
        )
        .map_err(|e| format!("cannot write {MANIFEST}: {e}"))
    }
}

/// What happened to the files of one install step.
#[derive(Default, Debug, PartialEq)]
pub struct Synced {
    pub written: usize,
    pub current: usize,
    /// Edited by the user (or unknown) and different from the new content: left alone.
    pub kept: Vec<String>,
    /// `path (backup: name)` of every differing file that was overwritten.
    pub replaced: Vec<String>,
}

impl Synced {
    fn add(&mut self, other: Synced) {
        self.written += other.written;
        self.current += other.current;
        self.kept.extend(other.kept);
        self.replaced.extend(other.replaced);
    }
}

/// Write `contents` to `root/rel` when the file is missing, already equal, still as we wrote it, or
/// `force`d; otherwise keep it. A differing file is copied to `<file>.bak-<UTC>` before it is overwritten.
pub(super) fn sync_file(
    root: &Path,
    rel: &str,
    contents: &[u8],
    manifest: &mut Manifest,
    force: bool,
) -> Result<Synced, String> {
    let target = root.join(rel);
    let new = hash(contents);
    let mut out = Synced::default();
    // Only "not there" means absent: a file that cannot be read is the user's, so it is kept, never replaced.
    let existing = match std::fs::read(&target) {
        Ok(bytes) => Some(hash(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            out.kept.push(rel.to_string());
            return Ok(out);
        }
    };
    if existing.as_deref() == Some(new.as_str()) {
        manifest.files.insert(rel.to_string(), new);
        out.current = 1;
        return Ok(out);
    }
    let known = manifest.files.get(rel);
    let ours = existing.is_none() || known == existing.as_ref();
    // installed before the manifest existed: replace it, keeping the old copy next to it
    let legacy = !ours && known.is_none();
    if !ours && !legacy && !force {
        out.kept.push(rel.to_string());
        return Ok(out);
    }
    if existing.is_some() {
        let backup = crate::targets::atomic::backup(&target)?;
        let name = backup.file_name().unwrap_or_default().to_string_lossy();
        out.replaced.push(format!("{rel} (backup: {name})"));
    }
    install(&target, contents, true)?;
    manifest.files.insert(rel.to_string(), new);
    out.written = 1;
    Ok(out)
}

pub(super) fn sync_all(
    root: &Path,
    items: Vec<(String, Vec<u8>)>,
    manifest: &mut Manifest,
    force: bool,
) -> Result<Synced, String> {
    let mut total = Synced::default();
    for (rel, contents) in items {
        total.add(sync_file(root, &rel, &contents, manifest, force)?);
    }
    Ok(total)
}

/// The Claude Code agent file the current release would install for `name`, `None` for an agent it does not ship.
pub(crate) fn current_agent_file(name: &str) -> Option<String> {
    let template = AGENTS.get_file(format!("{name}.md"))?.contents_utf8()?;
    let deep = crate::models::deep_effective();
    let tier = crate::models::effective_tier(name, &deep).map(crate::models::claude_alias);
    convert::agent(name, template, tier).ok()
}

/// The agent file to install when it is not simply `release`: the installed file's model stays. The deep list is a
/// saved choice and wins, and an `opus` we wrote for an agent that has since left that list goes back to the release.
pub(crate) fn keeping_model(
    root: &Path,
    name: &str,
    release: &str,
    manifest: &Manifest,
    deep: &crate::models::DeepList,
) -> Option<String> {
    let rel = format!("agents/{name}.md");
    let installed = std::fs::read_to_string(root.join(&rel)).ok()?;
    let ours = manifest.recorded(&rel) == Some(hash(installed.as_bytes()).as_str());
    if deep.contains(name) || (ours && installed.contains("\nmodel: opus\n")) {
        return None;
    }
    Some(crate::models::keep_model(release, &installed)).filter(|text| text != release)
}

/// Convert and write every embedded agent and command.
pub(super) fn install_markdown(
    root: &Path,
    manifest: &mut Manifest,
    force: bool,
) -> Result<Synced, String> {
    let mut items: Vec<(String, Vec<u8>)> = Vec::new();
    let deep = crate::models::deep_effective();
    let mut releases = Vec::new();
    for file in AGENTS.files() {
        let name = file
            .path()
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("agent file without a name")?;
        let text = file
            .contents_utf8()
            .ok_or_else(|| format!("{name}: not UTF-8"))?;
        let tier = crate::models::effective_tier(name, &deep).map(crate::models::claude_alias);
        let release = convert::agent(name, text, tier).map_err(|e| format!("{name}: {e}"))?;
        let rel = format!("agents/{name}.md");
        match keeping_model(root, name, &release, manifest, &deep) {
            Some(kept) => {
                releases.push((rel.clone(), hash(release.as_bytes())));
                items.push((rel, kept.into_bytes()));
            }
            None => items.push((rel, release.into_bytes())),
        }
    }
    for file in COMMANDS.files() {
        let name = file
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("command file without a name")?;
        let text = file
            .contents_utf8()
            .ok_or_else(|| format!("{name}: not UTF-8"))?;
        items.push((
            format!("commands/{name}"),
            convert::command(text)
                .map_err(|e| format!("{name}: {e}"))?
                .into_bytes(),
        ));
    }
    let synced = sync_all(root, items, manifest, force)?;
    // recorded as the release, so a chosen model reads as the user's edit and is kept on the next run too
    for (rel, release) in releases {
        manifest.record(&rel, release);
    }
    Ok(synced)
}
