use super::*;
use crate::targets::claude::{Manifest, hash};
use std::path::PathBuf;

const CURRENT: &str = "---\nname: build\ndescription: d\ntools: Agent(explore, plan), Read, Edit, mcp__a2a__*, mcp__engram__*\nmodel: sonnet\n---\nbody\n";
const STALE: &str =
    "---\nname: build\ndescription: d\ntools: Read, Edit\nmodel: sonnet\n---\nold body\n";

fn temp_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-perm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    dir
}

fn tools(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| t.to_string()).collect()
}

#[test]
fn the_tools_line_is_read_from_the_front_matter_only() {
    assert_eq!(
        tools_of(CURRENT),
        tools(&[
            "Agent(explore, plan)",
            "Read",
            "Edit",
            "mcp__a2a__*",
            "mcp__engram__*"
        ])
    );
    assert_eq!(
        tools_of("---\nname: x\n---\ntools: Bash\n"),
        Vec::<String>::new()
    );
    assert_eq!(tools_of("no front matter"), Vec::<String>::new());
}

#[test]
fn only_the_hub_and_the_subagent_list_are_required() {
    assert_eq!(
        missing_required(STALE, CURRENT),
        tools(&["Agent(explore, plan)", "mcp__a2a__*"])
    );
    assert_eq!(missing_required(CURRENT, CURRENT), Vec::<String>::new());
    let no_hub = "---\ntools: Agent(explore, plan), Read\n---\n";
    assert_eq!(missing_required(no_hub, CURRENT), tools(&["mcp__a2a__*"]));
    let other_list = "---\ntools: Agent(explore), mcp__a2a__*\n---\n";
    assert_eq!(
        missing_required(other_list, CURRENT),
        tools(&["Agent(explore, plan)"])
    );
}

#[test]
fn a_bare_agent_entry_and_extra_tools_are_not_required() {
    let current = "---\ntools: Read, Agent, mcp__a2a__*\n---\n";
    let installed = "---\ntools: Read, mcp__a2a__*, WebFetch\n---\n";
    assert_eq!(missing_required(installed, current), Vec::<String>::new());
}

#[test]
fn extending_the_allow_list_adds_each_entry_once() {
    let mut list = tools(&["Read", "mcp__a2a__*"]);
    extend_allowed(
        &mut list,
        &tools(&["mcp__a2a__*", "Agent(a, b)", "Agent(a, b)"]),
    );
    assert_eq!(list, tools(&["Read", "mcp__a2a__*", "Agent(a, b)"]));
}

#[test]
fn a_complete_file_or_a_missing_template_needs_nothing() {
    let root = temp_root("fine");
    let file = root.join("agents/build.md");
    std::fs::write(&file, CURRENT).unwrap();
    assert_eq!(
        check_agent_file(&root, "build", &file, Some(CURRENT)),
        Check::Fine
    );
    std::fs::write(&file, STALE).unwrap();
    assert_eq!(
        check_agent_file(&root, "build", &file, None),
        Check::Fine,
        "an agent the release does not ship"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_we_wrote_and_nobody_edited_is_refreshed() {
    let root = temp_root("ours");
    let file = root.join("agents/build.md");
    std::fs::write(&file, STALE).unwrap();
    let mut manifest = Manifest::load(&root);
    manifest.record("agents/build.md", hash(STALE.as_bytes()));
    manifest.save(&root).unwrap();
    let outcome = check_agent_file(&root, "build", &file, Some(CURRENT));
    assert_eq!(
        outcome,
        Check::Refreshed(tools(&["Agent(explore, plan)", "mcp__a2a__*"]))
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), CURRENT);
    assert_eq!(
        Manifest::load(&root).recorded("agents/build.md"),
        Some(hash(CURRENT.as_bytes()).as_str()),
        "the manifest follows, so the next init sees an unedited file"
    );
    assert_eq!(
        check_agent_file(&root, "build", &file, Some(CURRENT)),
        Check::Fine
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_edited_unknown_or_project_file_is_kept_untouched() {
    let root = temp_root("kept");
    let file = root.join("agents/build.md");
    std::fs::write(&file, STALE).unwrap();
    let wanted = Check::Kept(tools(&["Agent(explore, plan)", "mcp__a2a__*"]));
    // no manifest entry at all: never ours
    assert_eq!(
        check_agent_file(&root, "build", &file, Some(CURRENT)),
        wanted
    );
    // the user edited it after init wrote it
    let mut manifest = Manifest::load(&root);
    manifest.record("agents/build.md", hash(b"what init wrote"));
    manifest.save(&root).unwrap();
    assert_eq!(
        check_agent_file(&root, "build", &file, Some(CURRENT)),
        wanted
    );
    // a project copy is the project's, even when the bytes match the manifest
    let project = root.join("project/.claude/agents");
    std::fs::create_dir_all(&project).unwrap();
    let copy = project.join("build.md");
    std::fs::write(&copy, STALE).unwrap();
    manifest.record("agents/build.md", hash(STALE.as_bytes()));
    manifest.save(&root).unwrap();
    assert_eq!(
        check_agent_file(&root, "build", &copy, Some(CURRENT)),
        wanted
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), STALE);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), STALE);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn denials_listed_in_the_result_event_are_named() {
    let stream = concat!(
        r#"{"type":"system","subtype":"init","model":"claude"}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"result":"I do not have permission to run that.","session_id":"s","permission_denials":[{"tool_name":"Bash","tool_use_id":"toolu_1","tool_input":{"command":"ls"}},{"tool_name":"Edit","tool_use_id":"toolu_2","tool_input":{}},{"tool_name":"Bash","tool_use_id":"toolu_3","tool_input":{}}]}"#,
        "\n",
    );
    assert_eq!(denied_tools(stream), tools(&["Bash", "Edit"]));
}

#[test]
fn other_spellings_of_a_denial_are_tolerated() {
    let stream = concat!(
        r#"{"type":"result","permission_denials":["WebFetch",{"toolName":"Write"},{"name":"mcp__a2a__inbox"},{"input":{}},42,null]}"#,
        "\n",
    );
    assert_eq!(
        denied_tools(stream),
        tools(&["WebFetch", "Write", "mcp__a2a__inbox"])
    );
}

#[test]
fn a_refused_tool_result_is_matched_to_its_tool() {
    let stream = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_9","name":"Edit","input":{"file_path":"a"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_9","is_error":true,"content":"Claude requested permissions to use Edit, but you haven't granted it yet."}]}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_10","name":"Bash","input":{}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_10","is_error":true,"content":[{"type":"text","text":"Permission to use Bash has been denied."}]}]}}"#,
        "\n",
    );
    assert_eq!(denied_tools(stream), tools(&["Edit", "Bash"]));
}

#[test]
fn ordinary_errors_and_unmatched_results_are_not_refusals() {
    let stream = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":true,"content":"File does not exist."}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":false,"content":"permission is a word in this file"}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"never-used","is_error":true,"content":"permission denied"}]}}"#,
        "\n",
        "not json at all\n",
        "\n",
    );
    assert_eq!(denied_tools(stream), Vec::<String>::new());
    assert_eq!(denied_tools(""), Vec::<String>::new());
}

#[test]
fn the_report_names_every_refused_tool() {
    let message = denial_message(&tools(&["Bash", "Edit"]));
    assert!(
        message.starts_with("tool(s) refused: Bash, Edit."),
        "{message}"
    );
    assert!(!message.contains('\n'));
    assert!(!message.contains("no permission"), "{message}");
}
