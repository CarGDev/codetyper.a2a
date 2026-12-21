//! Adds the installed agent-capabilities plugin to the `plugins` array of `opencode.jsonc`.
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};

const CONFIG_FILE: &str = "opencode.jsonc";
const PLUGINS_KEY: &str = "plugins";
const BACKUP_SUFFIX: &str = ".bak-a2a";
const TEMP_SUFFIX: &str = ".a2a-tmp";
const SCHEMA_URL: &str = "https://opencode.ai/config.json";

/// Appends `entry` to `cfg["plugins"]` unless it is already listed (as a string or as `{"package": entry}`).
/// Returns whether the config changed. Other keys are left as they are.
pub(crate) fn merge_plugin_entry(cfg: &mut Value, entry: &str) -> Result<bool, String> {
    let object = cfg
        .as_object_mut()
        .ok_or("opencode config is not a JSON object")?;
    let plugins = object
        .entry(PLUGINS_KEY)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("`plugins` in opencode config is not an array")?;
    if plugins.iter().any(|item| names_entry(item, entry)) {
        return Ok(false);
    }
    plugins.push(Value::String(entry.to_string()));
    Ok(true)
}

fn names_entry(item: &Value, entry: &str) -> bool {
    match item {
        Value::String(value) => value == entry,
        Value::Object(map) => map.get("package").and_then(Value::as_str) == Some(entry),
        _ => false,
    }
}

/// Registers the plugin directory `plugin_dir` in `root/opencode.jsonc`. The original file is copied to
/// `opencode.jsonc.bak-a2a` before its first change. A file that is not strict JSON (comments, trailing
/// commas) is left untouched and the snippet to add is returned instead.
pub(crate) fn register_plugin(root: &Path, plugin_dir: &Path) -> Result<String, String> {
    let path = root.join(CONFIG_FILE);
    let entry = plugin_dir.display().to_string();
    let Some(mut cfg_value) = read_or_default(&path)? else {
        return Ok(format!(
            "{} has comments or trailing commas, left untouched; add this under {PLUGINS_KEY}: {entry}",
            path.display()
        ));
    };
    if !merge_plugin_entry(&mut cfg_value, &entry)? {
        return Ok(format!("plugin already registered in {}", path.display()));
    }
    write_with_backup(&path, &cfg_value)?;
    Ok(format!("plugin registered in {}", path.display()))
}

/// `Some(value)` for a strict-JSON file or a new file, `None` when the file exists but is not strict JSON.
fn read_or_default(path: &Path) -> Result<Option<Value>, String> {
    if !path.exists() {
        return Ok(Some(json!({ "$schema": SCHEMA_URL })));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(serde_json::from_str(&text).ok())
}

/// Copies the current file to `<name>.bak-a2a` unless a backup already exists: that backup keeps the
/// user's original bytes, which a later registration in the same `init` must not replace.
fn write_with_backup(path: &Path, cfg: &Value) -> Result<(), String> {
    let mut backup = path.as_os_str().to_owned();
    backup.push(BACKUP_SUFFIX);
    let backup_path = std::path::PathBuf::from(&backup);
    if path.exists() && !backup_path.exists() {
        std::fs::copy(path, &backup_path)
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
    }
    let out = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    write_atomically(path, &(out + "\n"))
}

/// Writes `contents` to a sibling temp file, flushes it, then renames it over the target. The rename is atomic on
/// the same filesystem, so a failed or interrupted write never leaves the target truncated. The target keeps the
/// permissions it had, and a symlink keeps pointing at its file because the rename replaces the real file.
fn write_atomically(path: &Path, contents: &str) -> Result<(), String> {
    let target = resolve_write_target(path)?;
    let original_permissions = std::fs::metadata(&target)
        .ok()
        .map(|meta| meta.permissions());
    let temp = temp_path_for(&target);
    let staged = write_and_sync(&temp, contents, original_permissions)
        .and_then(|()| std::fs::rename(&temp, &target));
    staged.map_err(|error| {
        // Best effort: the original file is still intact, so a leftover temp file is only clutter.
        let _ = std::fs::remove_file(&temp);
        format!("cannot write {}: {error}", path.display())
    })
}

/// The file a write lands in: a symlink is followed so the link itself is never replaced by a regular file.
fn resolve_write_target(path: &Path) -> Result<PathBuf, String> {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if !is_link {
        return Ok(path.to_path_buf());
    }
    std::fs::canonicalize(path).map_err(|e| format!("cannot resolve {}: {e}", path.display()))
}

fn write_and_sync(
    temp: &Path,
    contents: &str,
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    let mut file = std::fs::File::create(temp)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

/// Temp file next to `path` (same directory, so the rename stays on one filesystem), unique per process.
fn temp_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|file| file.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{name}.{}{TEMP_SUFFIX}", std::process::id()))
}

#[cfg(test)]
#[path = "../../tests/unit/cli/plugin_register_tests.rs"]
mod tests;
