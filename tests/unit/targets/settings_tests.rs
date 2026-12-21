use super::*;
use serde_json::json;
use std::path::Path;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-settings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn read(p: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn installs_the_status_line_and_both_hooks_once() {
    let dir = tmp("fresh");
    let file = dir.join("settings.json");
    let notes = install(&file, Path::new("/x/my bin/codetypera2a")).unwrap();
    assert!(
        notes.len() == 1 && notes[0].contains("status line"),
        "{notes:?}"
    );
    let cfg = read(&file);
    let cmd = "'/x/my bin/codetypera2a' oc statusline";
    assert_eq!(
        cfg["statusLine"],
        json!({ "type": "command", "command": cmd, "refreshInterval": 5 })
    );
    assert_eq!(
        cfg["hooks"]["SubagentStart"][0]["hooks"][0],
        json!({ "type": "command", "command": format!("{cmd} --hook start") })
    );
    assert_eq!(
        cfg["hooks"]["SubagentStop"][0]["hooks"][0]["command"],
        format!("{cmd} --hook stop")
    );
    assert!(
        !dir.join("settings.json.bak-a2a").exists(),
        "nothing to back up on a new file"
    );
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(
        install(&file, Path::new("/x/my bin/codetypera2a"))
            .unwrap()
            .is_empty(),
        "second run reports nothing"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before,
        "second run changes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_session_start_hook_runs_ensure_beside_the_users_own_and_only_once() {
    let dir = tmp("ensure");
    let file = dir.join("settings.json");
    std::fs::write(
        &file,
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo mine"}]}]}}"#,
    )
    .unwrap();
    install(&file, Path::new("/x/a")).unwrap();
    let groups = read(&file)["hooks"]["SessionStart"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["hooks"][0]["command"], "echo mine");
    assert_eq!(
        groups[1]["hooks"][0]["command"],
        "'/x/a' oc statusline --hook ensure"
    );
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(install(&file, Path::new("/x/a")).unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before,
        "second run is byte-identical"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_inbox_hook_is_added_beside_the_users_prompt_hook_and_only_once() {
    let dir = tmp("inbox");
    let file = dir.join("settings.json");
    std::fs::write(
        &file,
        r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"echo mine"}]}]}}"#,
    )
    .unwrap();
    install(&file, Path::new("/x/a")).unwrap();
    let cfg = read(&file);
    let groups = cfg["hooks"]["UserPromptSubmit"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["hooks"][0]["command"], "echo mine");
    assert_eq!(
        groups[1]["hooks"][0]["command"],
        "'/x/a' oc statusline --hook inbox"
    );
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(install(&file, Path::new("/x/a")).unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before,
        "second run is byte-identical"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeps_the_users_status_line_and_hooks_and_backs_up() {
    let dir = tmp("mine");
    let file = dir.join("settings.json");
    let mine = json!({
        "theme": "dark",
        "statusLine": { "type": "command", "command": "~/mine.sh" },
        "hooks": { "SubagentStart": [{ "hooks": [{ "type": "command", "command": "echo mine" }] }], "Stop": [] }
    });
    std::fs::write(&file, mine.to_string()).unwrap();
    let notes = install(&file, Path::new("/x/a")).unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("already has a status line")),
        "{notes:?}"
    );
    let cfg = read(&file);
    assert_eq!(cfg["theme"], "dark");
    assert_eq!(
        cfg["statusLine"]["command"], "~/mine.sh",
        "never overwritten"
    );
    assert_eq!(
        cfg["hooks"]["SubagentStart"][0]["hooks"][0]["command"], "echo mine",
        "user hook kept first"
    );
    assert_eq!(
        cfg["hooks"]["SubagentStart"].as_array().unwrap().len(),
        2,
        "ours is appended"
    );
    assert_eq!(cfg["hooks"]["SubagentStop"].as_array().unwrap().len(), 1);
    assert_eq!(
        read(&dir.join("settings.json.bak-a2a")),
        mine,
        "backup is the original"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_existing_a2a_status_line_is_recognised_even_from_another_path() {
    let dir = tmp("ours");
    let file = dir.join("settings.json");
    let live = std::env::current_exe().unwrap();
    let ours = format!("{} oc statusline", live.display());
    std::fs::write(
        &file,
        json!({ "statusLine": { "type": "command", "command": ours } }).to_string(),
    )
    .unwrap();
    install(&file, Path::new("/new/codetypera2a")).unwrap();
    assert_eq!(
        read(&file)["statusLine"]["command"],
        ours,
        "its binary still exists: left alone"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn our_entries_with_a_dead_binary_path_are_repaired_and_the_users_are_not() {
    let dir = tmp("repair");
    let file = dir.join("settings.json");
    let doc = json!({
        "statusLine": { "type": "command", "command": "'/gone/codetypera2a' oc statusline", "refreshInterval": 5 },
        "hooks": {
            "SessionStart": [{ "hooks": [{ "type": "command", "command": "/mine/hook.sh" }] }, { "hooks": [{ "type": "command", "command": "'/gone/codetypera2a' oc statusline --hook ensure" }] }],
            "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "/gone/oc statusline --hook inbox" }] }]
        }
    });
    std::fs::write(&file, doc.to_string()).unwrap();
    let notes = install(&file, Path::new("/new/bin/codetypera2a")).unwrap();
    assert!(notes[0].contains("added to"), "{notes:?}");
    let cfg = read(&file);
    assert_eq!(
        cfg["statusLine"]["command"],
        "'/new/bin/codetypera2a' oc statusline"
    );
    assert_eq!(
        cfg["hooks"]["SessionStart"][0]["hooks"][0]["command"],
        "/mine/hook.sh"
    );
    assert_eq!(
        cfg["hooks"]["SessionStart"][1]["hooks"][0]["command"],
        "'/new/bin/codetypera2a' oc statusline --hook ensure"
    );
    assert_eq!(
        cfg["hooks"]["SessionStart"].as_array().unwrap().len(),
        2,
        "repaired in place, not added"
    );
    assert_eq!(
        cfg["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        "'/new/bin/codetypera2a' oc statusline --hook inbox"
    );
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(
        install(&file, Path::new("/new/bin/codetypera2a"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before,
        "a second run changes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_orchestrator_becomes_the_main_agent_once() {
    let dir = tmp("agent");
    let file = dir.join("settings.json");
    std::fs::write(&file, r#"{"theme":"dark"}"#).unwrap();
    let notes = install_with(&file, Path::new("/x/a"), true).unwrap();
    assert!(notes[0].contains("added to"), "{notes:?}");
    assert_eq!(read(&file)["agent"], "orchestrator");
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(
        install_with(&file, Path::new("/x/a"), true)
            .unwrap()
            .is_empty(),
        "rerun reports nothing"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_main_agent_is_kept_with_a_note() {
    let dir = tmp("otheragent");
    let file = dir.join("settings.json");
    std::fs::write(&file, r#"{"agent":"mine"}"#).unwrap();
    let notes = install_with(&file, Path::new("/x/a"), true).unwrap();
    assert_eq!(read(&file)["agent"], "mine");
    assert!(
        notes
            .iter()
            .any(|n| n.contains("orchestrator is not the default")),
        "{notes:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_the_default_agent_flag_no_agent_key_is_written() {
    let dir = tmp("noagent");
    let file = dir.join("settings.json");
    install_with(&file, Path::new("/x/a"), false).unwrap();
    assert!(read(&file).get("agent").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_file_is_left_alone() {
    let dir = tmp("broken");
    let file = dir.join("settings.json");
    std::fs::write(&file, "{ nope").unwrap();
    assert!(
        install(&file, Path::new("/x/a"))
            .unwrap_err()
            .contains("left untouched")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ nope");
    let _ = std::fs::remove_dir_all(&dir);
}
