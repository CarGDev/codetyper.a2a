//! The seam between the dispatcher's state machine (claim, hop cap, retries, lease sweep, who is
//! woken when) and the runtime that actually runs an agent. A backend finds or creates the agent's
//! session, tells which sessions are running a turn, hands them a prompt and reports how a turn
//! ended. The dispatcher itself never names a runtime.
//!
//! `OpencodeBackend` is the original behaviour (the `opencode api` server); `ClaudeBackend`
//! (`claude_backend.rs`) runs headless `claude -p` turns.
use super::claude_backend::ClaudeBackend;
use super::dispatcher::log;
use crate::hub::project::same_project;
use crate::{opencode, paths};
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::io::Write;

pub type R<T> = Result<T, String>;

/// What a backend knows about a session the hub has registered.
#[derive(Debug, PartialEq)]
pub enum SessionState {
    Usable,
    FolderGone,
    Gone,
}

/// How the prompts name the hub tools and what else a backend needs the agent to know.
pub struct Style {
    /// Put before the tool name: `a2a_` (opencode) or `mcp__a2a__` (Claude Code).
    pub tool_prefix: &'static str,
    /// Appended to the assignee prompt (leading space included); empty when nothing is needed.
    pub assignee_note: &'static str,
}

/// Whether the dispatcher itself created, or has registered, the session for the agent it is
/// about to wake. Only then may a session whose agent the runtime does not report yet receive a
/// prompt; any other unknown-agent session is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    RegisteredForAgent,
    Unregistered,
}

/// Every refusal of a session starts with this, so the dispatcher can tell it from a transport
/// error and retire the session row instead of retrying it.
pub const SESSION_REFUSED: &str = "session refused:";

/// Settings that belong to one task's send, not to the backend: both are optional and `Default` changes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendOpts {
    /// The task this prompt is about, when the caller knows it (otherwise a backend that needs it reads it from the
    /// dispatcher's own prompt text).
    pub task_id: Option<String>,
    /// A turn limit for this send, for a runtime that has one (Claude's `--max-turns`; `0` = no limit); overrides the
    /// environment's value for this send only.
    pub max_turns: Option<u32>,
}

pub trait Backend: Send + Sync {
    /// The name used in `DISPATCH_BACKEND` and in messages.
    fn name(&self) -> &'static str;

    /// What `sessions.backend` holds for this backend's sessions (`None` = NULL, the opencode default).
    fn stored_name(&self) -> Option<&'static str> {
        None
    }

    fn style(&self) -> Style;

    /// Is the registered session (`registered_dir` is the folder it was stored under) still usable?
    fn session_state(&self, id: &str, registered_dir: &str) -> SessionState;

    /// Does the runtime report that `session` runs an agent other than `agent`? Only a reported, different agent
    /// counts; a session whose agent is not reported is not judged here.
    fn runs_other_agent(&self, _session: &str, _agent: &str) -> bool {
        false
    }

    /// A new session for `agent` in `dir`; returns its id. The dispatcher registers it.
    fn create_session(&self, agent: &str, dir: &str) -> R<String>;

    /// The exact tools a session of `agent` is allowed to call, when the runtime fixes that list itself (a headless
    /// Claude turn runs with an allow-list). `None`: the runtime does not tell.
    fn granted_tools(&self, _agent: &str, _dir: Option<&str>) -> Option<Vec<String>> {
        None
    }

    /// The text the session's last turn ended with, when that turn ended after `since_ms` and the runtime can show
    /// it. `None` (the default) means "cannot tell", never "said nothing".
    fn last_reply(&self, _session: &str, _since_ms: i64) -> Option<String> {
        None
    }

    /// Ids of sessions running a turn right now.
    fn active_ids(&self) -> R<HashSet<String>>;

    /// Wake `agent` in `session` with `text`. `Ok(false)` = the session is mid-turn; try again later.
    /// The dispatcher has already checked `active_ids` (cached), so a backend that can be raced
    /// re-checks itself.
    fn send(
        &self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
        registration: Registration,
    ) -> R<bool>;

    /// `send` with the settings of one task. A runtime without per-task settings ignores `opts`, which is what this
    /// default does, so `send_for_task(.., &SendOpts::default())` is always the same as `send`.
    fn send_for_task(
        &self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
        registration: Registration,
        opts: &SendOpts,
    ) -> R<bool> {
        let _ = opts;
        self.send(session, agent, dir, text, registration)
    }

    /// Cumulative usage of a session. `None` = the dispatcher must not record usage for it.
    fn usage(&self, session: &str) -> Option<opencode::Usage>;

    /// The error the session's last turn ended with, when that turn ended after `since_ms`.
    fn failure_since(&self, session: &str, since_ms: i64) -> Option<String>;

    /// Does the runtime know an agent called `name`? (The name was already checked for shape.)
    fn agent_known(&self, name: &str, dir: Option<&str>) -> bool;

    /// Show the session to the user, where the runtime has a place for that.
    fn request_tab(&self, _session: &str, _agent: &str, _dir: &str) {}

    /// Stop the turn a session is running (`oc cancel`).
    fn interrupt(&self, session: &str) -> R<()>;

    /// The usable session a task was sent from, when the runtime can tell.
    fn sent_from(&self, _session: &str) -> Option<String> {
        None
    }

    /// Validate an explicit requester session against the task project and the agent it must be
    /// running, when the runtime can inspect it.
    fn session_matches(&self, _session: &str, _directory: Option<&str>, _agent: &str) -> bool {
        true
    }
}

/// The names `DISPATCH_BACKEND` accepts.
pub const NAMES: [&str; 2] = ["opencode", "claude"];

const ONLY_VAR: &str = "DISPATCH_ONLY";

fn only_from(value: Option<&str>) -> Option<&'static str> {
    let wanted = value?.trim();
    NAMES.into_iter().find(|n| *n == wanted)
}

/// `DISPATCH_ONLY=claude|opencode`: this install runs one runtime only. The other is never built,
/// asked, woken or started, and new tasks are routed to the chosen one. Unset (or unknown) = both.
pub fn only() -> Option<&'static str> {
    only_from(std::env::var(ONLY_VAR).ok().as_deref())
}

fn allowed(name: &str) -> bool {
    only().is_none_or(|only| only == name)
}

/// Backends are built by name; add a line here to add one.
fn build_one(name: &str) -> Option<Box<dyn Backend>> {
    if !allowed(name) {
        return None;
    }
    match name {
        "opencode" => Some(Box::new(OpencodeBackend)),
        "claude" => Some(Box::new(ClaudeBackend::from_env())),
        _ => None,
    }
}

/// One backend per distinct name; unknown names are skipped.
pub fn build(names: &BTreeSet<&str>) -> Vec<Box<dyn Backend>> {
    names.iter().filter_map(|n| build_one(n)).collect()
}

/// Ids of the sessions running a turn in any backend (one that cannot be asked counts as none).
pub fn running_everywhere() -> HashSet<String> {
    NAMES
        .iter()
        .filter_map(|n| build_one(n))
        .flat_map(|b| b.active_ids().unwrap_or_default())
        .collect()
}

/// The backend a `sessions.backend` value stands for (NULL = opencode).
pub fn for_stored(stored: Option<&str>) -> Option<Box<dyn Backend>> {
    build_one(stored.unwrap_or("opencode"))
}

/// opencode's own check: a session is only usable if its folder exists.
fn usable(info: &opencode::SessionInfo) -> bool {
    info.directory.is_empty() || std::path::Path::new(&info.directory).is_dir()
}

pub struct OpencodeBackend;

impl Backend for OpencodeBackend {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn style(&self) -> Style {
        Style {
            tool_prefix: "a2a_",
            assignee_note: "",
        }
    }

    fn session_state(&self, id: &str, _registered_dir: &str) -> SessionState {
        match opencode::get(id) {
            Some(info) if usable(&info) => SessionState::Usable,
            Some(_) => SessionState::FolderGone,
            None => SessionState::Gone,
        }
    }

    fn runs_other_agent(&self, session: &str, agent: &str) -> bool {
        opencode::get(session)
            .and_then(|info| info.agent)
            .is_some_and(|running| running != agent)
    }

    fn create_session(&self, agent: &str, dir: &str) -> R<String> {
        let mut body = json!({ "title": format!("{agent} (a2a)"), "agent": agent, "location": { "directory": dir } });
        // A session keeps its own model and ignores the agent's, so hand it the one opencode resolved
        // for this agent (set with `codetypera2a models` or in the agent file).
        if let Some(model) = opencode::agents(Some(dir))
            .ok()
            .and_then(|l| l.into_iter().find(|a| a.id == agent))
            .and_then(|a| a.model)
        {
            body["model"] = model;
        }
        opencode::create_session(&body)
    }

    fn active_ids(&self) -> R<HashSet<String>> {
        opencode::active_ids()
    }

    fn send(
        &self,
        session: &str,
        agent: &str,
        _dir: Option<&str>,
        text: &str,
        registration: Registration,
    ) -> R<bool> {
        send_checked(
            opencode::get(session),
            session,
            agent,
            text,
            registration,
            opencode::prompt,
        )
    }

    fn usage(&self, session: &str) -> Option<opencode::Usage> {
        opencode::usage(session)
    }

    fn failure_since(&self, session: &str, since_ms: i64) -> Option<String> {
        opencode::failure_since(session, since_ms)
    }

    fn last_reply(&self, session: &str, since_ms: i64) -> Option<String> {
        opencode::last_reply(session, since_ms)
    }

    /// Any agent opencode knows (not only the installed template files). If the opencode agent list
    /// cannot be read, give the benefit of the doubt: session create will say.
    fn agent_known(&self, name: &str, dir: Option<&str>) -> bool {
        if paths::agent_dir().join(format!("{name}.md")).exists() {
            return true;
        }
        match opencode::agents(dir) {
            Ok(list) => list.iter().any(|a| a.id == name),
            Err(_) => true,
        }
    }

    /// Ask the opencode TUI plugin to show `session` as a tab (it tails tabs.jsonl).
    fn request_tab(&self, session: &str, agent: &str, dir: &str) {
        let line = json!({ "sessionID": session, "agent": agent, "directory": dir, "at": crate::hub::db::now() });
        let path = opencode::tabs_file();
        if let Err(err) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| writeln!(f, "{line}"))
        {
            log(&format!("could not write {}: {err}", path.display()));
        }
    }

    fn interrupt(&self, session: &str) -> R<()> {
        opencode::interrupt(session)
    }

    fn sent_from(&self, session: &str) -> Option<String> {
        opencode::get(session)
            .as_ref()
            .filter(|i| usable(i))
            .map(|i| i.id.clone())
    }

    fn session_matches(&self, session: &str, directory: Option<&str>, agent: &str) -> bool {
        let Some(dir) = directory else { return false };
        opencode::get(session)
            .is_some_and(|i| session_fits(&i.directory, i.agent.as_deref(), dir, agent))
    }
}

/// Delivers `text` only to a session that passes the one agent policy; `post` is the transport.
pub(super) fn send_checked(
    info: Option<opencode::SessionInfo>,
    session: &str,
    agent: &str,
    text: &str,
    registration: Registration,
    post: impl FnOnce(&str, &str) -> R<()>,
) -> R<bool> {
    let info = info.ok_or_else(|| format!("session {session} no longer exists"))?;
    check_runs_agent(info.agent.as_deref(), agent, registration)?;
    post(session, text)?;
    Ok(true)
}

/// The single policy for waking a session. A tab belongs to whoever opened it, so the dispatcher
/// never switches a session to another agent: one known to run a different agent is refused. One
/// whose agent is unknown is refused too, unless the dispatcher created or registered it for the
/// target agent. The caller then uses (or creates) the target agent's own session.
pub(super) fn check_runs_agent(
    session_agent: Option<&str>,
    agent: &str,
    registration: Registration,
) -> R<()> {
    match (session_agent, registration) {
        (Some(running), _) if running == agent => Ok(()),
        (Some(running), _) => Err(format!(
            "{SESSION_REFUSED} it is running {running}, not {agent}; it is never switched"
        )),
        (None, Registration::RegisteredForAgent) => Ok(()),
        (None, Registration::Unregistered) => Err(format!(
            "{SESSION_REFUSED} its agent is unknown and it was not registered for {agent}"
        )),
    }
}

/// A session fits a requester when it is in the task's project and passes the agent policy as
/// an unregistered session, so a result is never delivered to another agent's tab.
pub(super) fn session_fits(
    session_dir: &str,
    session_agent: Option<&str>,
    dir: &str,
    agent: &str,
) -> bool {
    check_runs_agent(session_agent, agent, Registration::Unregistered).is_ok()
        && (session_dir.is_empty() || session_dir == dir || same_project(dir, session_dir))
}

#[cfg(test)]
mod only_tests {
    use super::*;

    #[test]
    fn only_names_one_known_runtime_and_anything_else_means_both() {
        assert_eq!(only_from(Some("claude")), Some("claude"));
        assert_eq!(only_from(Some(" opencode ")), Some("opencode"));
        assert_eq!(only_from(Some("bogus")), None);
        assert_eq!(only_from(Some("")), None);
        assert_eq!(only_from(None), None);
    }
}

#[cfg(test)]
mod send_tests {
    use super::*;
    use std::cell::RefCell;

    fn info(agent: Option<&str>) -> Option<opencode::SessionInfo> {
        Some(opencode::SessionInfo {
            id: "s".into(),
            agent: agent.map(String::from),
            directory: "/tmp".into(),
            updated: 1,
            is_child: false,
        })
    }

    fn sent(
        agent: Option<&str>,
        target: &str,
        registration: Registration,
    ) -> (R<bool>, Vec<String>) {
        let posted = RefCell::new(vec![]);
        let result = send_checked(info(agent), "s", target, "hi", registration, |_, text| {
            posted.borrow_mut().push(text.to_owned());
            Ok(())
        });
        (result, posted.into_inner())
    }

    #[test]
    fn a_session_on_the_target_agent_is_delivered_to() {
        let (result, posted) = sent(Some("build"), "build", Registration::Unregistered);
        assert_eq!(result, Ok(true));
        assert_eq!(posted, ["hi"]);
    }

    #[test]
    fn a_session_on_another_agent_is_refused_and_nothing_is_posted() {
        for registration in [Registration::RegisteredForAgent, Registration::Unregistered] {
            let (result, posted) = sent(Some("build"), "orchestrator", registration);
            let err = result.unwrap_err();
            assert!(err.starts_with(SESSION_REFUSED), "{err}");
            assert!(err.contains("running build"), "{err}");
            assert!(posted.is_empty());
        }
    }

    #[test]
    fn a_registered_session_without_a_reported_agent_gets_its_first_prompt() {
        let (result, posted) = sent(None, "build", Registration::RegisteredForAgent);
        assert_eq!(result, Ok(true));
        assert_eq!(posted, ["hi"]);
    }

    #[test]
    fn an_unregistered_session_without_a_reported_agent_is_refused() {
        let (result, posted) = sent(None, "build", Registration::Unregistered);
        assert!(result.unwrap_err().starts_with(SESSION_REFUSED));
        assert!(posted.is_empty());
    }

    #[test]
    fn a_vanished_session_is_an_error_not_a_refusal() {
        let result = send_checked(
            None,
            "s",
            "build",
            "hi",
            Registration::Unregistered,
            |_, _| Ok(()),
        );
        assert!(!result.unwrap_err().starts_with(SESSION_REFUSED));
    }
}

#[cfg(test)]
#[path = "send_opts_tests.rs"]
mod send_opts_tests;
