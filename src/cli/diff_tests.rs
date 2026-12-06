use super::diff::{Act, converted_item};
use super::diff_config;
use super::diff_text::{clean, key_changes};
use crate::targets::claude::Manifest;
use serde_json::json;

#[test]
fn control_characters_are_made_visible_and_long_keys_are_cut() {
    assert_eq!(
        clean("a\u{1b}[31mb\u{7}c\nd\te"),
        "a\\x1b[31mb\\x07c\\x0ad\te"
    );
    let long = "k".repeat(200);
    let cut = clean(&long);
    assert!(cut.chars().count() <= 83 && cut.ends_with("..."), "{cut}");
}

#[test]
fn keys_with_escapes_newlines_and_token_names_are_cleaned_or_redacted() {
    let before = json!({ "mcp": { "servers": {} } });
    let after = json!({ "mcp": { "servers": {
        "\u{1b}[31mevil": {}, "line\nbreak": {},
        "sk-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA": {},
        "ghp_0123456789abcdefghijklmnopqrstuvwxyz": {},
        "eyJhbGciOiJIUzI1NiJ9": {}, "a.b": {}
    } } });
    let out = key_changes(&before, &after).join("\n");
    assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
    assert!(out.contains("mcp.servers.\\x1b[31mevil (added)"), "{out}");
    assert!(out.contains("mcp.servers.line\\x0abreak (added)"), "{out}");
    assert!(
        !out.contains("sk-AAAA") && !out.contains("ghp_") && !out.contains("eyJ"),
        "{out}"
    );
    assert_eq!(out.matches("(redacted key)").count(), 3, "{out}");
    assert!(
        out.contains("mcp.servers.a.b (added)"),
        "a dotted key stays one segment: {out}"
    );
}

#[test]
fn a_dotted_key_deep_in_the_tree_is_one_path_segment() {
    let out = key_changes(
        &json!({ "mcpServers": {} }),
        &json!({ "mcpServers": { "x.y.z": { "env": {} } } }),
    );
    assert_eq!(out, ["mcpServers.x.y.z (added)"]);
}

#[test]
fn only_a_shipped_agent_name_is_shown_for_default_agent() {
    let out = key_changes(
        &json!({ "default_agent": "mine" }),
        &json!({ "default_agent": "orchestrator" }),
    );
    assert_eq!(out, ["default_agent: (other) -> orchestrator"]);
    let out = key_changes(
        &json!({ "default_agent": "build" }),
        &json!({ "default_agent": "orchestrator" }),
    );
    assert_eq!(out, ["default_agent: build -> orchestrator"]);
}

#[test]
fn a_conversion_error_and_a_read_error_become_refusals() {
    let dir = std::env::temp_dir().join(format!("a2a-diff-unit-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let manifest = Manifest::default();
    let item = converted_item(&dir, "agents/x.md", Err("boom".into()), &manifest, false);
    assert!(matches!(item.act, Act::Refuse(_)));
    std::fs::create_dir_all(dir.join("agents/y.md")).unwrap();
    let item = converted_item(&dir, "agents/y.md", Ok("text".into()), &manifest, false);
    assert!(
        matches!(item.act, Act::Refuse(_)),
        "a folder where a file belongs cannot be read"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_symlink_reason_names_only_its_class() {
    let dir = std::env::temp_dir().join(format!("a2a-diff-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("inside")).unwrap();
    std::fs::write(dir.join("inside/real"), "x").unwrap();
    std::fs::write(dir.join("outside-secret-name"), "x").unwrap();
    std::os::unix::fs::symlink(dir.join("outside-secret-name"), dir.join("inside/out")).unwrap();
    std::os::unix::fs::symlink(dir.join("inside/real"), dir.join("inside/in")).unwrap();
    let out = diff_config::symlink_reason(&dir.join("inside/out"), &dir.join("inside")).unwrap();
    assert!(
        out.contains("outside the config folder") && !out.contains("secret-name"),
        "{out}"
    );
    let inn = diff_config::symlink_reason(&dir.join("inside/in"), &dir.join("inside")).unwrap();
    assert!(inn.contains("inside the config folder"), "{inn}");
    assert!(diff_config::symlink_reason(&dir.join("inside/real"), &dir.join("inside")).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
