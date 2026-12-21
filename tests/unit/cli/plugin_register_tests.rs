use super::*;

fn temp_root(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-plugin-reg-{name}-{}", std::process::id()));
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
        serde_json::from_str(&std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap()).unwrap();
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
