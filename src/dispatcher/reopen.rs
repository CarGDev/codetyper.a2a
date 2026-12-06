//! Opening an orchestrator session for a result nobody is listening for. The dispatcher decides (see
//! `pending_flow`); this file only knows how to do it safely: one fixed command as an argument array, never a shell
//! string, a canonical existing folder, no task text and an allow-listed environment without credentials.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What the opened orchestrator is told. Fixed and short: it never carries task text.
const PROMPT: &str = "A2A result is waiting: call a2a_inbox";

/// The only agent a session is reopened for.
pub(super) const REOPENED_AGENT: &str = "orchestrator";

/// How long `oc open-project` waits for the new session to register (`OC_OPEN_PROJECT_WAIT_SECS` in `launcher/oc.rs`;
/// the allow-listed environment never carries an override, so the default is what runs).
pub(super) const OPEN_PROJECT_WAIT_SECS: u64 = 60;

/// How long the opener may run before it is stopped, in ms: its own wait plus time to start the tab. The pending flow
/// waits longer than this before it judges a row (checked at compile time in `reopen_flow`).
pub(super) const OPEN_TIMEOUT_MS: u64 = (OPEN_PROJECT_WAIT_SECS + 15) * 1000;

const OPEN_TIMEOUT: Duration = Duration::from_millis(OPEN_TIMEOUT_MS);

/// Environment variables the opener may see. Everything else, credentials included, is dropped.
const ENV_ALLOWED: [&str; 16] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMUX",
    "TMUX_PANE",
    "OPENCODE_BIN",
    "OPENCODE_CONFIG_DIR",
    "A2A_DB",
    "A2A_TABS",
    "CODETYPERA2A_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// Opens (or brings back) an orchestrator session for a folder. Injected so tests never start a process.
pub(super) trait Reopener {
    fn reopen(&self, dir: &Path, agent: &str, context: &str) -> Result<(), String>;
}

/// `oc open-project <dir> --prompt <fixed text>`, started detached from the dispatcher.
pub(super) struct OpencodeReopener;

/// The program and argument array that reopen `dir`. The caller passes the canonical folder it already resolved (once,
/// for the cap and the opener alike); here it only has to be an existing directory. It is one argument whatever
/// characters it holds.
pub(super) fn reopen_command(exe: &Path, dir: &Path) -> Result<(PathBuf, Vec<OsString>), String> {
    if !dir.is_dir() {
        return Err(format!(
            "folder {} cannot be used: not a directory",
            dir.display()
        ));
    }
    let dir = dir.to_path_buf();
    let mut args: Vec<OsString> = Vec::new();
    // the `oc` name is the launcher itself; the long name needs the subcommand
    if !exe.file_name().is_some_and(|name| name == "oc") {
        args.push("oc".into());
    }
    args.extend([
        "open-project".into(),
        dir.into_os_string(),
        "--prompt".into(),
        PROMPT.into(),
    ]);
    Ok((exe.to_path_buf(), args))
}

impl Reopener for OpencodeReopener {
    fn reopen(&self, dir: &Path, agent: &str, _context: &str) -> Result<(), String> {
        if agent != REOPENED_AGENT {
            return Err(format!("sessions are only reopened for {REOPENED_AGENT}"));
        }
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let (program, args) = reopen_command(&exe, dir)?;
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(
                ENV_ALLOWED
                    .iter()
                    .filter_map(|name| std::env::var_os(name).map(|value| (*name, value))),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("could not start the opener: {err}"))?;
        // Not awaited by the tick: a thread reaps it and stops it if it hangs.
        std::thread::spawn(move || {
            let started = Instant::now();
            while started.elapsed() < OPEN_TIMEOUT {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        Ok(())
    }
}

/// `DISPATCH_REOPEN=0` is the only value that turns reopening off.
pub(super) fn reopen_enabled_from(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// Why a row must not be reopened, when the facts already say so; `None` = nothing stands in the way.
pub(super) fn veto_for(requester: &str, backend: &str, enabled: bool) -> Option<String> {
    if !enabled {
        return Some("reopen disabled".to_string());
    }
    if requester != REOPENED_AGENT {
        return Some(format!("reopen is only for the {REOPENED_AGENT}"));
    }
    if backend != "opencode" {
        return Some(format!("reopen not available for {backend}"));
    }
    None
}

/// Stands in for the opener where a test must never reach a real one.
#[cfg(test)]
pub(super) struct NoReopener;

#[cfg(test)]
impl Reopener for NoReopener {
    fn reopen(&self, _dir: &Path, _agent: &str, _context: &str) -> Result<(), String> {
        Err("a test reached the real reopener".to_string())
    }
}
