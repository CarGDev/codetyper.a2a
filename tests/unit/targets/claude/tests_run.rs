//! Unit tests of the Claude Code target: directories, MCP registration and the whole install.
use super::tests::{no_claude, read, tmp};
use super::*;

#[test]
fn dirs_follow_flag_then_env_then_home() {
    let home = Path::new("/h");
    let d = |flag: Option<&str>, env: Option<&str>| {
        resolve_dirs(flag.map(PathBuf::from), env.map(PathBuf::from), home)
    };
    assert_eq!(
        d(None, None),
        Dirs {
            root: "/h/.claude".into(),
            mcp_file: "/h/.claude.json".into()
        }
    );
    assert_eq!(
        d(None, Some("/e")),
        Dirs {
            root: "/e".into(),
            mcp_file: "/e/.claude.json".into()
        }
    );
    assert_eq!(
        d(Some("/f"), Some("/e")),
        Dirs {
            root: "/f".into(),
            mcp_file: "/f/.claude.json".into()
        }
    );
    assert_eq!(
        d(Some("/h/.claude"), None).mcp_file,
        Path::new("/h/.claude.json"),
        "the default dir keeps the default file"
    );
    assert_eq!(
        d(None, Some("/h/.claude")).mcp_file,
        Path::new("/h/.claude/.claude.json"),
        "an exported dir uses its own file"
    );
}

#[test]
fn opencode_entries_become_claude_entries() {
    assert_eq!(
        claude_server(&json!({ "type": "remote", "url": "https://x/mcp" })),
        json!({ "type": "http", "url": "https://x/mcp" })
    );
    let local = json!({ "type": "local", "command": ["npx", "-y", "@playwright/mcp@latest"], "codemode": false });
    assert_eq!(
        claude_server(&local),
        json!({ "type": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "env": {} })
    );
}

#[test]
fn register_adds_servers_keeps_other_keys_and_backs_up() {
    let dir = tmp("reg");
    let file = dir.join(".claude.json");
    std::fs::write(&file, r#"{"userID":"u","mcpServers":{"mine":{"type":"stdio","command":"m","args":[],"env":{}},"engram":{"type":"stdio","command":"/my/engram","args":["mcp"],"env":{}}}}"#).unwrap();
    let note = register_mcp(&file, Path::new("/x/codetypera2a"), false).unwrap();
    assert!(
        note.contains("a2a registered")
            && note.contains("mcp servers added: codegraph, context7, playwright"),
        "{note}"
    );
    let cfg = read(&file);
    assert_eq!(cfg["userID"], "u");
    assert_eq!(cfg["mcpServers"]["mine"]["command"], "m");
    assert_eq!(
        cfg["mcpServers"]["engram"]["command"], "/my/engram",
        "existing entries are never replaced"
    );
    assert_eq!(
        cfg["mcpServers"]["a2a"],
        json!({ "type": "stdio", "command": "/x/codetypera2a", "args": ["hub"], "env": { "A2A_RUNTIME": "claude" } })
    );
    assert_eq!(cfg["mcpServers"]["context7"]["type"], "http");
    let backed_up = std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with(".claude.json.bak-")
    });
    assert!(backed_up);
    let before = std::fs::read_to_string(&file).unwrap();
    let again = register_mcp(&file, Path::new("/x/codetypera2a"), false).unwrap();
    assert!(
        again.contains("already registered") && !again.contains("added"),
        "{again}"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before,
        "second run changes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn register_refuses_unknown_a2a_runtime_marker() {
    let dir = tmp("marker-conflict");
    let file = dir.join(".claude.json");
    std::fs::write(
        &file,
        r#"{"mcpServers":{"a2a":{"type":"stdio","command":"/x/old","args":["hub"],"env":{"A2A_RUNTIME":"other"}}}}"#,
    )
    .unwrap();
    let before = std::fs::read_to_string(&file).unwrap();
    let result = register_mcp(&file, Path::new("/x/codetypera2a"), false);
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn register_creates_the_file_and_repairs_a_dead_path() {
    let dir = tmp("repair");
    let file = dir.join(".claude.json");
    register_mcp(&file, Path::new("/gone/codetypera2a"), false).unwrap();
    assert!(
        !dir.join(".claude.json.bak-a2a").exists(),
        "nothing to back up on a new file"
    );
    let new = std::env::current_exe().unwrap();
    let note = register_mcp(&file, &new, false).unwrap();
    assert!(
        note.contains(&format!(
            "path repaired (/gone/codetypera2a -> {})",
            new.display()
        )),
        "{note}"
    );
    assert_eq!(
        read(&file)["mcpServers"]["a2a"]["command"],
        new.display().to_string()
    );
    let forced = register_mcp(&file, Path::new("/other/codetypera2a"), true).unwrap();
    assert!(forced.contains("replaced in"), "{forced}");
    assert_eq!(
        read(&file)["mcpServers"]["a2a"]["command"],
        "/other/codetypera2a"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn register_leaves_a_broken_file_alone() {
    let dir = tmp("broken");
    let file = dir.join(".claude.json");
    std::fs::write(&file, "{ not json").unwrap();
    assert!(
        register_mcp(&file, Path::new("/x/a"), false)
            .unwrap_err()
            .contains("left untouched")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_installs_converted_files_once_and_force_replaces_them() {
    let dir = tmp("run");
    let dirs = Dirs {
        root: dir.join("cfg"),
        mcp_file: dir.join("cfg/.claude.json"),
    };
    let opts = Opts {
        force: false,
        md_only: false,
        default_agent: false,
    };
    let lines = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    assert!(
        lines[0].contains("written") && lines[0].contains("0 up to date, 0 kept"),
        "{lines:?}"
    );
    let orch = std::fs::read_to_string(dirs.root.join("agents/orchestrator.md")).unwrap();
    assert!(
        orch.starts_with("---\nname: orchestrator\n")
            && orch.contains("tools: Agent(code-reviewer, doc-lookup, ")
            && orch.contains("mcp__a2a__*"),
        "{orch}"
    );
    assert!(dirs.root.join("commands/plan-new.md").exists());
    let manifest = Manifest::load(&dirs.root);
    for name in ["a2a-answer", "a2a-continue", "a2a-cancel"] {
        let rel = format!("commands/{name}.md");
        assert!(dirs.root.join(&rel).exists(), "{rel}");
        assert!(
            manifest.recorded(&rel).is_some(),
            "{rel} is not in the manifest"
        );
    }
    assert_eq!(
        read(&dirs.mcp_file)["mcpServers"]["a2a"]["args"],
        json!(["hub"])
    );
    std::fs::write(dirs.root.join("agents/orchestrator.md"), "mine").unwrap();
    let again = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    assert!(
        again[0].starts_with("agents and commands: 0 written") && again[0].contains("1 kept"),
        "{again:?}"
    );
    assert!(
        again.iter().any(|l| l.contains("agents/orchestrator.md")),
        "{again:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dirs.root.join("agents/orchestrator.md")).unwrap(),
        "mine"
    );
    std::fs::write(dirs.root.join("agents/orchestrator.md"), "x").unwrap();
    let third = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    assert!(third[0].contains("1 kept"));
    std::fs::remove_file(dirs.root.join("agents/orchestrator.md")).unwrap();
    let fourth = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    assert!(
        fourth[0].contains("1 written") && fourth[0].contains("0 kept"),
        "{fourth:?}"
    );
    let fifth = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    let has_agents_zero_written = fifth[0].contains("0 written");
    let has_pane_zero_written = fifth
        .iter()
        .any(|l| l.contains("a2a pane mod") && l.contains("0 written"));
    assert!(
        has_agents_zero_written && has_pane_zero_written,
        "an up-to-date install writes 0 files: {fifth:?}"
    );
    run(
        &dirs,
        Path::new("/x/codetypera2a"),
        &Opts {
            force: true,
            md_only: false,
            default_agent: false,
        },
        &no_claude,
    )
    .unwrap();
    assert_ne!(
        std::fs::read_to_string(dirs.root.join("agents/orchestrator.md")).unwrap(),
        "mine"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn md_only_refreshes_markdown_and_skips_mcp() {
    let dir = tmp("mdonly");
    let dirs = Dirs {
        root: dir.join("cfg"),
        mcp_file: dir.join("cfg/.claude.json"),
    };
    let lines = run(
        &dirs,
        Path::new("/x/a"),
        &Opts {
            force: false,
            md_only: true,
            default_agent: false,
        },
        &no_claude,
    )
    .unwrap();
    assert!(lines.iter().any(|l| l.contains("--md-only")), "{lines:?}");
    assert!(!dirs.mcp_file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_manifest_is_warned_about_once_and_the_install_goes_on_as_before() {
    let dir = tmp("damaged-manifest");
    let dirs = Dirs {
        root: dir.join("cfg"),
        mcp_file: dir.join("cfg/.claude.json"),
    };
    let opts = Opts {
        force: false,
        md_only: true,
        default_agent: false,
    };
    let first = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    assert!(
        !first.iter().any(|l| l.contains("manifest is damaged")),
        "{first:?}"
    );
    std::fs::write(
        dirs.root.join(".a2a-manifest.json"),
        "{ \"files\": {\"agents/o",
    )
    .unwrap();
    let again = run(&dirs, Path::new("/x/codetypera2a"), &opts, &no_claude).unwrap();
    let warnings: Vec<_> = again
        .iter()
        .filter(|l| l.contains("manifest is damaged"))
        .collect();
    assert_eq!(warnings.len(), 1, "{again:?}");
    assert_eq!(
        warnings[0].as_str(),
        "warning: the install manifest is damaged; edited files are treated as legacy"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
