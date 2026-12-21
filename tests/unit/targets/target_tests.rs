use super::target::*;
use crate::targets::{Id, allow::Format};
use std::collections::BTreeSet;
use std::path::Path;

fn all() -> Vec<Box<dyn Target>> {
    vec![
        Box::new(OpencodeTarget),
        Box::new(ClaudeTarget),
        Box::new(VscodeTarget),
    ]
}

const TEMPLATE: &str =
    "---\ndescription: Builds things\nmode: subagent\ntools:\n  read: true\n---\nBody text.\n";

#[test]
fn ids_are_unique_and_labels_are_set() {
    let ids: BTreeSet<String> = all().iter().map(|t| format!("{:?}", t.id())).collect();
    assert_eq!(ids.len(), 3);
    let labels: Vec<&str> = all().iter().map(|t| t.label()).collect();
    assert_eq!(
        labels,
        ["opencode", "Claude Code", "VS Code (Copilot Chat)"]
    );
    assert!(all().iter().all(|t| !t.coming_soon()));
}

#[test]
fn each_target_declares_how_it_is_woken() {
    let wakes: Vec<Wake> = all().iter().map(|t| t.wake()).collect();
    assert_eq!(wakes, [Wake::ServerApi, Wake::Headless, Wake::PollOnly]);
}

#[test]
fn no_target_has_a_usage_source_yet() {
    assert!(all().iter().all(|t| t.usage().is_none()));
}

#[test]
fn the_allow_list_is_exact_and_valid_in_the_targets_own_format() {
    for (target, format) in [
        (&OpencodeTarget as &dyn Target, Format::Opencode),
        (&ClaudeTarget, Format::Claude),
        (&VscodeTarget, Format::Vscode),
    ] {
        let allow = target.allow();
        assert_eq!(allow, crate::targets::allow::exact_ids(format));
        assert!(crate::targets::allow::validate_all(format, &allow).is_ok());
    }
}

#[test]
fn the_vscode_mcp_entry_points_at_the_user_file_with_the_workspace_file_as_alternative() {
    let plan = VscodeTarget.mcp_entry(Path::new("/x/codetypera2a"));
    assert_eq!(
        plan.primary.place,
        McpPlace::UserFile(".copilot/mcp-config.json")
    );
    assert_eq!(plan.primary.requires_setting, None);
    let entry = &plan.primary.value;
    assert_eq!(entry["type"], "stdio");
    assert_eq!(entry["command"], "/x/codetypera2a");
    assert_eq!(entry["args"], serde_json::json!(["hub"]));
    let tools: Vec<String> = serde_json::from_value(entry["tools"].clone()).unwrap();
    assert_eq!(tools, VscodeTarget.allow());
    assert!(!tools.iter().any(|t| t.contains('*')));
    let alt = plan
        .alternative
        .expect("the workspace file is the alternative");
    assert_eq!(alt.place, McpPlace::WorkspaceFile(".mcp.json"));
    assert_eq!(
        alt.requires_setting,
        Some("chat.mcp.workspaceRootConfig.enabled")
    );
    assert_eq!(plan.server_key, "a2a");
}

#[test]
fn opencode_and_claude_mcp_entries_wrap_the_existing_shapes() {
    let exe = Path::new("/x/codetypera2a");
    let claude = ClaudeTarget.mcp_entry(exe);
    assert_eq!(claude.primary.place, McpPlace::UserFile(".claude.json"));
    assert_eq!(
        claude.primary.value,
        crate::targets::claude::a2a_server(exe)
    );
    let opencode = OpencodeTarget.mcp_entry(exe);
    assert_eq!(
        opencode.primary.value["command"],
        serde_json::json!(["/x/codetypera2a", "hub"])
    );
    assert!(claude.alternative.is_none() && opencode.alternative.is_none());
}

#[test]
fn agent_files_are_a_plan_never_a_write() {
    let templates = [Template {
        name: "build",
        raw: TEMPLATE,
    }];
    let vs = VscodeTarget.agent_files(&templates);
    assert_eq!(vs.len(), 1);
    assert_eq!(vs[0].rel, Path::new(".github/agents/build.agent.md"));
    let text = &vs[0].contents;
    assert!(
        text.starts_with("---\nname: build\ndescription: Builds things\ntools:"),
        "{text}"
    );
    assert!(text.contains("a2a/send_message"), "{text}");
    assert!(
        !text.contains("handoffs") && !text.contains("model:") && !text.contains('*'),
        "{text}"
    );
    assert!(text.ends_with("Body text.\n"));
    let oc = OpencodeTarget.agent_files(&templates);
    assert_eq!(
        (oc[0].rel.as_path(), oc[0].contents.as_str()),
        (Path::new("agents/build.md"), TEMPLATE)
    );
    let cl = ClaudeTarget.agent_files(&templates);
    assert_eq!(cl[0].rel, Path::new("agents/build.md"));
    assert_eq!(
        cl[0].contents,
        crate::targets::convert::agent("build", TEMPLATE, None).unwrap()
    );
    assert_eq!(
        VscodeTarget.instructions_file(),
        ".github/copilot-instructions.md"
    );
    assert_eq!(ClaudeTarget.instructions_file(), "CLAUDE.md");
    assert_eq!(OpencodeTarget.instructions_file(), "AGENTS.md");
}

#[test]
fn the_doctor_hook_is_empty_by_default_and_ids_match_the_table() {
    let env = crate::doctor::Env {
        db: "x".into(),
        pid_file: "y".into(),
        lease_var: None,
        max_hops: 40,
        host: crate::doctor::Host::isolated(Path::new("/nonexistent-a2a-doctor")),
    };
    assert!(OpencodeTarget.doctor(&env).is_empty());
    assert!(ClaudeTarget.doctor(&env).is_empty());
    let vscode = VscodeTarget.doctor(&env);
    assert_eq!(
        vscode.len(),
        1,
        "without a workspace VS Code is one skipped check"
    );
    assert!(vscode[0].detail.contains("--workspace"));
    assert_eq!(OpencodeTarget.id(), Id::Opencode);
    assert_eq!(VscodeTarget.id(), Id::Vscode);
}

#[test]
fn a_template_without_a_description_is_skipped_not_guessed() {
    let bad = [Template {
        name: "x",
        raw: "no front matter",
    }];
    assert!(VscodeTarget.agent_files(&bad).is_empty());
}
