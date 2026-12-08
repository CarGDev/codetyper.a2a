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
mod tests {
    use super::*;

    fn temp_root(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("a2a-plugin-reg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn absent_plugins_key_gets_the_entry() {
        let mut cfg = json!({ "mcp": { "servers": {} } });
        assert_eq!(
            merge_plugin_entry(&mut cfg, "/p/agent-capabilities"),
            Ok(true)
        );
        assert_eq!(cfg["plugins"], json!(["/p/agent-capabilities"]));
        assert_eq!(cfg["mcp"], json!({ "servers": {} }));
    }

    #[test]
    fn an_existing_string_or_package_entry_is_not_duplicated() {
        for listed in [
            json!(["/p/agent-capabilities"]),
            json!([{ "package": "/p/agent-capabilities" }]),
        ] {
            let mut cfg = json!({ "plugins": listed.clone() });
            assert_eq!(
                merge_plugin_entry(&mut cfg, "/p/agent-capabilities"),
                Ok(false)
            );
            assert_eq!(cfg["plugins"], listed);
        }
    }

    #[test]
    fn a_non_array_plugins_value_is_an_error() {
        let mut cfg = json!({ "plugins": "/p/agent-capabilities" });
        assert!(merge_plugin_entry(&mut cfg, "/p/agent-capabilities").is_err());
        assert_eq!(cfg["plugins"], json!("/p/agent-capabilities"));
    }

    #[test]
    fn a_non_object_config_is_an_error() {
        let mut cfg = json!(["not", "an", "object"]);
        assert!(merge_plugin_entry(&mut cfg, "/p").is_err());
    }

    #[test]
    fn absent_config_file_is_created_with_schema_and_plugins() {
        let root = temp_root("create");
        let plugin = Path::new("/p/agent-capabilities");
        let note = register_plugin(&root, plugin).unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(written["$schema"], SCHEMA_URL);
        assert_eq!(written["plugins"], json!(["/p/agent-capabilities"]));
        assert!(note.starts_with("plugin registered"));
        assert!(!root.join("opencode.jsonc.bak-a2a").exists());
    }

    #[test]
    fn existing_file_is_backed_up_once_and_not_rewritten_on_a_second_run() {
        let root = temp_root("backup");
        let original = "{\n  \"mcp\": {\"servers\": {}}\n}\n";
        std::fs::write(root.join(CONFIG_FILE), original).unwrap();
        let plugin = Path::new("/p/agent-capabilities");

        register_plugin(&root, plugin).unwrap();
        let backup = std::fs::read_to_string(root.join("opencode.jsonc.bak-a2a")).unwrap();
        assert_eq!(backup, original);

        let second = register_plugin(&root, plugin).unwrap();
        assert!(second.starts_with("plugin already registered"));
        let backup_after = std::fs::read_to_string(root.join("opencode.jsonc.bak-a2a")).unwrap();
        assert_eq!(backup_after, original);
    }

    #[test]
    fn a_failed_write_leaves_the_original_config_intact() {
        let root = temp_root("interrupted");
        let original = "{\n  \"mcp\": {\"servers\": {\"keep\": {}}}\n}\n";
        std::fs::write(root.join(CONFIG_FILE), original).unwrap();
        std::fs::create_dir(temp_path_for(&root.join(CONFIG_FILE))).unwrap();

        let result = register_plugin(&root, Path::new("/p/agent-capabilities"));

        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap(),
            original
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_is_rewritten_at_its_target_and_the_link_survives() {
        let root = temp_root("symlink");
        let real_dir = root.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real = real_dir.join(CONFIG_FILE);
        std::fs::write(&real, "{\"mcp\":{}}\n").unwrap();
        let link = root.join(CONFIG_FILE);
        std::os::unix::fs::symlink(&real, &link).unwrap();

        register_plugin(&root, Path::new("/p/agent-capabilities")).unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let written = std::fs::read_to_string(&real).unwrap();
        assert!(written.contains("/p/agent-capabilities"));
    }

    #[cfg(unix)]
    #[test]
    fn a_rewrite_keeps_the_original_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("permissions");
        let path = root.join(CONFIG_FILE);
        std::fs::write(&path, "{\"mcp\":{}}\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        register_plugin(&root, Path::new("/p/agent-capabilities")).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_successful_write_leaves_no_temp_file_behind() {
        let root = temp_root("no-temp");
        register_plugin(&root, Path::new("/p/agent-capabilities")).unwrap();
        assert!(!temp_path_for(&root.join(CONFIG_FILE)).exists());
    }

    #[test]
    fn a_file_with_comments_is_left_untouched_with_a_snippet() {
        let root = temp_root("comments");
        let original = "{\n  // keep me\n  \"mcp\": {}\n}\n";
        std::fs::write(root.join(CONFIG_FILE), original).unwrap();
        let note = register_plugin(&root, Path::new("/p/agent-capabilities")).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap(),
            original
        );
        assert!(!root.join("opencode.jsonc.bak-a2a").exists());
        assert!(note.contains("/p/agent-capabilities"));
        assert!(note.contains("left untouched"));
    }
}
