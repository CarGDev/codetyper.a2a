//! VS Code doctor checks (workspace agents, MCP entry, symlinks), sharing the lab of `tests_files`.
use super::tests_files::{EXE, Lab, TOKEN, find};
use super::*;
use crate::cli::AGENTS;
use crate::targets::claude::{Manifest, hash};
use crate::targets::target::{Target, Template, VscodeTarget};
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

pub(super) fn vscode_install(lab: &Lab, ws: &Path) {
    let templates: Vec<Template> = AGENTS
        .files()
        .map(|f| Template {
            name: f.path().file_stem().unwrap().to_str().unwrap(),
            raw: f.contents_utf8().unwrap(),
        })
        .collect();
    let mut recorded = Manifest::default();
    for change in VscodeTarget.agent_files(&templates) {
        let rel = change.rel.strip_prefix(".github").unwrap();
        recorded.record(&rel.to_string_lossy(), hash(change.contents.as_bytes()));
        let path = ws.join(&change.rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, change.contents).unwrap();
    }
    recorded.save(&ws.join(".github")).unwrap();
    let value = VscodeTarget.mcp_entry(Path::new(EXE)).primary.value;
    let user = lab.dir.join("home/.copilot/mcp-config.json");
    std::fs::create_dir_all(user.parent().unwrap()).unwrap();
    std::fs::write(&user, json!({ "mcpServers": { "a2a": value } }).to_string()).unwrap();
    std::fs::set_permissions(&user, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn vscode_checks_the_workspace_agents_and_the_mcp_entry() {
    let lab = Lab::new("vs-ws");
    let ws = lab.dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let empty = lab.report_for(&ws);
    assert_eq!(find(&empty, "vscode-agents").status, Status::Warn);
    assert!(
        find(&empty, "vscode-agents")
            .detail
            .contains("not installed")
    );
    assert_eq!(find(&empty, "vscode-mcp").status, Status::Warn);
    vscode_install(&lab, &ws);
    let ok = lab.report_for(&ws);
    let agents = find(&ok, "vscode-agents");
    assert_eq!(agents.status, Status::Pass, "{}", agents.detail);
    let mcp = find(&ok, "vscode-mcp");
    assert_eq!(mcp.status, Status::Pass, "{}", mcp.detail);
    assert!(mcp.detail.contains("chat.mcp.workspaceRootConfig.enabled"));
    assert!(ok.checks.iter().all(|c| c.id != "vscode"));
}

#[test]
fn vscode_warns_on_a_wide_mode_a_different_entry_and_symlinks() {
    let lab = Lab::new("vs-warn");
    let ws = lab.dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    vscode_install(&lab, &ws);
    let user = lab.dir.join("home/.copilot/mcp-config.json");
    std::fs::set_permissions(&user, std::fs::Permissions::from_mode(0o644)).unwrap();
    let wide = lab.report_for(&ws);
    assert_eq!(find(&wide, "vscode-mcp").status, Status::Warn);
    assert!(find(&wide, "vscode-mcp").detail.contains("0644"));
    let other = format!(
        "{{\"mcpServers\":{{\"a2a\":{{\"command\":\"/o\",\"env\":{{\"T\":\"{TOKEN}\"}}}}}}}}"
    );
    std::fs::write(&user, other).unwrap();
    std::fs::set_permissions(&user, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(ws.join(".mcp.json"), "{ nope").unwrap();
    let report = lab.report_for(&ws);
    let mcp = find(&report, "vscode-mcp");
    assert_eq!(mcp.status, Status::Warn);
    assert!(
        mcp.detail.contains("differs") && mcp.detail.contains("not valid JSON"),
        "{}",
        mcp.detail
    );
    for out in [render::text(&report), render::json(&report)] {
        assert!(!out.contains(TOKEN), "{out}");
    }
    let elsewhere = lab.dir.join("elsewhere");
    std::fs::rename(ws.join(".github/agents"), &elsewhere).unwrap();
    symlink(&elsewhere, ws.join(".github/agents")).unwrap();
    let linked = lab.report_for(&ws);
    assert_eq!(find(&linked, "vscode-agents").status, Status::Warn);
    assert!(find(&linked, "vscode-agents").detail.contains("symlink"));
}

#[test]
fn a_workspace_that_is_not_a_folder_warns_without_panicking() {
    let lab = Lab::new("vs-bad");
    let report = lab.report_for(&lab.dir.join("no-such-folder"));
    let check = find(&report, "vscode-agents");
    assert_eq!(check.status, Status::Warn);
    assert!(check.detail.contains("not an existing folder"));
}
