//! Claude Code backend: every wake is one headless `claude -p` turn.
//!
//!  - the first wake of an agent in a project creates a session id (a UUID, registered with
//!    `sessions.backend = 'claude'`) and runs `claude -p <prompt> --agent <name> --session-id <id>`;
//!    every later wake runs `--resume <id>`, so the agent keeps its conversation like an opencode tab
//!  - the turn runs in the folder the session was registered under (Claude Code looks sessions up by
//!    folder); the task's own folder is added with `--add-dir` when it is a sub-folder
//!  - headless turns cannot ask for permission, so `--allowedTools` is built from the `tools:` line of
//!    the installed agent file (always with the hub's `mcp__a2a__*`, and with the entries a stale file lacks, see
//!    `claude_permissions`) and passed on every turn, `--resume` included; a refused tool is named in the failure
//!  - a turn is a child process in its own process group, tracked in `<db>.claude-runs/<session>.pid`
//!    (busy = the pid is alive; `oc cancel` signals the group from another process); its stream-json
//!    output goes to `<session>.log`, which the agent's tmux window follows (`oc follow`, opened by
//!    `request_tab` through `claude_tab`, off with `DISPATCH_AUTO_OPEN=0`); closing the window never touches the turn
//!  - a non-zero exit or an `is_error` result is kept in memory and reported by `failure_since`, which
//!    feeds the dispatcher's existing `agent_error:` path; a spawn error goes through `delivery_failed`
//!  - `usage` stays `None`: the transcript ingester (`launcher/claude_usage.rs`) already counts every turn in
//!    `oc stats`; a turn's result event is only kept as a `claude_turn` event of its task (`claude_usage_capture`)
//!  - each turn also gets `--strict-mcp-config` with the agent's own minimal servers and `--max-turns`
//!    (`claude_flags`, `claude_mcp`); an assignee wake runs in a conversation of its own per task
//!    (`claude_task_session`), the requester keeps its single resumed session
//!  - the requester is never woken through this backend unless it is a registered headless session: an
//!    interactive Claude Code session cannot be injected into; it sees results through the
//!    `UserPromptSubmit` hook and the status line (`oc statusline`)
//!
//! Binary: `CLAUDE_BIN` (default `claude`).
use super::backend::{Backend, R, SessionState, Style};
pub use super::claude_stream::{follow, follow_command, parse_result};
use super::dispatcher::{first_line, log};
use super::{claude_flags, claude_meta, claude_tab, claude_task_session, claude_usage_capture};
use crate::hub::project::project_root;
use crate::opencode::Usage;
use crate::{paths, sys};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// Tools a headless agent may use when its file lists none (the agent inherits everything).
const DEFAULT_TOOLS: [&str; 6] = ["Read", "Grep", "Glob", "Edit", "Write", "Bash"];
const HUB_TOOLS: &str = "mcp__a2a__*";

/// Split on commas that are not inside parentheses (`Agent(a, b), Read`).
pub(super) fn split_tools(line: &str) -> Vec<String> {
    let (mut out, mut depth, mut cur) = (Vec::new(), 0_i32, String::new());
    for c in line.chars() {
        depth += i32::from(c == '(') - i32::from(c == ')');
        if c == ',' && depth == 0 {
            out.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// `--allowedTools` for an agent: the `tools:` line of its installed file (front matter only), plus the hub.
pub fn allowed_tools(agent_file: Option<&str>) -> Vec<String> {
    let front = agent_file
        .and_then(|t| t.strip_prefix("---"))
        .and_then(|t| t.split("\n---").next());
    let listed = front
        .and_then(|f| f.lines().find_map(|l| l.strip_prefix("tools:")))
        .map(split_tools);
    let mut tools = listed.unwrap_or_else(|| DEFAULT_TOOLS.iter().map(|t| t.to_string()).collect());
    if !tools.iter().any(|t| t == HUB_TOOLS) {
        tools.push(HUB_TOOLS.to_string());
    }
    tools
}

/// The arguments of one turn. The variadic `--allowedTools` list goes last so it cannot swallow a flag.
pub fn argv(
    prompt: &str,
    agent: &str,
    session: &str,
    resume: bool,
    task_dir: Option<&str>,
    cwd: &str,
    tools: &[String],
) -> Vec<String> {
    let session_flag = if resume { "--resume" } else { "--session-id" };
    let mut a: Vec<String> = [
        "-p",
        prompt,
        "--output-format",
        "stream-json",
        "--verbose",
        "--agent",
        agent,
        session_flag,
        session,
    ]
    .map(String::from)
    .to_vec();
    if let Some(d) = task_dir.filter(|d| *d != cwd) {
        a.extend(["--add-dir".to_string(), d.to_string()]);
    }
    a.push("--allowedTools".into());
    a.extend(tools.iter().cloned());
    a
}

#[derive(Debug, PartialEq)]
pub struct Settled {
    /// Why the turn counts as failed; `None` = fine (or interrupted).
    pub failure: Option<String>,
    /// Claude Code got far enough to hold the session, so the next wake must `--resume` it.
    pub started: bool,
}

/// How a finished child maps to the dispatcher's failure path. `code` is `None` when a signal ended
/// it (`oc cancel`): that is not a failure.
pub fn settle(code: Option<i32>, stdout: &str, stderr: &str) -> Settled {
    settle_with(
        code,
        stdout,
        stderr,
        claude_flags::max_turns_from(std::env::var(claude_flags::MAX_TURNS_VAR).ok().as_deref()),
    )
}

/// `settle` for a turn that ran with `max_turns` as its limit (the task's own, or the environment's): the message of a
/// run that hit the limit names that number.
pub fn settle_with(code: Option<i32>, stdout: &str, stderr: &str, max_turns: u32) -> Settled {
    let Some(code) = code else {
        return Settled {
            failure: None,
            started: false,
        };
    };
    let outcome = parse_result(stdout);
    let started = code == 0 || outcome.as_ref().is_some_and(|o| o.session_id.is_some());
    let turn_limit = claude_flags::turn_limit_message(stdout, max_turns);
    let reported = outcome
        .filter(|o| o.is_error)
        .map(|o| match o.text.is_empty() {
            true => "claude reported an error".to_string(),
            false => first_line(&o.text).to_string(),
        });
    let reported = turn_limit.or(reported);
    let ended = reported.or_else(|| {
        let why = [stderr, stdout]
            .into_iter()
            .map(first_line)
            .find(|l| !l.trim().is_empty())
            .unwrap_or("no output");
        (code != 0).then(|| format!("claude exited with code {code}: {why}"))
    });
    // a refused tool is named, so the requester never hears only "no permission"
    let denied = super::claude_permissions::denied_tools(stdout);
    let failure = match (ended, denied.is_empty()) {
        (ended, true) => ended,
        (None, false) => Some(super::claude_permissions::denial_message(&denied)),
        (Some(why), false) => Some(format!(
            "{why}; {}",
            super::claude_permissions::denial_message(&denied)
        )),
    };
    Settled { failure, started }
}

/// The project folders of Claude Code, listed once per use: a conversation is stored as
/// `<config>/projects/<folder slug>/<session>.jsonl`. A turn that was cancelled may already have created it, and then
/// only `--resume` can continue it. One index serves every lookup of a wake (the conversation choice may ask for
/// several ids); the finished turn builds a new one, because the transcript may have appeared meanwhile.
struct Transcripts {
    project_dirs: Vec<PathBuf>,
}

impl Transcripts {
    fn scan() -> Self {
        let project_dirs = std::fs::read_dir(paths::claude_dir().join("projects"))
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        Transcripts { project_dirs }
    }

    fn exists(&self, session: &str) -> bool {
        let file = format!("{session}.jsonl");
        self.project_dirs
            .iter()
            .any(|dir| dir.join(&file).is_file())
    }
}

pub struct ClaudeBackend {
    pub(super) runs: PathBuf,
    bin: String,
    /// session id -> (finished at ms, error) of the last failed turn; the dispatcher process only.
    failures: Arc<Mutex<HashMap<String, (i64, String)>>>,
    /// Which credentials headless turns use; decided on the first turn and logged once.
    auth: std::sync::OnceLock<super::claude_auth::Choice>,
    /// Agent-file warnings already logged (file + missing entries), so a stale file is reported once.
    pub(super) warned: Mutex<HashSet<String>>,
    /// The hub database the per-turn usage is recorded in (`None` in tests, so they never touch a real one).
    usage_db: Option<PathBuf>,
}

impl ClaudeBackend {
    pub fn from_env() -> Self {
        ClaudeBackend {
            runs: paths::claude_runs_dir(),
            bin: std::env::var("CLAUDE_BIN")
                .ok()
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| "claude".into()),
            failures: Arc::default(),
            auth: std::sync::OnceLock::new(),
            warned: Mutex::default(),
            usage_db: Some(paths::db_path()),
        }
    }

    fn pid_file(&self, session: &str) -> PathBuf {
        self.runs.join(format!("{session}.pid"))
    }

    fn log_file(&self, session: &str) -> PathBuf {
        self.runs.join(format!("{session}.log"))
    }

    /// The pid of the run in progress: alive and leading its own process group, as a run is spawned. Any
    /// other pid file (dead, reserved, garbage, a reused pid) is removed.
    fn running_pid(&self, session: &str) -> Option<u32> {
        let file = self.pid_file(session);
        let pid = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok());
        if let Some(pid) = pid.filter(|p| {
            sys::is_signalable_pid(*p) && sys::pid_alive(*p) && sys::leads_own_group(*p)
        }) {
            return Some(pid);
        }
        let _ = std::fs::remove_file(&file);
        None
    }
}

impl Backend for ClaudeBackend {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn stored_name(&self) -> Option<&'static str> {
        Some("claude")
    }

    fn style(&self) -> Style {
        Style {
            tool_prefix: "mcp__a2a__",
            assignee_note: " You run headless: do not wait or poll for anyone. When the work is done or you need an answer, call mcp__a2a__update_task and end your turn.",
        }
    }

    /// There is no server to ask: a registered session exists while its folder does and its pane (if any) is open.
    fn session_state(&self, id: &str, registered_dir: &str) -> SessionState {
        if super::wake::pane_lost(&self.runs, id) {
            return SessionState::Gone;
        }
        match Path::new(registered_dir).is_dir() {
            true => SessionState::Usable,
            false => SessionState::FolderGone,
        }
    }

    /// Only picks the id and the folder; Claude Code creates the conversation on the first turn.
    fn create_session(&self, _agent: &str, dir: &str) -> R<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let root = project_root(dir).unwrap_or_else(|| dir.to_string());
        std::fs::create_dir_all(&self.runs)
            .map_err(|e| format!("cannot create {}: {e}", self.runs.display()))?;
        claude_meta::write(&self.runs, &id, &json!({ "cwd": root, "started": false }))?;
        Ok(id)
    }

    fn active_ids(&self) -> R<HashSet<String>> {
        let Ok(rd) = std::fs::read_dir(&self.runs) else {
            return Ok(HashSet::new());
        };
        let ids = rd.flatten().filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".pid")
                .map(String::from)
        });
        Ok(ids.filter(|id| self.running_pid(id).is_some()).collect())
    }

    fn send(
        &self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
        registration: super::backend::Registration,
    ) -> R<bool> {
        self.send_for_task(
            session,
            agent,
            dir,
            text,
            registration,
            &super::backend::SendOpts::default(),
        )
    }

    /// One turn, with the task's own settings: its turn limit replaces the environment's (for the command line and for
    /// the message of a run that hits it), and its id (when given) is the task the usage is recorded for. The
    /// conversation is still chosen from the prompt text (`claude_task_session`), not from the id. A session that is
    /// woken by typing into a tmux pane (the first branch) takes neither option: the interactive session has its own
    /// limits.
    fn send_for_task(
        &self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
        _registration: super::backend::Registration,
        opts: &super::backend::SendOpts,
    ) -> R<bool> {
        // An interactive session in a tmux pane is woken by typing into it; a headless run cannot.
        if let Some(pane) = super::wake::pane_for(&self.runs, session) {
            return super::wake::inject(&pane, text);
        }
        if self.running_pid(session).is_some() {
            return Ok(false);
        }
        let meta = claude_meta::read(&self.runs, session)?;
        let cwd = meta["cwd"]
            .as_str()
            .or(dir)
            .ok_or("the task has no folder")?
            .to_string();
        claude_flags::check_agent_name(agent)?;
        let tools = self.allowed_for(agent, dir);
        let per_task = std::env::var(claude_task_session::PER_TASK_VAR).ok();
        let transcripts = Transcripts::scan();
        let conv = claude_task_session::conversation(
            session,
            agent,
            text,
            &meta,
            claude_task_session::per_task_enabled_from(per_task.as_deref()),
            &|id| transcripts.exists(id),
        );
        let args = argv(text, agent, &conv.id, conv.resume, dir, &cwd, &tools);
        let args = claude_flags::insert_before_tools(
            args,
            claude_flags::extra_flags(&self.runs, agent, &tools, opts.max_turns),
        );
        std::fs::create_dir_all(&self.runs).map_err(|e| e.to_string())?;
        let log_file = self.log_file(session);
        let out_file = std::fs::File::create(&log_file)
            .map_err(|e| format!("cannot create {}: {e}", log_file.display()))?;
        let mut command = Command::new(&self.bin);
        let auth = self.auth.get_or_init(|| {
            let choice = super::claude_auth::choose(&self.bin);
            log(&choice.summary);
            choice
        });
        if auth.strip_key {
            command.env_remove("ANTHROPIC_API_KEY");
        }
        let child = command
            .args(&args)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .env("A2A_HEADLESS", "1")
            .stdout(out_file)
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.bin))?;
        let _ = std::fs::write(self.pid_file(session), child.id().to_string());
        let (runs, failures, session, agent, pid_file) = (
            self.runs.clone(),
            self.failures.clone(),
            session.to_string(),
            agent.to_string(),
            self.pid_file(session),
        );
        let log_file = self.log_file(&session);
        let turn_limit = claude_flags::effective_max_turns(
            opts.max_turns,
            std::env::var(claude_flags::MAX_TURNS_VAR).ok().as_deref(),
        );
        let (usage_db, task_id) = (
            self.usage_db.clone(),
            claude_task_session::task_for_turn(opts.task_id.as_deref(), text, &agent),
        );
        claude_meta::note_task(&runs, &session, task_id.as_deref());
        std::thread::spawn(move || {
            let Ok(out) = child.wait_with_output() else {
                let _ = std::fs::remove_file(&pid_file);
                return;
            };
            let stdout = std::fs::read(&log_file)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let settled = settle_with(
                out.status.code(),
                &stdout,
                &String::from_utf8_lossy(&out.stderr),
                turn_limit,
            );
            let transcripts = Transcripts::scan();
            claude_meta::finish_turn(&runs, &session, &pid_file, |meta| {
                claude_task_session::note_finished(
                    meta,
                    &conv,
                    &session,
                    &cwd,
                    settled.started,
                    &|id| transcripts.exists(id),
                );
            });
            let task = task_id.as_deref();
            claude_usage_capture::record_run(usage_db.as_deref(), task, &agent, &conv.id, &stdout);
            let source =
                super::claude_auth::reported_source(&stdout).unwrap_or_else(|| "unknown".into());
            let Some(why) = settled.failure else {
                log(&format!(
                    "claude turn of {agent} (session {session}) ended (credentials: {source})"
                ));
                return;
            };
            log(&format!(
                "claude turn of {agent} (session {session}) failed: {why} (credentials: {source})"
            ));
            failures
                .lock()
                .unwrap()
                .insert(session, (chrono::Utc::now().timestamp_millis(), why));
        });
        Ok(true)
    }

    /// Always `None`: see the module comment (the transcript ingester owns Claude Code usage).
    fn usage(&self, _session: &str) -> Option<Usage> {
        None
    }

    fn failure_since(&self, session: &str, since_ms: i64) -> Option<String> {
        self.failures
            .lock()
            .unwrap()
            .get(session)
            .filter(|(at, _)| *at > since_ms)
            .map(|(_, why)| why.clone())
    }

    /// An installed agent file, in the project or in the Claude config folder.
    fn agent_known(&self, name: &str, dir: Option<&str>) -> bool {
        self.agent_file(name, dir).is_some()
    }

    /// A tmux window named after the agent that follows the turn's log. The turn writes to a file, so the
    /// window can be closed at any time without cancelling it.
    fn request_tab(&self, session: &str, agent: &str, dir: &str) {
        if std::env::var("DISPATCH_AUTO_OPEN").as_deref() == Ok("0") {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let window = claude_tab::FollowWindow {
            runs: &self.runs,
            own_pane: sys::current_pane(),
            dir,
            name: agent,
            cmd: &follow_command(&exe, &self.log_file(session)),
        };
        claude_tab::report(agent, window.open(&sys::tmux));
    }

    fn interrupt(&self, session: &str) -> R<()> {
        let pid = self
            .running_pid(session)
            .ok_or_else(|| format!("session {session} has no running turn"))?;
        sys::kill_group_term(pid);
        let _ = std::fs::remove_file(self.pid_file(session));
        Ok(())
    }
}

#[cfg(test)]
#[path = "claude_backend_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "send_opts_claude_tests.rs"]
mod send_opts_claude_tests;
