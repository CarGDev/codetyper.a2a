//! Pins what plain `init` writes into the MCP configs (opencode.jsonc and ~/.claude.json) for an empty config, a
//! config with another server and a user-edited `a2a` entry, and proves `init --diff` leaves the whole tree alone.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_codetypera2a");

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-golden-{name}-{}", std::process::id()));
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

    fn run(&self, runtime_home: bool, args: &[&str]) -> (i32, String) {
        let mut cmd = Command::new(BIN);
        cmd.args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("A2A_DB", self.root.join("hub.db"))
            .env("A2A_NO_LINK", "1")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("CLAUDE_BIN", self.root.join("bin/claude"))
            .env("OPENCODE_CONFIG_DIR", self.root.join("oc"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("cl"))
            .stdin(Stdio::null());
        if runtime_home {
            cmd.env("CODETYPERA2A_HOME", self.root.join("rt"));
        }
        let out = cmd.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    fn init(&self, target: &str) {
        let (code, text) = self.run(
            true,
            &["init", target, "--no-models", "--no-link", "--no-ollama"],
        );
        assert_eq!(code, 0, "{text}");
    }

    fn written(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }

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
                } else {
                    out.insert(
                        path.clone(),
                        format!(
                            "file {mode:o} {:?}",
                            std::fs::read(&path).unwrap_or_default()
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

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap() + "\n"
}

/// The companions as opencode's config gets them (no `engram` on this PATH, so its bare name).
fn oc_companions() -> Value {
    json!({
        "codegraph": { "type": "local", "command": ["codegraph", "serve", "--mcp"], "codemode": false },
        "context7": { "type": "remote", "url": "https://mcp.context7.com/mcp" },
        "engram": { "type": "local", "command": ["engram", "mcp", "--tools=agent"] },
        "playwright": { "type": "local", "command": ["npx", "-y", "@playwright/mcp@latest"] }
    })
}

fn oc_expected(servers: Value) -> String {
    pretty(&json!({
        "$schema": "https://opencode.ai/config.json",
        "mcp": { "servers": servers },
        "default_agent": "orchestrator"
    }))
}

/// `first`'s keys, then `rest`'s: the order init leaves them in (what was already there, `a2a`, then the companions).
fn ordered(first: Value, rest: Value) -> Value {
    let mut out = first.as_object().unwrap().clone();
    out.extend(rest.as_object().unwrap().clone());
    Value::Object(out)
}

#[test]
fn opencode_registration_for_an_empty_config() {
    let rig = Rig::new("oc-empty");
    rig.init("--opencode");
    let a2a = json!({ "type": "local", "command": [BIN, "hub"], "codemode": false });
    let servers = ordered(json!({ "a2a": a2a }), oc_companions());
    assert_eq!(rig.written("oc/opencode.jsonc"), oc_expected(servers));
}

#[test]
fn opencode_registration_keeps_another_server_and_a_user_edited_a2a_entry() {
    let rig = Rig::new("oc-other");
    std::fs::create_dir_all(rig.root.join("oc")).unwrap();
    let mine = json!({ "type": "local", "command": ["/usr/bin/true", "hub"], "codemode": true, "custom": 1 });
    let seed = json!({ "mcp": { "servers": { "mine": { "type": "local", "command": ["/bin/true"] }, "a2a": mine } } });
    std::fs::write(rig.root.join("oc/opencode.jsonc"), seed.to_string()).unwrap();
    rig.init("--opencode");
    let want = json!({
        "mcp": { "servers": ordered(json!({
            "mine": { "type": "local", "command": ["/bin/true"] },
            "a2a": { "type": "local", "command": ["/usr/bin/true", "hub"], "codemode": true, "custom": 1 }
        }), oc_companions()) },
        "default_agent": "orchestrator"
    });
    assert_eq!(rig.written("oc/opencode.jsonc"), pretty(&want));
}

#[test]
fn opencode_registration_repairs_a_dead_a2a_path_and_keeps_its_other_keys() {
    let rig = Rig::new("oc-dead");
    std::fs::create_dir_all(rig.root.join("oc")).unwrap();
    let dead = json!({ "mcp": { "servers": { "a2a": { "type": "local", "command": ["/nonexistent/x", "hub"], "custom": 2 } } } });
    std::fs::write(rig.root.join("oc/opencode.jsonc"), dead.to_string()).unwrap();
    rig.init("--opencode");
    let a2a = json!({ "type": "local", "command": [BIN, "hub"], "custom": 2 });
    let want = json!({ "mcp": { "servers": ordered(json!({ "a2a": a2a }), oc_companions()) }, "default_agent": "orchestrator" });
    assert_eq!(rig.written("oc/opencode.jsonc"), pretty(&want));
}

fn cl_companions() -> Value {
    json!({
        "codegraph": { "type": "stdio", "command": "codegraph", "args": ["serve", "--mcp"], "env": {} },
        "context7": { "type": "http", "url": "https://mcp.context7.com/mcp" },
        "engram": { "type": "stdio", "command": "engram", "args": ["mcp", "--tools=agent"], "env": {} },
        "playwright": { "type": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "env": {} }
    })
}

fn cl_a2a() -> Value {
    json!({ "type": "stdio", "command": BIN, "args": ["hub"], "env": { "A2A_RUNTIME": "claude" } })
}

#[test]
fn claude_registration_for_an_empty_config() {
    let rig = Rig::new("cl-empty");
    rig.init("--claude");
    let want = json!({ "mcpServers": ordered(json!({ "a2a": cl_a2a() }), cl_companions()) });
    assert_eq!(rig.written("cl/.claude.json"), pretty(&want));
}

#[test]
fn claude_registration_keeps_another_server_and_a_user_edited_a2a_command() {
    let rig = Rig::new("cl-other");
    std::fs::create_dir_all(rig.root.join("cl")).unwrap();
    let seed = json!({ "theme": "dark", "mcpServers": {
        "mine": { "type": "stdio", "command": "/bin/true", "args": [], "env": {} },
        "a2a": { "type": "stdio", "command": "/usr/bin/true", "args": ["hub", "--x"], "env": {} } } });
    std::fs::write(rig.root.join("cl/.claude.json"), seed.to_string()).unwrap();
    rig.init("--claude");
    let a2a = json!({ "type": "stdio", "command": "/usr/bin/true", "args": ["hub", "--x"], "env": { "A2A_RUNTIME": "claude" } });
    let servers = ordered(
        json!({ "mine": { "type": "stdio", "command": "/bin/true", "args": [], "env": {} }, "a2a": a2a }),
        cl_companions(),
    );
    let want = json!({ "theme": "dark", "mcpServers": servers });
    assert_eq!(rig.written("cl/.claude.json"), pretty(&want));
}

#[test]
fn diff_leaves_the_whole_tree_alone_including_the_runtime_home() {
    let rig = Rig::new("tree");
    std::fs::create_dir_all(rig.root.join("ws")).unwrap();
    let before = rig.tree();
    let ws = rig.root.join("ws").display().to_string();
    for runtime_home in [true, false] {
        for args in [
            vec!["init", "--diff"],
            vec!["init", "--diff", "--opencode", "--claude"],
            vec!["init", "--diff", "--vscode", "--workspace", ws.as_str()],
        ] {
            let (code, text) = rig.run(runtime_home, &args);
            assert_eq!(code, 0, "{args:?}: {text}");
            assert_eq!(rig.tree(), before, "{args:?} runtime_home={runtime_home}");
        }
    }
    assert!(!rig.root.join("rt").exists() && !rig.root.join("home/.codetypera2a").exists());
}
