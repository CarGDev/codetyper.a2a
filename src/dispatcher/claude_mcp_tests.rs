//! The per-agent MCP config: which servers, how the file is written, and that nothing secret is read or kept.
use super::*;
use serde_json::json;

fn tools(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| t.to_string()).collect()
}

fn known() -> Vec<(&'static str, Value)> {
    vec![
        (
            "codegraph",
            json!({"type":"stdio","command":"codegraph","args":["serve","--mcp"],"env":{}}),
        ),
        (
            "context7",
            json!({"type":"http","url":"https://mcp.context7.com/mcp"}),
        ),
        (
            "engram",
            json!({"type":"stdio","command":"engram","args":["mcp"],"env":{}}),
        ),
        (
            "playwright",
            json!({"type":"stdio","command":"npx","args":["-y","@playwright/mcp@latest"],"env":{}}),
        ),
    ]
}

fn a2a() -> Value {
    json!({"type":"stdio","command":"/bin/codetypera2a","args":["hub"],"env":{"A2A_RUNTIME":"claude"}})
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn names(config: &Value) -> Vec<String> {
    config["mcpServers"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn only_one_value_switches_strict_mode_off() {
    assert!(strict_enabled_from(None));
    assert!(strict_enabled_from(Some("1")));
    assert!(!strict_enabled_from(Some("0")));
    assert!(!strict_enabled_from(Some(" 0 ")));
}

#[test]
fn server_names_come_from_the_tool_entries() {
    let list = tools(&[
        "Read",
        "mcp__a2a__*",
        "mcp__engram__mem_save",
        "mcp__engram__*",
        "mcp__playwright__*",
        "Bash",
    ]);
    assert_eq!(server_names(&list), ["a2a", "engram", "playwright"]);
    assert!(server_names(&tools(&["Read", "mcp__", "mcp____x"])).is_empty());
}

#[test]
fn a_worker_gets_the_hub_and_its_companions_but_not_the_browser() {
    let list = tools(&[
        "Read",
        "Edit",
        "mcp__a2a__*",
        "mcp__codegraph__*",
        "mcp__engram__*",
        "mcp__context7__*",
    ]);
    let (config, unknown) = build_config(&list, &a2a(), &known());
    assert_eq!(names(&config), ["a2a", "codegraph", "context7", "engram"]);
    assert!(unknown.is_empty());
    assert_eq!(config["mcpServers"]["a2a"], a2a());
}

#[test]
fn a_browser_agent_also_gets_playwright() {
    let list = tools(&["Read", "mcp__a2a__*", "mcp__playwright__*"]);
    let (config, _) = build_config(&list, &a2a(), &known());
    assert_eq!(names(&config), ["a2a", "playwright"]);
}

#[test]
fn the_hub_is_there_even_when_the_tools_line_forgot_it() {
    let (config, _) = build_config(&tools(&["Read"]), &a2a(), &known());
    assert_eq!(names(&config), ["a2a"]);
}

#[test]
fn a_server_this_product_cannot_start_is_reported_not_invented() {
    let list = tools(&["mcp__a2a__*", "mcp__mystery__*", "mcp__engram__*"]);
    let (config, unknown) = build_config(&list, &a2a(), &known());
    assert_eq!(names(&config), ["a2a", "engram"]);
    assert_eq!(unknown, ["mystery"]);
}

fn backdate(path: &Path, secs: u64) {
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn only_files_of_the_same_agent_older_than_ten_minutes_are_removed() {
    let dir = scratch("older");
    let (one, _) = build_config(&tools(&["mcp__engram__*"]), &a2a(), &known());
    let (two, _) = build_config(&tools(&["mcp__playwright__*"]), &a2a(), &known());
    let mine = write_config(&dir, "build", &one).unwrap();
    let theirs = write_config(&dir, "mentor", &one).unwrap();
    backdate(&mine, 9 * 60);
    backdate(&theirs, 3600);
    write_config(&dir, "build", &two).unwrap();
    assert!(mine.exists(), "9 minutes: another wake may still read it");
    assert!(theirs.exists(), "another agent's file is never touched");
    backdate(&mine, 11 * 60);
    let (three, _) = build_config(&tools(&["mcp__context7__*"]), &a2a(), &known());
    write_config(&dir, "build", &three).unwrap();
    assert!(!mine.exists(), "11 minutes: removed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_file_is_private_idempotent_and_replaces_the_agents_older_file() {
    let dir = scratch("file");
    let (one, _) = build_config(&tools(&["mcp__engram__*"]), &a2a(), &known());
    let path = write_config(&dir, "build", &one).unwrap();
    assert_eq!(path.parent(), Some(dir.as_path()));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap(),
        one
    );
    assert_eq!(
        write_config(&dir, "build", &one).unwrap(),
        path,
        "same content, same file"
    );
    let (two, _) = build_config(&tools(&["mcp__playwright__*"]), &a2a(), &known());
    let changed = write_config(&dir, "build", &two).unwrap();
    assert_ne!(changed, path);
    assert!(
        path.exists(),
        "a file younger than 10 minutes may be in use by another wake and is kept"
    );
    backdate(&path, 11 * 60);
    let (three, _) = build_config(&tools(&["mcp__context7__*"]), &a2a(), &known());
    let newest = write_config(&dir, "build", &three).unwrap();
    assert!(!path.exists(), "the stale file of this agent is removed");
    assert!(changed.exists(), "still young: kept");
    let changed = newest;
    let other = write_config(&dir, "mentor", &one).unwrap();
    assert!(
        other.exists() && changed.exists(),
        "another agent's file is left alone"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_name_cannot_escape_the_folder() {
    let dir = scratch("escape");
    let (config, _) = build_config(&[], &a2a(), &known());
    let path = write_config(&dir, "../../etc/evil", &config).unwrap();
    assert_eq!(path.parent(), Some(dir.as_path()), "{}", path.display());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agents_whose_names_differ_only_in_odd_characters_keep_their_own_files() {
    let dir = scratch("stems");
    let (one, _) = build_config(&tools(&["mcp__engram__*"]), &a2a(), &known());
    let (two, _) = build_config(&tools(&["mcp__playwright__*"]), &a2a(), &known());
    let first = write_config(&dir, "a.b", &one).unwrap();
    let second = write_config(&dir, "a_b", &two).unwrap();
    assert_ne!(first, second);
    assert!(
        first.exists(),
        "writing a_b must not delete the current file of a.b"
    );
    let again = write_config(&dir, "a.b", &one).unwrap();
    assert_eq!(again, first);
    assert!(second.exists(), "nor the other way round");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_temporary_files_are_cleaned_up_and_fresh_ones_left_alone() {
    let dir = scratch("tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join("build-1.json.tmp111");
    let fresh = dir.join("build-2.json.tmp222");
    for f in [&old, &fresh] {
        std::fs::write(f, "{}").unwrap();
    }
    let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(two_hours_ago)
        .unwrap();
    let (config, _) = build_config(&[], &a2a(), &known());
    write_config(&dir, "build", &config).unwrap();
    assert!(!old.exists(), "older than an hour");
    assert!(fresh.exists(), "might belong to a write in progress");
    let _ = std::fs::remove_dir_all(&dir);
}
