//! Checks of the host tools: tmux, the opencode and Claude Code programs and whether the a2a MCP server is registered
//! in their config files. Programs are only looked up on `PATH`; the one that runs is `<program> --version`, without a
//! shell, with a time limit and with its output sanitised and cut. Config files are only read, and only the presence
//! of the `a2a` entry is reported, never another server, an `env` block or a token.
use super::{Check, Env, Status};
use serde_json::Value;
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long `<program> --version` may run before it is killed.
const VERSION_TIMEOUT: Duration = Duration::from_secs(3);
const VERSION_POLL: Duration = Duration::from_millis(20);
/// A version line is cut to this many characters.
const VERSION_MAX_CHARS: usize = 60;
/// At most this many bytes of a version command's output are read.
const VERSION_MAX_BYTES: u64 = 4_096;
/// A config file larger than this is not read (a real one is far smaller).
pub(super) const CONFIG_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Why a file could not be turned into JSON; the wording never includes the file's text or the system's error.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadFail {
    Missing,
    Unreadable,
    TooLarge,
    Invalid,
}

impl ReadFail {
    pub(super) fn reason(&self) -> &'static str {
        match self {
            ReadFail::Missing => "not installed",
            ReadFail::Unreadable => "the file cannot be read",
            ReadFail::TooLarge => "the file is too large to check",
            ReadFail::Invalid => "the file is not valid JSON",
        }
    }
}

/// The file's text, size-capped. A missing file and one that cannot be read are told apart; nothing is created.
pub(super) fn read_text(path: &Path, cap: u64) -> Result<String, ReadFail> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ReadFail::Missing),
        Err(_) => return Err(ReadFail::Unreadable),
    };
    if !meta.is_file() {
        return Err(ReadFail::Unreadable);
    }
    if meta.len() > cap {
        return Err(ReadFail::TooLarge);
    }
    std::fs::read_to_string(path).map_err(|_| ReadFail::Unreadable)
}

/// The JSON of `path`; `jsonc` first drops comments and trailing commas (opencode's config allows them).
pub(super) fn read_json(path: &Path, jsonc: bool) -> Result<Value, ReadFail> {
    let text = read_text(path, CONFIG_MAX_BYTES)?;
    let text = if jsonc {
        crate::model_guard::strip_jsonc(&text)
    } else {
        text
    };
    serde_json::from_str(&text).map_err(|_| ReadFail::Invalid)
}

/// The first executable called `name` in `path_var`, the way a shell would find it.
pub(super) fn resolve(path_var: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

#[derive(Debug, PartialEq, Eq)]
enum Version {
    Text(String),
    Failed,
    TimedOut,
    NotStarted,
}

/// Drop ANSI escape sequences and control characters, keep the first non-empty line, cut it.
fn clean_version(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&next) {
                    break;
                }
            }
        }
    }
    plain
        .lines()
        .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
        .map(|line| line.trim().to_string())
        .find(|line| !line.is_empty())
        .map_or_else(String::new, |line| {
            line.chars().take(VERSION_MAX_CHARS).collect()
        })
}

/// Run `<bin> --version`: no shell, no input, stderr dropped, killed after `VERSION_TIMEOUT`.
fn probe_version(bin: &Path) -> Version {
    let spawned = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return Version::NotStarted;
    };
    let (send, receive) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.take(VERSION_MAX_BYTES).read_to_end(&mut buf);
            let _ = send.send(buf);
        });
    }
    let deadline = Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let out = receive.recv_timeout(VERSION_POLL * 10).unwrap_or_default();
                return Version::Text(clean_version(&out));
            }
            Ok(Some(_)) | Err(_) => return Version::Failed,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Version::TimedOut;
            }
            Ok(None) => std::thread::sleep(VERSION_POLL),
        }
    }
}

pub fn all(env: &Env) -> Vec<Check> {
    vec![
        tmux(env),
        cli(env, "opencode-cli", "opencode CLI", "opencode"),
        mcp(
            "opencode-mcp",
            "opencode MCP",
            &env.host.opencode_root.join("opencode.jsonc"),
            true,
            "/mcp/servers/a2a",
        ),
        cli(env, "claude-cli", "Claude Code CLI", "claude"),
        mcp(
            "claude-mcp",
            "Claude Code MCP",
            &env.host.claude_mcp_file,
            false,
            "/mcpServers/a2a",
        ),
    ]
}

/// Whether anything installed here needs tmux: the opencode agents or the Claude orchestrator.
fn tmux_needed(env: &Env) -> bool {
    env.host.opencode_agents.is_dir()
        || env
            .host
            .claude_root
            .join("agents/orchestrator.md")
            .is_file()
}

/// tmux is only looked up on `PATH`, never started and never asked about a session.
fn tmux(env: &Env) -> Check {
    const ID: &str = "tmux";
    const NAME: &str = "tmux";
    if resolve(env.host.path_var.as_deref(), "tmux").is_some() {
        return Check::new(ID, NAME, Status::Pass, "tmux found on PATH");
    }
    if tmux_needed(env) {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            "tmux is not on PATH; `oc` tabs and waking Claude Code panes need it (e.g. `brew install tmux`)",
        );
    }
    Check::new(
        ID,
        NAME,
        Status::Pass,
        "tmux not found, and nothing installed needs it",
    )
}

fn cli(env: &Env, id: &'static str, name: &'static str, program: &str) -> Check {
    let Some(bin) = resolve(env.host.path_var.as_deref(), program) else {
        return Check::new(id, name, Status::Warn, format!("{program} is not on PATH"));
    };
    match probe_version(&bin) {
        Version::Text(text) if text.is_empty() => Check::new(
            id,
            name,
            Status::Pass,
            format!("{program} found; --version printed nothing"),
        ),
        Version::Text(text) => Check::new(id, name, Status::Pass, format!("version: {text}")),
        Version::TimedOut => Check::new(
            id,
            name,
            Status::Warn,
            format!(
                "{program} --version timed out after {} s",
                VERSION_TIMEOUT.as_secs()
            ),
        ),
        Version::Failed => Check::new(
            id,
            name,
            Status::Warn,
            format!("{program} is on PATH but --version failed"),
        ),
        Version::NotStarted => Check::new(
            id,
            name,
            Status::Warn,
            format!("{program} is on PATH but could not be started"),
        ),
    }
}

/// Whether `pointer` (the `a2a` server entry) exists in the config file; nothing else of the file is reported.
fn mcp(id: &'static str, name: &'static str, file: &Path, jsonc: bool, pointer: &str) -> Check {
    match read_json(file, jsonc) {
        Ok(value) if value.pointer(pointer).is_some() => {
            Check::new(id, name, Status::Pass, "the a2a MCP server is registered")
        }
        Ok(_) => Check::new(
            id,
            name,
            Status::Warn,
            "the a2a MCP server is not registered (run `codetypera2a init`)",
        ),
        Err(fail) => Check::new(id, name, Status::Warn, fail.reason()),
    }
}
