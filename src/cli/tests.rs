//! Unit tests of the `cli` module.
use super::*;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a2a")).unwrap();
    dir
}

fn cmd0(dir: &Path) -> String {
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap())
            .unwrap();
    cfg["mcp"]["servers"]["a2a"]["command"][0]
        .as_str()
        .unwrap()
        .to_string()
}

fn a2a_cfg(cmd: &str) -> String {
    format!(
        r#"{{"mcp":{{"servers":{{"a2a":{{"type":"local","command":["{cmd}","hub"],"codemode":false,"x":1}}}}}}}}"#
    )
}

#[test]
fn the_help_documents_the_deep_opt_in() {
    for needed in ["models deep", "A2A_DEEP_AGENTS"] {
        assert!(HELP.contains(needed), "help lacks: {needed}");
    }
}

#[test]
fn heal_repairs_stale_path_and_keeps_keys() {
    let dir = tmp("heal-stale");
    let new = std::env::current_exe().unwrap();
    std::fs::write(dir.join("opencode.jsonc"), a2a_cfg("/gone/codetypera2a")).unwrap();
    let msg = heal(&dir, &new).unwrap();
    assert!(
        msg.contains(&format!(
            "path repaired (/gone/codetypera2a -> {})",
            new.display()
        )),
        "{msg}"
    );
    assert_eq!(cmd0(&dir), new.display().to_string());
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap())
            .unwrap();
    assert_eq!(cfg["mcp"]["servers"]["a2a"]["x"], 1);
    assert_eq!(cfg["mcp"]["servers"]["a2a"]["codemode"], false);
    assert!(dir.join("opencode.jsonc.bak-a2a").exists());
    assert!(heal(&dir, &new).is_none(), "second run must be a no-op");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn heal_leaves_valid_and_bare_commands() {
    let dir = tmp("heal-valid");
    let real = std::env::current_exe().unwrap();
    for cmd in [real.display().to_string(), "codetypera2a".to_string()] {
        std::fs::write(dir.join("opencode.jsonc"), a2a_cfg(&cmd)).unwrap();
        assert!(heal(&dir, Path::new("/new/codetypera2a")).is_none());
        assert_eq!(cmd0(&dir), cmd);
    }
    assert!(!dir.join("opencode.jsonc.bak-a2a").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn heal_hints_on_commented_jsonc_without_rewriting() {
    let dir = tmp("heal-jsonc");
    let text = "{\n // mine\n \"mcp\": {\"servers\": {\"a2a\": {\"command\": [\"/gone/codetypera2a\", \"hub\"]}}}\n}";
    std::fs::write(dir.join("opencode.jsonc"), text).unwrap();
    let msg = heal(&dir, Path::new("/new/codetypera2a")).unwrap();
    assert!(
        msg.contains("/new/codetypera2a") && !msg.contains('\n'),
        "{msg}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap(),
        text
    );
    assert!(!dir.join("opencode.jsonc.bak-a2a").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn heal_rewrites_path_file_only_when_stale() {
    let dir = tmp("heal-path");
    let pf = dir.join("a2a").join("codetypera2a.path");
    let real = std::env::current_exe().unwrap();
    std::fs::write(&pf, real.display().to_string()).unwrap();
    assert!(heal(&dir, Path::new("/new/codetypera2a")).is_none());
    assert_eq!(
        std::fs::read_to_string(&pf).unwrap(),
        real.display().to_string()
    );
    std::fs::write(&pf, "/gone/codetypera2a").unwrap();
    assert!(
        heal(&dir, Path::new("/new/codetypera2a"))
            .unwrap()
            .contains("codetypera2a.path repaired")
    );
    assert_eq!(std::fs::read_to_string(&pf).unwrap(), "/new/codetypera2a");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn register_mcp_repairs_stale_without_force() {
    let dir = tmp("reg-stale");
    let new = std::env::current_exe().unwrap();
    std::fs::write(dir.join("opencode.jsonc"), a2a_cfg("/gone/codetypera2a")).unwrap();
    let note = register_mcp(&dir, &new, false).unwrap();
    assert!(
        note.contains(&format!(
            "path repaired (/gone/codetypera2a -> {})",
            new.display()
        )),
        "{note}"
    );
    assert_eq!(cmd0(&dir), new.display().to_string());
    let note = register_mcp(&dir, Path::new("/other/codetypera2a"), false).unwrap();
    assert!(note.contains("already registered"), "{note}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn existing_mcp_servers_are_kept() {
    let dir = std::env::temp_dir().join(format!("a2a-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("opencode.jsonc"),
        r#"{"mcp":{"servers":{"engram":{"type":"local","command":["/my/engram","mcp"]}},"playwright":{"type":"local","command":["pw"]}}}"#,
    )
    .unwrap();
    register_mcp(&dir, Path::new("/x/codetypera2a"), false).unwrap();
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap())
            .unwrap();
    assert_eq!(cfg["mcp"]["servers"]["engram"]["command"][0], "/my/engram");
    assert!(
        cfg["mcp"]["servers"]["playwright"].is_null(),
        "legacy top-level entry must count as present"
    );
    assert!(cfg["mcp"]["servers"]["codegraph"].is_object());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alias_is_appended_once() {
    let rc = std::env::temp_dir().join(format!("a2a-rc-{}", std::process::id()));
    std::fs::write(&rc, "export A=1\n").unwrap();
    assert!(append_alias(&rc).unwrap());
    assert!(!append_alias(&rc).unwrap());
    let t = std::fs::read_to_string(&rc).unwrap();
    assert!(t.starts_with("export A=1") && t.matches("alias opencode='oc'").count() == 1);
    let _ = std::fs::remove_file(&rc);
}

#[test]
fn init_installs_agents_and_registers_mcp() {
    let dir = std::env::temp_dir().join(format!("a2a-init-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("opencode.jsonc"),
        r#"{"model":"x/y","mcp":{"servers":{"other":{"type":"local","command":["o"]}}}}"#,
    )
    .unwrap();
    let a = vec![
        "--opencode".to_string(),
        "--dir".to_string(),
        dir.display().to_string(),
        "--no-link".to_string(),
        "--no-models".to_string(),
    ];
    assert_eq!(init(&a), 0);
    let f = dir.join("agents/orchestrator.md");
    assert!(f.exists());
    assert!(dir.join("a2a/model-policy.json").exists());
    assert!(dir.join("a2a/PROTOCOL.md").exists());
    assert!(dir.join("commands/plan-new.md").exists());
    for name in ["a2a-answer", "a2a-continue", "a2a-cancel"] {
        assert!(dir.join(format!("commands/{name}.md")).exists(), "{name}");
    }
    assert!(dir.join("plugins/a2a/tui.ts").exists());
    assert!(
        dir.join("plugins/a2a/src/panels.tsx").exists()
            && dir.join("plugins/a2a/src/panel-logic.ts").exists()
    );
    assert!(dir.join("a2a/codetypera2a.path").exists());
    let tui = dir.join("plugins/a2a/tui.ts");
    std::fs::write(&tui, "stale legacy tabs reader").unwrap();
    assert_eq!(init(&a), 0);
    let refreshed = std::fs::read_to_string(&tui).unwrap();
    assert!(refreshed.contains("runtime-home") && refreshed.contains("tabsFile"));
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap())
            .unwrap();
    assert_eq!(cfg["model"], "x/y");
    assert_eq!(cfg["mcp"]["servers"]["other"]["command"][0], "o");
    assert_eq!(cfg["mcp"]["servers"]["a2a"]["command"][1], "hub");
    assert_eq!(cfg["mcp"]["servers"]["a2a"]["codemode"], false);
    assert_eq!(cfg["default_agent"], "orchestrator");
    for name in ["codegraph", "context7", "engram", "playwright"] {
        assert!(cfg["mcp"]["servers"][name].is_object(), "{name} missing");
    }
    assert_eq!(cfg["mcp"]["servers"]["context7"]["type"], "remote");
    assert!(dir.join("opencode.jsonc.bak-a2a").exists());
    // a second run and --force both bring an edited file back to the release
    std::fs::write(&f, "mine").unwrap();
    assert_eq!(init(&a), 0);
    assert_ne!(std::fs::read_to_string(&f).unwrap(), "mine");
    std::fs::write(&f, "mine").unwrap();
    let mut forced = a.clone();
    forced.push("--force".into());
    assert_eq!(init(&forced), 0);
    assert_ne!(std::fs::read_to_string(&f).unwrap(), "mine");
    // --md-only refreshes the markdown and leaves opencode.jsonc alone
    let jsonc = dir.join("opencode.jsonc");
    let before = std::fs::read_to_string(&jsonc).unwrap();
    std::fs::write(&f, "mine").unwrap();
    let mut md = a.clone();
    md.push("--md-only".into());
    assert_eq!(init(&md), 0);
    assert_ne!(std::fs::read_to_string(&f).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(&jsonc).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_sets_up_claude_code_in_its_own_dir_and_leaves_opencode_alone() {
    let dir = std::env::temp_dir().join(format!("a2a-init-claude-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (claude_dir, opencode_dir) = (dir.join("claude"), dir.join("opencode"));
    let a = vec![
        "--claude".to_string(),
        "--claude-dir".to_string(),
        claude_dir.display().to_string(),
        "--dir".to_string(),
        opencode_dir.display().to_string(),
    ];
    assert_eq!(init(&a), 0);
    assert!(claude_dir.join("agents/orchestrator.md").exists());
    assert!(claude_dir.join("commands/plan-new.md").exists());
    for name in ["a2a-answer", "a2a-continue", "a2a-cancel"] {
        let text = std::fs::read_to_string(claude_dir.join(format!("commands/{name}.md"))).unwrap();
        assert!(text.contains("$ARGUMENTS"), "{name}");
        assert!(
            text.contains("Delegate this to the `orchestrator` subagent"),
            "{name}"
        );
    }
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claude_dir.join(".claude.json")).unwrap())
            .unwrap();
    assert_eq!(cfg["mcpServers"]["a2a"]["args"][0], "hub");
    assert_eq!(cfg["mcpServers"]["a2a"]["type"], "stdio");
    for name in ["codegraph", "context7", "engram", "playwright"] {
        assert!(cfg["mcpServers"][name].is_object(), "{name} missing");
    }
    assert!(
        !opencode_dir.exists(),
        "--claude must not touch the opencode dir"
    );
    // a second run keeps what is there
    let before = std::fs::read_to_string(claude_dir.join(".claude.json")).unwrap();
    assert_eq!(init(&a), 0);
    assert_eq!(
        std::fs::read_to_string(claude_dir.join(".claude.json")).unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(&dir);
}

mod plugin_install {
    use super::*;
    use crate::cli::plugin_deps::{CommandRunner, InstallStep, PLUGIN_DIR};
    use std::cell::RefCell;

    /// Fake package manager: records each attempt and, on success, creates every required package like a real install.
    struct FakeInstaller {
        succeeds: bool,
        programs: RefCell<Vec<&'static str>>,
    }

    impl FakeInstaller {
        fn new(succeeds: bool) -> Self {
            Self {
                succeeds,
                programs: RefCell::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for FakeInstaller {
        fn run(&self, dir: &Path, step: InstallStep) -> Result<(), String> {
            self.programs.borrow_mut().push(step.program);
            if !self.succeeds {
                return Err(format!("{} unavailable", step.program));
            }
            for package in [
                "@opencode/plugin",
                "@opentui/core",
                "@opentui/solid",
                "solid-js",
            ] {
                let package_dir = dir.join("node_modules").join(package);
                std::fs::create_dir_all(&package_dir).map_err(|e| e.to_string())?;
                std::fs::write(package_dir.join("package.json"), "{}")
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }

    fn init_args(root: &Path) -> Vec<String> {
        vec![
            "--dir".to_string(),
            root.display().to_string(),
            "--no-link".to_string(),
            "--no-models".to_string(),
        ]
    }

    fn read_config(root: &Path) -> serde_json::Value {
        let text = std::fs::read_to_string(root.join("opencode.jsonc")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn expected_plugin_entry(root: &Path) -> String {
        root.join("plugins").join(PLUGIN_DIR).display().to_string()
    }

    #[test]
    fn plugin_files_exclude_installed_dependencies() {
        let mut files = Vec::new();
        embedded_files(&PLUGINS, &mut files);
        crate::cli::plugin_embed::retain_embeddable(&mut files);
        assert!(files.iter().any(|(rel, _)| rel.ends_with("package.json")));
        assert!(
            files
                .iter()
                .all(|(rel, _)| !rel.components().any(|c| c.as_os_str() == "node_modules"))
        );
    }

    #[test]
    fn plugin_lock_file_resolves_from_the_public_registry() {
        let mut files = Vec::new();
        embedded_files(&PLUGINS, &mut files);
        let locks: Vec<_> = files
            .iter()
            .filter(|(rel, _)| {
                rel.starts_with("agent-capabilities") && rel.ends_with("package-lock.json")
            })
            .collect();
        assert_eq!(
            locks.len(),
            1,
            "agent-capabilities must ship one package-lock.json"
        );
        let text = std::str::from_utf8(locks[0].1).unwrap();
        assert!(!text.contains("artifact.it.att.com"));
    }

    #[test]
    fn plugin_runtime_packages_are_dependencies_not_peers() {
        let manifest = PLUGINS
            .get_file("agent-capabilities/package.json")
            .and_then(|file| file.contents_utf8())
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(manifest).unwrap();
        for package in [
            "@opencode/plugin",
            "@opentui/core",
            "@opentui/solid",
            "solid-js",
        ] {
            assert!(
                parsed["dependencies"].get(package).is_some(),
                "missing dependency {package}"
            );
        }
        assert!(parsed.get("peerDependencies").is_none());
    }

    #[test]
    fn fresh_init_installs_once_and_registers_the_plugin() {
        let root = tmp("plugin-fresh");
        let runner = FakeInstaller::new(true);
        assert_eq!(init_opencode_with(&init_args(&root), &runner), 0);
        assert_eq!(*runner.programs.borrow(), vec!["npm"]);
        let plugins = &read_config(&root)["plugins"];
        assert_eq!(plugins, &serde_json::json!([expected_plugin_entry(&root)]));
    }

    #[test]
    fn failed_install_keeps_the_files_and_skips_registration() {
        let root = tmp("plugin-failed");
        let runner = FakeInstaller::new(false);
        assert_eq!(init_opencode_with(&init_args(&root), &runner), 0);
        assert_eq!(*runner.programs.borrow(), vec!["npm", "bun"]);
        assert!(
            root.join("plugins/agent-capabilities/package.json")
                .is_file()
        );
        assert!(read_config(&root).get("plugins").is_none());
    }

    #[test]
    fn second_init_performs_no_install_and_keeps_the_backup() {
        let root = tmp("plugin-second");
        std::fs::write(root.join("opencode.jsonc"), "{\"mcp\":{\"servers\":{}}}").unwrap();
        let runner = FakeInstaller::new(true);
        assert_eq!(init_opencode_with(&init_args(&root), &runner), 0);
        let backup_after_first = std::fs::read(root.join("opencode.jsonc.bak-a2a")).unwrap();

        assert_eq!(init_opencode_with(&init_args(&root), &runner), 0);
        assert_eq!(runner.programs.borrow().len(), 1);
        assert_eq!(
            std::fs::read(root.join("opencode.jsonc.bak-a2a")).unwrap(),
            backup_after_first
        );
        assert_eq!(
            read_config(&root)["plugins"].as_array().map(Vec::len),
            Some(1)
        );
    }
}
