//! Tests of the file, CLI and VS Code checks. Every path lives in a temp folder; PATH holds only stub scripts.
use super::tests_vscode::vscode_install;
use super::*;
use crate::cli::AGENTS;
use crate::models::DeepList;
use crate::targets::claude::{Manifest, hash};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

pub(super) const TOKEN: &str = "sk-planted-TOKEN-0123456789";
pub(super) const EXE: &str = "/opt/a2a/codetypera2a";

pub(super) struct Lab {
    pub(super) dir: PathBuf,
}

impl Lab {
    pub(super) fn new(name: &str) -> Lab {
        let dir =
            std::env::temp_dir().join(format!("a2a-doctor-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Lab { dir }
    }

    pub(super) fn env_with(&self, workspace: Option<&Path>) -> Env {
        let mut host = Host::isolated(&self.dir);
        host.workspace = workspace.map(Path::to_path_buf);
        Env {
            db: self.dir.join("hub.db"),
            pid_file: self.dir.join("dispatcher.pid"),
            lease_var: None,
            max_hops: 40,
            host,
        }
    }

    pub(super) fn report(&self) -> Report {
        run_checks(&self.env_with(None))
    }

    pub(super) fn report_for(&self, workspace: &Path) -> Report {
        run_checks(&self.env_with(Some(workspace)))
    }

    pub(super) fn stub(&self, name: &str, body: &str) {
        let path = self.dir.join("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub(super) fn put(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    pub(super) fn install_opencode_agents(&self) {
        for file in AGENTS.files() {
            let name = file
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            self.put(
                &format!("opencode/agents/{name}"),
                file.contents_utf8().unwrap(),
            );
        }
    }

    pub(super) fn install_claude_agents(&self) {
        let mut recorded = Manifest::default();
        for file in AGENTS.files() {
            let name = file
                .path()
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let raw = file.contents_utf8().unwrap();
            let text = checks_files::claude_agent(&name, raw, &DeepList::default()).unwrap();
            recorded.record(&format!("agents/{name}.md"), hash(text.as_bytes()));
            self.put(&format!("claude/agents/{name}.md"), &text);
        }
        recorded.save(&self.dir.join("claude")).unwrap();
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn find<'a>(report: &'a Report, id: &str) -> &'a Check {
    report
        .checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check {id}"))
}

pub(super) fn tree_hash(root: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else if meta.file_type().is_symlink() {
                found.push((rel, "symlink".to_string()));
            } else {
                let content = hash(&std::fs::read(&path).unwrap());
                found.push((rel, format!("{:o}:{content}", meta.permissions().mode())));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn the_json_ids_keep_the_old_ones_and_append_the_new_ones_in_order() {
    let lab = Lab::new("ids");
    let ids: Vec<&str> = lab.report().checks.iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        [
            "hub-schema",
            "hub-backup",
            "dispatcher",
            "sessions",
            "hop-cap",
            "leases",
            "nudges",
            "blocked",
            "lease-config",
            "tmux",
            "opencode-cli",
            "opencode-mcp",
            "claude-cli",
            "claude-mcp",
            "opencode-agents",
            "claude-agents",
            "model-policy",
            "byte-budgets",
            "default-agent",
            "slash-commands",
            "vscode",
            "usage-meter",
            "identity"
        ]
    );
}

#[test]
fn tmux_warns_only_when_something_needs_it() {
    let lab = Lab::new("tmux");
    let idle = lab.report();
    assert_eq!(
        find(&idle, "tmux").status,
        Status::Pass,
        "nothing installed: not needed"
    );
    lab.install_opencode_agents();
    assert_eq!(find(&lab.report(), "tmux").status, Status::Warn);
    lab.stub("tmux", "exit 99");
    let found = lab.report();
    assert_eq!(
        find(&found, "tmux").status,
        Status::Pass,
        "only resolved, never run"
    );
}

#[test]
fn cli_versions_are_read_cut_and_sanitised() {
    let lab = Lab::new("cli");
    assert_eq!(find(&lab.report(), "opencode-cli").status, Status::Warn);
    lab.stub("opencode", "echo 'opencode 1.2.3'");
    let noisy = format!("printf '\\033[31mv9.9\\033[0m\\007 {}\\n'", "x".repeat(200));
    lab.stub("claude", &noisy);
    let report = lab.report();
    let oc = find(&report, "opencode-cli");
    assert_eq!(oc.status, Status::Pass, "{}", oc.detail);
    assert!(oc.detail.contains("opencode 1.2.3"), "{}", oc.detail);
    let cl = find(&report, "claude-cli");
    assert!(cl.detail.contains("v9.9"), "{}", cl.detail);
    assert!(!cl.detail.chars().any(char::is_control), "{:?}", cl.detail);
    assert!(cl.detail.matches('x').count() <= 60, "{}", cl.detail);
}

#[test]
fn a_hanging_version_command_times_out_and_a_failing_one_warns() {
    let lab = Lab::new("hang");
    lab.stub("opencode", "exec sleep 30");
    lab.stub("claude", "exit 3");
    let started = std::time::Instant::now();
    let report = lab.report();
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    let oc = find(&report, "opencode-cli");
    assert_eq!(oc.status, Status::Warn);
    assert!(oc.detail.contains("timed out"), "{}", oc.detail);
    assert_eq!(find(&report, "claude-cli").status, Status::Warn);
}

#[test]
fn mcp_registration_is_read_from_both_hosts_without_printing_anything_else() {
    let lab = Lab::new("mcp");
    let report = lab.report();
    assert!(
        find(&report, "opencode-mcp")
            .detail
            .contains("not installed")
    );
    assert!(find(&report, "claude-mcp").detail.contains("not installed"));
    lab.put(
        "opencode/opencode.jsonc",
        &format!(
            "// c\n{{\"mcp\":{{\"servers\":{{\"a2a\":{{\"environment\":{{\"T\":\"{TOKEN}\"}}}},\"other\":{{\"x\":\"{TOKEN}\"}}}}}},}}"
        ),
    );
    lab.put(
        "home/.claude.json",
        &format!("{{\"mcpServers\":{{\"a2a\":{{\"env\":{{\"T\":\"{TOKEN}\"}}}}}}}}"),
    );
    let report = lab.report();
    assert_eq!(find(&report, "opencode-mcp").status, Status::Pass);
    assert_eq!(find(&report, "claude-mcp").status, Status::Pass);
    for out in [render::text(&report), render::json(&report)] {
        assert!(!out.contains("sk-planted"), "{out}");
    }
    lab.put(
        "opencode/opencode.jsonc",
        "{\"mcp\":{\"servers\":{\"other\":{}}}}",
    );
    lab.put("home/.claude.json", "{ not json");
    let report = lab.report();
    assert!(
        find(&report, "opencode-mcp")
            .detail
            .contains("not registered")
    );
    assert!(
        find(&report, "claude-mcp")
            .detail
            .contains("not valid JSON")
    );
}

#[test]
fn unreadable_and_dangling_config_files_report_a_fixed_reason() {
    let lab = Lab::new("unreadable");
    std::fs::create_dir_all(lab.dir.join("home/.claude.json")).unwrap();
    std::fs::create_dir_all(lab.dir.join("opencode")).unwrap();
    symlink(
        lab.dir.join("nowhere"),
        lab.dir.join("opencode/opencode.jsonc"),
    )
    .unwrap();
    let report = lab.report();
    assert!(
        find(&report, "claude-mcp")
            .detail
            .contains("cannot be read")
    );
    assert_eq!(find(&report, "opencode-mcp").status, Status::Warn);
    assert_eq!(find(&report, "default-agent").status, Status::Warn);
}

#[test]
fn opencode_agent_files_are_counted_current_edited_missing_and_unreadable() {
    let lab = Lab::new("oc-agents");
    lab.install_opencode_agents();
    assert_eq!(find(&lab.report(), "opencode-agents").status, Status::Pass);
    std::fs::write(
        lab.dir.join("opencode/agents/build.md"),
        "my own build agent",
    )
    .unwrap();
    std::fs::remove_file(lab.dir.join("opencode/agents/brain.md")).unwrap();
    std::fs::remove_file(lab.dir.join("opencode/agents/mentor.md")).unwrap();
    std::fs::create_dir(lab.dir.join("opencode/agents/mentor.md")).unwrap();
    let report = lab.report();
    let check = find(&report, "opencode-agents");
    assert_eq!(check.status, Status::Warn);
    for part in ["1 edited", "1 missing", "1 unreadable", "0 stale"] {
        assert!(check.detail.contains(part), "{}", check.detail);
    }
    assert!(!check.detail.contains("my own build agent"));
}

#[test]
fn claude_agent_files_use_the_manifest_to_tell_stale_from_edited() {
    let lab = Lab::new("cl-agents");
    lab.install_claude_agents();
    assert_eq!(find(&lab.report(), "claude-agents").status, Status::Pass);
    let root = lab.dir.join("claude");
    let mut recorded = Manifest::load(&root);
    std::fs::write(root.join("agents/build.md"), "older release").unwrap();
    recorded.record("agents/build.md", hash(b"older release"));
    std::fs::write(root.join("agents/brain.md"), "user edit").unwrap();
    recorded.save(&root).unwrap();
    let report = lab.report();
    let check = find(&report, "claude-agents");
    assert_eq!(check.status, Status::Warn);
    assert!(
        check.detail.contains("1 stale") && check.detail.contains("1 edited"),
        "{}",
        check.detail
    );
    std::fs::write(root.join(".a2a-manifest.json"), "{ truncated").unwrap();
    let damaged = lab.report();
    assert!(
        find(&damaged, "claude-agents")
            .detail
            .contains("manifest is damaged")
    );
}

#[test]
fn the_model_policy_shape_is_checked_against_this_release() {
    let lab = Lab::new("policy");
    assert_eq!(find(&lab.report(), "model-policy").status, Status::Warn);
    lab.put(
        "runtime/model-policy.json",
        include_str!("../../../model-policy.json"),
    );
    assert_eq!(find(&lab.report(), "model-policy").status, Status::Pass);
    lab.put(
        "runtime/model-policy.json",
        r#"{"default":"a/b","allow":{"a/b":"sonnet"},"readOnlyAgents":["brain","mentor"]}"#,
    );
    let old = lab.report();
    let check = find(&old, "model-policy");
    assert_eq!(
        check.status,
        Status::Warn,
        "a release restriction the file lacks is never a pass"
    );
    assert!(
        check.detail.contains("--accept-new-restrictions")
            && check.detail.contains("--accept-new-models"),
        "the exact command is named: {}",
        check.detail
    );
    assert!(check.detail.contains("not available"), "{}", check.detail);
    lab.put("runtime/model-policy.json", "garbage");
    let bad = lab.report();
    assert!(
        find(&bad, "model-policy")
            .detail
            .contains("cannot be read as a policy")
    );
}

#[test]
fn byte_budgets_warn_with_numbers_only() {
    let lab = Lab::new("budget");
    lab.put("opencode/agents/orchestrator.md", &"x".repeat(27_000));
    assert_eq!(find(&lab.report(), "byte-budgets").status, Status::Pass);
    lab.put(
        "opencode/agents/orchestrator.md",
        &"SECRET-BODY".repeat(3_000),
    );
    let report = lab.report();
    let check = find(&report, "byte-budgets");
    assert_eq!(check.status, Status::Warn);
    assert!(
        check.detail.contains("orchestrator") && check.detail.contains("33000"),
        "{}",
        check.detail
    );
    assert!(!check.detail.contains("SECRET-BODY"));
}

#[test]
fn the_default_agent_is_checked_and_the_fix_is_named() {
    let lab = Lab::new("default");
    lab.put(
        "opencode/opencode.jsonc",
        "{\"default_agent\":\"orchestrator\"}",
    );
    assert_eq!(find(&lab.report(), "default-agent").status, Status::Pass);
    lab.put("opencode/opencode.jsonc", "{\"default_agent\":\"brain\"}");
    let report = lab.report();
    let check = find(&report, "default-agent");
    assert_eq!(check.status, Status::Warn);
    assert!(check.detail.contains("--no-default-agent") && check.detail.contains("default_agent"));
    lab.put("opencode/opencode.jsonc", "{}");
    assert_eq!(find(&lab.report(), "default-agent").status, Status::Warn);
}

#[test]
fn missing_slash_commands_are_named_per_host() {
    let lab = Lab::new("commands");
    lab.put("opencode/commands/a2a-answer.md", "x");
    for name in ["a2a-answer", "a2a-continue", "a2a-cancel"] {
        lab.put(&format!("claude/commands/{name}.md"), "x");
    }
    let report = lab.report();
    let check = find(&report, "slash-commands");
    assert_eq!(check.status, Status::Warn);
    assert!(
        check.detail.contains("a2a-continue") && check.detail.contains("a2a-cancel"),
        "{}",
        check.detail
    );
    for name in ["a2a-continue", "a2a-cancel"] {
        lab.put(&format!("opencode/commands/{name}.md"), "x");
    }
    assert_eq!(find(&lab.report(), "slash-commands").status, Status::Pass);
}

#[test]
fn vscode_is_skipped_without_a_workspace() {
    let lab = Lab::new("vs-skip");
    let report = lab.report();
    let check = find(&report, "vscode");
    assert_eq!(check.status, Status::Pass);
    assert!(
        check.detail.contains("pass --workspace"),
        "{}",
        check.detail
    );
    assert!(report.checks.iter().all(|c| !c.id.starts_with("vscode-")));
}

#[test]
fn doctor_writes_and_creates_nothing_and_these_checks_are_at_most_warnings() {
    let lab = Lab::new("readonly");
    lab.stub("opencode", "echo oc 1");
    lab.install_opencode_agents();
    lab.install_claude_agents();
    let config = format!("{{\"default_agent\":\"x\",\"k\":\"{TOKEN}\"}}");
    lab.put("opencode/opencode.jsonc", &config);
    lab.put(
        "runtime/model-policy.json",
        include_str!("../../../model-policy.json"),
    );
    let ws = lab.dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    vscode_install(&lab, &ws);
    let before = tree_hash(&lab.dir);
    let report = lab.report_for(&ws);
    assert_eq!(
        tree_hash(&lab.dir),
        before,
        "doctor changed the file system"
    );
    assert!(report.checks[9..].iter().all(|c| c.status != Status::Fail));
    for out in [render::text(&report), render::json(&report)] {
        assert!(!out.contains(TOKEN), "{out}");
    }
}

#[test]
fn the_arguments_accept_json_and_a_workspace_and_refuse_the_rest() {
    let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let none = parse_args(&args(&[])).unwrap();
    assert!(!none.json && none.workspace.is_none());
    let both = parse_args(&args(&["--json", "--workspace", "/tmp/w"])).unwrap();
    assert!(both.json);
    assert_eq!(both.workspace.as_deref(), Some(Path::new("/tmp/w")));
    assert!(parse_args(&args(&["--workspace"])).is_err());
    assert!(parse_args(&args(&["--workspace", "--json"])).is_err());
    assert!(parse_args(&args(&["--bogus"])).is_err());
}

#[test]
fn every_shipped_agent_is_within_its_byte_budget() {
    for file in AGENTS.files() {
        let name = file
            .path()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if let Some(limit) = checks_files::budget_of(&name) {
            assert!(
                file.contents().len() <= limit,
                "{name} exceeds the doctor budget"
            );
        }
    }
}

#[test]
fn an_edited_policy_passes_and_points_at_check_models_for_read_only_agents() {
    let lab = Lab::new("policy-edited");
    let mut v: serde_json::Value =
        serde_json::from_str(include_str!("../../../model-policy.json")).unwrap();
    v["readOnlyAgents"]
        .as_array_mut()
        .unwrap()
        .push("mentor".into());
    lab.put("runtime/model-policy.json", &v.to_string());
    let report = lab.report();
    let check = find(&report, "model-policy");
    assert_eq!(check.status, Status::Pass);
    assert!(
        check.detail.contains("your own differences are kept")
            && check.detail.contains("check-models"),
        "{}",
        check.detail
    );
}

#[test]
fn the_usage_meter_check_is_read_only_and_at_most_a_warning() {
    let lab = Lab::new("usage-meter");
    let before = tree_hash(&lab.dir);
    let report = lab.report();
    assert_eq!(report.checks.last().unwrap().id, "identity");
    let ids: Vec<&str> = report.checks.iter().map(|c| c.id).collect();
    assert_eq!(ids[ids.len() - 2], "usage-meter");
    let off = find(&report, "usage-meter");
    assert_eq!((off.status, off.detail.as_str()), (Status::Pass, "off"));
    assert_eq!(tree_hash(&lab.dir), before);
    lab.put("runtime/usage.json", r#"{"enabled":true}"#);
    assert_eq!(find(&lab.report(), "usage-meter").detail, "on");
    lab.put("runtime/usage.json", r#"{"enabled":true,"reset_day":31}"#);
    let bad = lab.report();
    let check = find(&bad, "usage-meter");
    assert_eq!(check.status, Status::Warn);
    assert!(check.detail.contains("reset_day"), "{}", check.detail);
    lab.put("runtime/usage.json", "{ nope");
    assert_eq!(find(&lab.report(), "usage-meter").status, Status::Warn);
}
