//! `init --vscode` and `uninstall --vscode` through the real binary, with a temp HOME and a temp workspace only.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const SECRET: &str = "sk-live-SECRET-env-value";

struct Rig {
    root: PathBuf,
    home: PathBuf,
    ws: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-initvsc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        let root = root.canonicalize().unwrap();
        Rig {
            home: root.join("home"),
            ws: root.join("ws"),
            root,
        }
    }

    /// (exit code, stdout, stderr). Never reaches a real home, tmux or opencode.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
            .args(args)
            .env("HOME", &self.home)
            .env("A2A_DB", self.root.join("hub.db"))
            .env("SOME_API_KEY", SECRET)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("TMUX")
            .current_dir(&self.ws)
            .output()
            .expect("run");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn init(&self, extra: &[&str]) -> (i32, String, String) {
        let ws = self.ws.display().to_string();
        let mut args = vec!["init", "--vscode", "--workspace", ws.as_str()];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn uninstall(&self, extra: &[&str]) -> (i32, String, String) {
        let ws = self.ws.display().to_string();
        let mut args = vec!["uninstall", "--vscode", "--workspace", ws.as_str()];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        use std::os::unix::fs::PermissionsExt;
        // every entry counts: folders (so an empty .github or .copilot shows) and modes, not only file contents
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                let meta = std::fs::symlink_metadata(&p).unwrap();
                let mode = meta.permissions().mode() & 0o777;
                if meta.is_dir() {
                    out.insert(p.clone(), format!("dir {mode:o}").into_bytes());
                    walk(&p, out);
                } else {
                    let mut entry = format!("file {mode:o}\n").into_bytes();
                    entry.extend(std::fs::read(&p).unwrap_or_default());
                    out.insert(p.clone(), entry);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &mut out);
        out
    }

    fn mcp(&self) -> PathBuf {
        self.home.join(".copilot/mcp-config.json")
    }

    fn agent(&self, name: &str) -> PathBuf {
        self.ws.join(format!(".github/agents/{name}.agent.md"))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_default_is_a_dry_run_that_writes_nothing() {
    let rig = Rig::new("dry");
    let before = rig.snapshot();
    let (code, out, _) = rig.init(&[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(rig.snapshot(), before);
    assert!(out.contains("dry run") && out.contains("--yes"), "{out}");
    assert!(out.contains(".github/agents/build.agent.md"), "{out}");
    assert!(
        out.contains("~/.copilot/mcp-config.json") && out.contains("outside the workspace"),
        "{out}"
    );
    assert!(out.contains("poll") && out.contains("trust"), "{out}");
}

#[test]
fn yes_writes_agents_and_the_user_mcp_file_and_a_second_run_writes_nothing() {
    let rig = Rig::new("yes");
    let (code, out, _) = rig.init(&["--yes"]);
    assert_eq!(code, 0, "{out}");
    assert!(rig.agent("build").is_file() && rig.agent("orchestrator").is_file());
    let mcp = std::fs::read_to_string(rig.mcp()).unwrap();
    assert!(mcp.contains("\"a2a\"") && !mcp.contains('*'), "{mcp}");
    let after = rig.snapshot();
    let (code, out, _) = rig.init(&["--yes"]);
    assert_eq!(code, 0);
    assert!(out.contains("wrote 0"), "{out}");
    assert_eq!(rig.snapshot(), after);
}

#[test]
fn vscode_alone_never_touches_opencode_or_claude_and_prints_no_secret() {
    let rig = Rig::new("alone");
    let (code, out, err) = rig.init(&["--yes"]);
    assert_eq!(code, 0);
    assert!(!rig.home.join(".config/opencode").exists() && !rig.home.join(".claude").exists());
    assert!(!rig.home.join(".claude.json").exists());
    for text in [&out, &err, &std::fs::read_to_string(rig.mcp()).unwrap()] {
        assert!(
            !text.contains(SECRET) && !text.contains("sk-live"),
            "{text}"
        );
    }
}

#[test]
fn the_workspace_mcp_file_prints_the_setting_note_and_leaves_the_user_file_alone() {
    let rig = Rig::new("wsmcp");
    let (code, out, _) = rig.init(&["--mcp-workspace", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert!(rig.ws.join(".mcp.json").is_file() && !rig.mcp().exists());
    assert!(
        out.contains("chat.mcp.workspaceRootConfig.enabled"),
        "{out}"
    );
}

#[test]
fn an_invalid_mcp_file_is_refused_with_exit_1_and_the_agents_still_report() {
    let rig = Rig::new("invalid");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), "{ not json").unwrap();
    let (code, out, _) = rig.init(&["--yes"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(std::fs::read_to_string(rig.mcp()).unwrap(), "{ not json");
    assert!(
        out.contains("refused") && rig.agent("build").is_file(),
        "{out}"
    );
}

#[test]
fn usage_errors_exit_2_and_a_bad_workspace_exits_1() {
    let rig = Rig::new("usage");
    assert_eq!(rig.init(&["--bogus"]).0, 2);
    assert_eq!(rig.init(&["--mcp-user", "--mcp-workspace"]).0, 2);
    let (code, _, err) = rig.run(&[
        "init",
        "--vscode",
        "--workspace",
        "/definitely/not/a/folder",
    ]);
    assert_eq!(code, 1, "{err}");
}

#[test]
fn uninstall_is_a_dry_run_by_default_and_removes_only_what_is_ours_and_unchanged() {
    let rig = Rig::new("uninstall");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), r#"{"mcpServers":{"mine":{"command":"x"}}}"#).unwrap();
    assert_eq!(rig.init(&["--yes"]).0, 0);
    std::fs::write(rig.agent("plan"), "my own plan agent").unwrap();
    let before = rig.snapshot();
    let (code, out, _) = rig.uninstall(&[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(rig.snapshot(), before, "dry run");
    assert!(
        out.contains("would remove") && out.contains("--yes"),
        "{out}"
    );
    let (code, out, _) = rig.uninstall(&["--yes"]);
    assert_eq!(code, 0, "{out}");
    assert!(!rig.agent("build").exists());
    assert_eq!(
        std::fs::read_to_string(rig.agent("plan")).unwrap(),
        "my own plan agent"
    );
    assert!(
        out.contains("kept") && out.contains("plan.agent.md"),
        "{out}"
    );
    let mcp = std::fs::read_to_string(rig.mcp()).unwrap();
    assert!(
        mcp.contains("\"mine\"") && !mcp.contains("\"a2a\""),
        "{mcp}"
    );
}

#[test]
fn an_a2a_entry_the_user_changed_is_kept() {
    let rig = Rig::new("entry");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let text = std::fs::read_to_string(rig.mcp())
        .unwrap()
        .replace("\"hub\"", "\"hub\", \"--mine\"");
    std::fs::write(rig.mcp(), &text).unwrap();
    let (code, out, _) = rig.uninstall(&["--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(rig.mcp()).unwrap(), text);
    assert!(out.contains("not exactly"), "{out}");
}

#[test]
fn help_lists_the_vscode_flags() {
    let rig = Rig::new("help");
    let (_, out, _) = rig.run(&["help"]);
    for needle in ["--vscode", "--workspace", "--mcp-workspace", "--mcp-user"] {
        assert!(out.contains(needle), "help lacks {needle}");
    }
}

#[test]
fn vscode_cannot_be_combined_with_other_targets_and_nothing_is_written_anywhere() {
    for other in ["--opencode", "--claude", "--all"] {
        let rig = Rig::new("combined");
        let before = rig.snapshot();
        let (code, out, err) = rig.init(&[other, "--yes"]);
        assert_eq!(code, 2, "{other}: {out}{err}");
        assert!(
            err.contains("on its own") && err.contains("dry run unless --yes"),
            "{err}"
        );
        assert_eq!(rig.snapshot(), before, "{other}: nothing may be written");
        assert!(!rig.home.join(".config/opencode").exists() && !rig.home.join(".claude").exists());
    }
}

#[test]
fn a_usage_error_never_lets_another_target_run() {
    let rig = Rig::new("usage-first");
    let before = rig.snapshot();
    for extra in [&["--bogus", "--claude"][..], &["--shell"], &["--dir", "x"]] {
        assert_eq!(rig.init(extra).0, 2, "{extra:?}");
    }
    assert_eq!(rig.snapshot(), before);
}

#[test]
fn uninstall_with_a_damaged_manifest_keeps_everything_and_exits_1() {
    let rig = Rig::new("damaged");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    std::fs::write(
        rig.ws.join(".github/.a2a-manifest.json"),
        "{ \"files\": {\"agents/bu",
    )
    .unwrap();
    let before = rig.snapshot();
    for extra in [&[][..], &["--yes"]] {
        let (code, out, err) = rig.uninstall(extra);
        assert_eq!(code, 1, "{out}{err}");
        assert!(
            err.contains("manifest is damaged") && err.contains("nothing removed"),
            "{err}"
        );
        assert_eq!(rig.snapshot(), before, "{extra:?}");
    }
}

#[cfg(unix)]
#[test]
fn uninstall_never_writes_or_deletes_through_a_symlinked_folder() {
    // a symlinked .github: the agent files and the manifest behind it stay as they are
    let rig = Rig::new("link-github");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let real = rig.root.join("real-github");
    std::fs::rename(rig.ws.join(".github"), &real).unwrap();
    std::os::unix::fs::symlink(&real, rig.ws.join(".github")).unwrap();
    let before: BTreeMap<_, _> = rig
        .snapshot()
        .into_iter()
        .filter(|(p, _)| p.starts_with(&real))
        .collect();
    let (code, out, err) = rig.uninstall(&["--yes"]);
    assert!(
        out.contains("refused") || err.contains("refused"),
        "{out}{err}"
    );
    let after: BTreeMap<_, _> = rig
        .snapshot()
        .into_iter()
        .filter(|(p, _)| p.starts_with(&real))
        .collect();
    assert_eq!(after, before, "code {code}: {out}{err}");
    assert!(
        std::fs::symlink_metadata(rig.ws.join(".github"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // a symlinked .github/agents
    let rig = Rig::new("link-agents");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let real = rig.root.join("real-agents");
    std::fs::rename(rig.ws.join(".github/agents"), &real).unwrap();
    std::os::unix::fs::symlink(&real, rig.ws.join(".github/agents")).unwrap();
    let before: BTreeMap<_, _> = rig
        .snapshot()
        .into_iter()
        .filter(|(p, _)| p.starts_with(&real))
        .collect();
    let (code, out, err) = rig.uninstall(&["--yes"]);
    let after: BTreeMap<_, _> = rig
        .snapshot()
        .into_iter()
        .filter(|(p, _)| p.starts_with(&real))
        .collect();
    assert_eq!(after, before);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("refused"), "{out}{err}");

    // a symlinked ~/.copilot: the MCP file behind it is not rewritten
    let rig = Rig::new("link-copilot");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let real = rig.root.join("real-copilot");
    std::fs::rename(rig.home.join(".copilot"), &real).unwrap();
    std::os::unix::fs::symlink(&real, rig.home.join(".copilot")).unwrap();
    let before = std::fs::read(real.join("mcp-config.json")).unwrap();
    let (code, out, err) = rig.uninstall(&["--yes"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        std::fs::read(real.join("mcp-config.json")).unwrap(),
        before,
        "{out}{err}"
    );
    assert!(
        out.contains("refused") || err.contains("refused"),
        "{out}{err}"
    );
    assert!(!rig.agent("build").exists(), "the other items still go on");
}

#[test]
fn uninstall_refuses_an_mcp_file_that_repeats_a_key() {
    let rig = Rig::new("dupkey");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(rig.mcp()).unwrap()).unwrap();
    let ours = value["mcpServers"]["a2a"].to_string();
    let text = format!("{{\"mcpServers\":{{\"a2a\":{{\"type\":\"old\"}},\"a2a\":{ours}}}}}");
    std::fs::write(rig.mcp(), &text).unwrap();
    let (code, out, err) = rig.uninstall(&["--yes"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        std::fs::read_to_string(rig.mcp()).unwrap(),
        text,
        "left exactly as it was"
    );
    assert!(out.contains("kept the a2a entry"), "{out}");
}

#[test]
fn a_filesystem_root_the_home_folder_and_a_repeated_workspace_are_refused() {
    let rig = Rig::new("workspace");
    let before = rig.snapshot();
    let home = rig.home.display().to_string();
    for bad in ["/", home.as_str()] {
        let (code, _, err) = rig.run(&["init", "--vscode", "--workspace", bad, "--yes"]);
        assert_eq!(code, 1, "{bad}: {err}");
        assert!(err.contains("workspace"), "{err}");
        let (code, _, _) = rig.run(&["uninstall", "--vscode", "--workspace", bad, "--yes"]);
        assert_eq!(code, 1, "{bad}");
    }
    std::fs::create_dir_all(rig.home.join(".git")).unwrap();
    let (code, _, _) = rig.run(&["init", "--vscode", "--workspace", &home, "--yes"]);
    assert_eq!(
        code, 1,
        "the home folder stays refused even when it is a git repository"
    );
    let ws = rig.ws.display().to_string();
    let (code, _, err) = rig.run(&["init", "--vscode", "--workspace", &ws, "--workspace", &ws]);
    assert_eq!(code, 2, "{err}");
    std::fs::remove_dir_all(rig.home.join(".git")).unwrap();
    assert_eq!(rig.snapshot(), before);
}

#[test]
fn install_tightens_a_wide_user_file_and_uninstall_keeps_its_0600_mode() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let rig = Rig::new("modes");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(rig.init(&["--yes"]).0, 0);
    assert_eq!(mode(&rig.mcp()), 0o600, "init tightens 0644 to 0600");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(rig.mcp()).unwrap()).unwrap();
    value["mcpServers"]["mine"] = serde_json::json!({ "command": "x" });
    std::fs::write(rig.mcp(), value.to_string()).unwrap();
    assert_eq!(rig.uninstall(&["--yes"]).0, 0);
    let text = std::fs::read_to_string(rig.mcp()).unwrap();
    assert!(text.contains("mine") && !text.contains("a2a"), "{text}");
    assert_eq!(mode(&rig.mcp()), 0o600, "the rewritten file keeps 0600");
}

#[test]
fn a_symlinked_manifest_is_refused_with_exit_1_and_nothing_is_removed() {
    let rig = Rig::new("manifest-link");
    assert_eq!(rig.init(&["--yes"]).0, 0);
    let manifest = rig.ws.join(".github/.a2a-manifest.json");
    let real = rig.root.join("real-manifest.json");
    std::fs::rename(&manifest, &real).unwrap();
    std::os::unix::fs::symlink(&real, &manifest).unwrap();
    let before = rig.snapshot();
    for extra in [&[][..], &["--yes"][..]] {
        let (code, out, err) = rig.uninstall(extra);
        assert_eq!(code, 1, "{out}{err}");
        assert!(
            err.contains("refused") && err.contains("nothing was removed"),
            "{err}"
        );
        assert_eq!(rig.snapshot(), before);
    }
}

#[test]
fn a_repeated_vscode_flag_exits_2_and_writes_nothing() {
    let rig = Rig::new("twice");
    let before = rig.snapshot();
    let ws = rig.ws.display().to_string();
    let (code, _, err) = rig.run(&["init", "--vscode", "--vscode", "--workspace", &ws, "--yes"]);
    assert_eq!(code, 2, "{err}");
    assert_eq!(rig.snapshot(), before);
}
