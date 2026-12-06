//! `init --diff` through the real binary on a temp HOME, temp config folders and a stub `claude`: it previews, it never
//! writes (not even a folder, a mode or the `oc` link), and what it plans is what a real `init` then writes.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SECRET: &str = "sk-live-planted-SECRET-token";

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-initdiff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let stub = root.join("bin/claude");
        std::fs::write(
            &stub,
            "#!/bin/sh\ncase \"$*\" in *list*) echo '[]';; *) echo ok;; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        Rig {
            root: root.canonicalize().unwrap(),
        }
    }

    fn oc(&self) -> PathBuf {
        self.root.join("oc")
    }

    fn cl(&self) -> PathBuf {
        self.root.join("cl")
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
            .args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("A2A_DB", self.root.join("hub.db"))
            .env("CODETYPERA2A_HOME", self.root.join("rt"))
            .env("A2A_NO_LINK", "1")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("CLAUDE_BIN", self.root.join("bin/claude"))
            .env("OPENCODE_CONFIG_DIR", self.oc())
            .env("CLAUDE_CONFIG_DIR", self.cl())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    fn diff(&self, extra: &[&str]) -> (i32, String) {
        let mut args = vec!["init", "--diff", "--opencode", "--claude"];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn real_init(&self) {
        let (code, text) =
            self.run(&["init", "--opencode", "--claude", "--no-models", "--no-link"]);
        assert_eq!(code, 0, "{text}");
    }

    /// Every entry with its kind and mode, so a new empty folder or a chmod shows.
    fn tree(&self) -> BTreeMap<PathBuf, String> {
        let mut out = BTreeMap::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let mode = meta.permissions().mode() & 0o7777;
                if meta.is_dir() {
                    out.insert(path.clone(), format!("dir {mode:o}"));
                    stack.push(path);
                } else if meta.file_type().is_symlink() {
                    out.insert(path, "symlink".to_string());
                } else {
                    let bytes = std::fs::read(&path).unwrap_or_default();
                    out.insert(
                        path,
                        format!(
                            "file {mode:o} {}",
                            bytes.len() + bytes.iter().map(|b| *b as usize).sum::<usize>()
                        ),
                    );
                }
            }
        }
        out
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// FNV-1a 64 as the install manifest records it.
fn fnv(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

/// `(action, path)` of every item line of a preview.
fn items(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   ") && !l.contains("not previewed"))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            Some((words.next()?.to_string(), words.next()?.to_string()))
        })
        .collect()
}

fn line_of<'a>(text: &'a str, path_end: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(path_end) && l.starts_with("  "))
        .unwrap_or_else(|| panic!("no line for {path_end}:\n{text}"))
}

#[test]
fn on_an_empty_home_it_lists_creates_and_writes_nothing_at_all() {
    let rig = Rig::new("empty");
    let before = rig.tree();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        line_of(&text, "oc/agents/build.md").contains("create"),
        "{text}"
    );
    assert!(
        line_of(&text, "cl/agents/build.md").contains("create"),
        "{text}"
    );
    assert!(
        text.contains("would create") && text.contains("nothing was written"),
        "{text}"
    );
    assert!(
        text.contains("mcp.servers.a2a (added)") && text.contains("mcpServers.a2a (added)"),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|l| l.trim() == "default_agent: (none) -> orchestrator"),
        "{text}"
    );
    assert!(text.contains("not previewed:"), "{text}");
    assert_eq!(rig.tree(), before, "folders, modes or files changed");
    assert!(!rig.oc().exists() && !rig.cl().exists() && !rig.root.join("rt").exists());
}

#[test]
fn after_a_real_init_everything_is_unchanged_and_the_plan_matched_what_was_written() {
    let rig = Rig::new("parity");
    let (_, planned) = rig.diff(&[]);
    let creates: Vec<String> = items(&planned)
        .into_iter()
        .filter(|(a, _)| a == "create")
        .map(|(_, p)| p)
        .collect();
    assert!(creates.len() > 40, "{planned}");
    rig.real_init();
    for path in creates
        .iter()
        .filter(|p| !p.ends_with("opencode.jsonc") && !p.ends_with(".claude.json"))
    {
        assert!(Path::new(path).is_file(), "planned but not written: {path}");
    }
    assert!(
        Path::new(&rig.oc().join("opencode.jsonc")).is_file()
            && rig.cl().join(".claude.json").is_file()
    );
    let before = rig.tree();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        items(&text)
            .iter()
            .all(|(a, p)| a == "unchanged" || p.is_empty()),
        "not idempotent:\n{text}"
    );
    assert!(
        text.contains("would create 0, update 0, keep 0 edited"),
        "{text}"
    );
    assert_eq!(rig.tree(), before);
}

#[test]
fn an_edited_file_is_kept_with_a_capped_diff_and_replaced_with_force() {
    let rig = Rig::new("edited");
    rig.real_init();
    let agent = rig.oc().join("agents/build.md");
    let edited = format!(
        "{}\n{}",
        (0..200)
            .map(|n| format!("my line {n}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "tail"
    );
    std::fs::write(&agent, edited).unwrap();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        line_of(&text, "oc/agents/build.md").contains("keep-edited"),
        "{text}"
    );
    let body: Vec<&str> = text
        .lines()
        .skip_while(|l| !l.contains("oc/agents/build.md"))
        .skip(1)
        .take_while(|l| l.starts_with("      "))
        .collect();
    assert!(
        body.len() <= 41 && body.last().unwrap().contains("more lines"),
        "{}",
        body.len()
    );
    let (_, forced) = rig.diff(&["--force"]);
    assert!(
        line_of(&forced, "oc/agents/build.md").contains("update"),
        "{forced}"
    );
}

#[test]
fn a_stale_claude_file_is_an_update_and_a_legacy_one_too() {
    let rig = Rig::new("stale");
    rig.real_init();
    let old = "an older release";
    std::fs::write(rig.cl().join("agents/build.md"), old).unwrap();
    let manifest = rig.cl().join(".a2a-manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    value["files"]["agents/build.md"] = serde_json::json!(fnv(old.as_bytes()));
    std::fs::write(&manifest, value.to_string()).unwrap();
    std::fs::write(rig.cl().join("agents/brain.md"), "edited by me").unwrap();
    let (_, text) = rig.diff(&[]);
    assert!(
        line_of(&text, "cl/agents/build.md").contains("update"),
        "{text}"
    );
    assert!(
        line_of(&text, "cl/agents/brain.md").contains("keep-edited"),
        "{text}"
    );
}

#[test]
fn config_changes_are_shown_as_key_names_only() {
    let rig = Rig::new("secrets");
    rig.real_init();
    let cfg = rig.oc().join("opencode.jsonc");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    v["default_agent"] = serde_json::json!("brain");
    v["mcp"]["servers"].as_object_mut().unwrap().remove("a2a");
    std::fs::write(&cfg, v.to_string()).unwrap();
    std::fs::remove_file(rig.cl().join(".claude.json")).unwrap();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("default_agent: brain -> orchestrator"),
        "{text}"
    );
    assert!(
        text.contains("mcp.servers.a2a (added)") && text.contains("mcpServers.a2a (added)"),
        "{text}"
    );
}

#[test]
fn an_unreadable_file_a_symlink_and_a_broken_config_are_refused_with_exit_1() {
    let rig = Rig::new("refuse");
    rig.real_init();
    let agent = rig.oc().join("agents/build.md");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o000)).unwrap();
    let link = rig.cl().join("agents/brain.md");
    let real = rig.root.join("real-brain.md");
    std::fs::rename(&link, &real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    std::fs::write(rig.oc().join("opencode.jsonc"), "// comment\n{}").unwrap();
    let before = rig.tree();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 1, "{text}");
    for needle in [
        "oc/agents/build.md",
        "cl/agents/brain.md",
        "oc/opencode.jsonc",
    ] {
        assert!(
            line_of(&text, needle).contains("refuse"),
            "{needle}:\n{text}"
        );
    }
    assert_eq!(rig.tree(), before);
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn usage_errors_exit_2_and_write_nothing() {
    let rig = Rig::new("usage");
    let before = rig.tree();
    for args in [
        &["init", "--diff", "--yes"][..],
        &["init", "--diff", "--bogus"],
        &["init", "--diff", "--tools"],
        &["init", "--diff", "--shell"],
        &["init", "--diff", "--dir"],
        &["init", "--diff", "--vscode", "--opencode"],
    ] {
        let (code, text) = rig.run(args);
        assert_eq!(code, 2, "{args:?}: {text}");
    }
    let (_, text) = rig.run(&["init", "--diff", "--yes"]);
    assert!(text.contains("init --diff never writes"), "{text}");
    assert_eq!(rig.tree(), before);
}

#[test]
fn the_vscode_preview_is_the_engine_plan_and_writes_nothing() {
    let rig = Rig::new("vscode");
    std::fs::create_dir_all(rig.root.join("ws")).unwrap();
    let ws = rig.root.join("ws").display().to_string();
    let before = rig.tree();
    let (code, text) = rig.run(&["init", "--diff", "--vscode", "--workspace", &ws]);
    let (_, plain) = rig.run(&["init", "--vscode", "--workspace", &ws]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("nothing was written") && text.contains(".github/agents/build.agent.md"),
        "{text}"
    );
    assert!(
        plain.lines().all(|l| text.contains(l)),
        "the preview is the dry run of init --vscode"
    );
    assert_eq!(rig.tree(), before);
}

#[test]
fn help_and_the_docs_mention_the_preview() {
    let rig = Rig::new("help");
    let (_, help) = rig.run(&["help"]);
    assert!(help.contains("--diff"), "{help}");
    let read =
        |p: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(p)).unwrap();
    assert!(
        read("README.md").contains("init --diff")
            && read("docs/INSTALL.md").contains("init --diff")
    );
    assert!(
        read("docs/INSTALL.md").contains("no dry run"),
        "plain init still has none"
    );
}

#[test]
fn a_planted_token_in_entries_init_inspects_or_changes_never_reaches_the_output() {
    let rig = Rig::new("planted");
    rig.real_init();
    let cfg = rig.oc().join("opencode.jsonc");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    v["default_agent"] = serde_json::json!(SECRET);
    v["mcp"]["servers"]["a2a"] = serde_json::json!({
        "type": "local", "command": [format!("/nonexistent/{SECRET}"), "hub"], "environment": { "T": SECRET }
    });
    v["mcp"]["servers"]["codegraph"] = serde_json::json!({ "type": "local", "command": [SECRET] });
    std::fs::write(&cfg, v.to_string()).unwrap();
    let claude = rig.cl().join(".claude.json");
    let entry = serde_json::json!({ "mcpServers": { "a2a": {
        "type": "stdio", "command": format!("/nonexistent/{SECRET}"), "args": ["hub"], "env": { "T": SECRET } } } });
    std::fs::write(&claude, entry.to_string()).unwrap();
    let (code, text) = rig.diff(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("default_agent: (other) -> orchestrator"),
        "{text}"
    );
    assert!(text.contains("mcp.servers.a2a (changed)"), "{text}");
    assert!(
        !text.contains(SECRET) && !text.contains("sk-live"),
        "{text}"
    );
}

#[test]
fn text_from_an_edited_file_is_cleaned_before_it_is_printed() {
    let rig = Rig::new("ansi");
    rig.real_init();
    std::fs::write(
        rig.oc().join("agents/build.md"),
        "\u{1b}[31mred\u{7} line\r\nsecond\n",
    )
    .unwrap();
    let (_, text) = rig.diff(&[]);
    assert!(
        !text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "{text:?}"
    );
    assert!(text.contains("\\x1b"), "{text}");
}

#[test]
fn a_difference_only_in_line_endings_says_so() {
    let rig = Rig::new("crlf");
    rig.real_init();
    let agent = rig.oc().join("agents/build.md");
    let crlf = std::fs::read_to_string(&agent)
        .unwrap()
        .replace('\n', "\r\n");
    std::fs::write(&agent, crlf).unwrap();
    let (_, text) = rig.diff(&[]);
    assert!(
        line_of(&text, "oc/agents/build.md").contains("keep-edited"),
        "{text}"
    );
    assert!(
        text.contains("differs only in line endings or the final newline"),
        "{text}"
    );
}

#[test]
fn saved_models_are_applied_before_comparing_so_a_models_run_is_not_an_edit() {
    let rig = Rig::new("models");
    rig.real_init();
    let cfg = rig.oc().join("opencode.jsonc");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    v["agents"] = serde_json::json!({ "build": { "model": "my/saved-model" } });
    std::fs::write(&cfg, v.to_string()).unwrap();
    let agent = rig.oc().join("agents/build.md");
    let text = std::fs::read_to_string(&agent).unwrap();
    let line = text.lines().find(|l| l.starts_with("model:")).unwrap();
    std::fs::write(&agent, text.replacen(line, "model: my/saved-model", 1)).unwrap();
    let (code, out) = rig.diff(&[]);
    assert_eq!(code, 0, "{out}");
    assert!(
        line_of(&out, "oc/agents/build.md").contains("unchanged"),
        "{out}"
    );
}

#[test]
fn what_is_not_previewed_is_listed_exactly() {
    let rig = Rig::new("listed");
    rig.real_init();
    let (_, text) = rig.diff(&[]);
    let listed: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("not previewed: "))
        .collect();
    for needle in [
        "the `oc` link",
        "the shell alias",
        "tool setups",
        "agent models",
        "Ollama providers",
        "skills",
        "<file>.bak-a2a",
        "CLAUDE.md",
        "plugin registration",
        "settings.json keys",
        "the install manifest",
    ] {
        assert!(
            listed.iter().any(|l| l.contains(needle)),
            "{needle}: {listed:?}"
        );
    }
    assert_eq!(listed.len(), 11, "{listed:?}");
}
