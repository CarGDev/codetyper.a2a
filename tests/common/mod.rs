//! Fixtures shared by several integration-test crates; each crate uses only some of them.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub const BIN: &str = env!("CARGO_BIN_EXE_codetypera2a");

pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    /// `with_claude` / `with_opencode`: which fake tools are on PATH (and so "detected").
    pub fn new(name: &str, with_claude: bool, with_opencode: bool) -> Sandbox {
        let root = std::env::temp_dir().join(format!("a2a-init-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        let script = |name: &str, body: String| {
            let path = root.join("bin").join(name);
            std::fs::write(&path, body).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let log = root.join("claude-calls.log");
        let claude = format!(
            "#!/bin/sh\necho \"$*\" >> {}\ncase \"$*\" in *list*) echo '[]';; *) echo ok;; esac\n",
            log.display()
        );
        with_claude.then(|| script("claude", claude));
        with_opencode.then(|| script("opencode", "#!/bin/sh\nexit 0\n".into()));
        Sandbox { root }
    }

    /// Run `init <args>` with its own Claude and opencode config dirs.
    pub fn init(&self, config: &str, args: &[&str]) -> std::process::Output {
        Command::new(BIN)
            .arg("init")
            .args(args)
            .args(["--no-models", "--no-link"])
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("CLAUDE_BIN", self.root.join("bin/claude"))
            .env("CLAUDE_CONFIG_DIR", self.root.join(config).join("claude"))
            .env(
                "OPENCODE_CONFIG_DIR",
                self.root.join(config).join("opencode"),
            )
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    pub fn claude_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("claude-calls.log")).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-cleanup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/opencode")).unwrap();
    std::fs::write(dir.join(".zshrc"), "export KEEP=1\n").unwrap();
    std::fs::write(
        dir.join(".config/opencode/opencode.jsonc"),
        "// mine\n{ \"model\": \"x\", }\n",
    )
    .unwrap();
    dir
}

/// Runs the binary with nothing inherited but what a clean machine has: the real temp dir, `OLLAMA_HOST`,
/// every `A2A_*` and config override stay out, and `TMPDIR` points inside the sandbox.
pub fn run(home: &Path, args: &[&str]) -> Output {
    let tmp = home.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    Command::new(BIN)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("SHELL", "/bin/zsh")
        .env("OPENCODE_BIN", "/usr/bin/false")
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", &tmp)
        // init (also run by `reinstall`) must not put an `oc` link next to the test binary, outside the sandbox
        .env("A2A_NO_LINK", "1")
        .output()
        .unwrap()
}

/// What `oc` next to the test binary looks like now (`None` when absent): compared before and after a run.
pub fn oc_link_state() -> Option<(bool, Option<std::time::SystemTime>)> {
    let link = Path::new(BIN).parent()?.join("oc");
    let meta = std::fs::symlink_metadata(link).ok()?;
    Some((meta.file_type().is_symlink(), meta.modified().ok()))
}

pub fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Make `command` start from an EMPTY environment, then give it only what a sandboxed run needs: `path` as the whole
/// `PATH`, a throw-away `HOME` and config folders under `dir`, and the temp folder. Call it BEFORE adding the test's own
/// variables (they are added on top). Nothing is inherited: no `CLAUDE_BIN`, `DISPATCH_BACKEND*`, `A2A_CLAUDE_AUTH`,
/// credential file or token from the developer's shell can make a test run a real claude, opencode or tmux.
pub fn isolate<'a>(
    command: &'a mut Command,
    dir: &Path,
    path: impl AsRef<std::ffi::OsStr>,
) -> &'a mut Command {
    command
        .env_clear()
        .env("PATH", path.as_ref())
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("OPENCODE_CONFIG_DIR", dir.join("opencode-config"))
        .env("TMPDIR", std::env::temp_dir())
}

/// On top of `isolate`: tmux, if anything in the child calls it, uses a private socket folder under `dir` and no
/// inherited `TMUX`/`TMUX_PANE`, so a test can never touch the developer's own tmux server. (A test that wants a pane
/// woken sets `TMUX` itself, after this, to its own throw-away server.)
pub fn isolate_tmux<'a>(command: &'a mut Command, dir: &Path) -> &'a mut Command {
    command
        .env("TMUX_TMPDIR", dir.join("tmux"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
}

/// Returns all skill names from templates/skills/ directory
pub fn all_skills() -> Vec<String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let skills_dir = manifest_dir.join("templates/skills");

    match std::fs::read_dir(&skills_dir) {
        Ok(entries) => entries
            .filter_map(|entry| {
                entry.ok().and_then(|e| {
                    let path = e.path();
                    if path.is_dir() {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .map(|s| s.to_string())
                    } else {
                        None
                    }
                })
            })
            .collect(),
        Err(_) => vec![],
    }
}

/// Returns the rdd-review skill path (backward compat constant)
pub const RDD_REVIEW_SKILL: &str = "skills/rdd-review/SKILL.md";

/// Returns all skill paths in the format "skills/<name>/SKILL.md"
pub fn all_skill_paths() -> Vec<String> {
    all_skills()
        .into_iter()
        .map(|name| format!("skills/{}/SKILL.md", name))
        .collect()
}
