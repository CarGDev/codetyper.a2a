//! a2a dispatcher: wakes agent sessions when the hub has work for them.
//! No model runs here. It polls the hub database and sends one-line prompts through the backend of
//! the task's runtime (OpenCode server API via `opencode api`, or headless Claude Code turns), then
//! reports back to the requester on state changes.
//!
//! Rules
//!  - wake the assignee when a task is `submitted` (new, or reopened by a reply)
//!  - wake the requester only on input-required | auth-required | completed | failed | rejected
//!  - one nudge per (task, status message): dedup key in the `nudges` table
//!  - one global dispatcher serves every project: the folder comes from the task, never from cwd.
//!    A pidfile (<A2A_DB>.dispatcher.pid) keeps it single-instance; `oc` reuses it.
//!  - every agent works in ITS OWN opencode session, one per agent per project, shown as a tab in
//!    the opencode you already have open. The dispatcher creates the session the first time the
//!    agent gets a task (`session.create`, with the agent set), registers it, and appends a line to
//!    `tabs.jsonl`; the TUI plugin installed by `init` tails that file and opens the tab
//!    (`context.ui.tabs.open`). Later tasks reuse the same session/tab. Results are sent back to
//!    the session the task was sent from (`from_session`, detected by the hub), i.e. the
//!    orchestrator's tab. A session that is running a turn is left alone until it is idle.
//!    If a session cannot be opened the task gets a `no_session` message and the requester is woken.
//!  - hop cap per contextId (agent-to-agent nudges only). At the cap: log once, post one
//!    `hop_cap:` message (input-required) on the newest open task, wake the requester. A requester
//!    reply with "continue" (or `oc continue <contextId>`) grants MAX_HOPS more (table `hop_allow`).
//!  - lease sweep: a claimed task whose lease runs out is sent again once, then failed (`lease expired`)
//!  - a tick never stops at the first error: each stage and each nudge is isolated (`tick_stages.rs`), so a
//!    poisoned row cannot keep the lease sweep from running; errors are logged once per minute per message
//!
//! Env: A2A_DB, DISPATCH_POLL_MS (3000), DISPATCH_MAX_HOPS (40), DISPATCH_LEASE_SECS (60, 0 = no sweep),
//!      DISPATCH_DRY_RUN=1 (log only), OPENCODE_BIN (opencode), A2A_DISPATCHER_PID (pidfile path),
//!      DISPATCH_BACKEND (opencode | claude; default opencode), DISPATCH_BACKEND_<AGENT> (one agent's
//!      backend; AGENT upper-case, every non-alphanumeric character `_`), CLAUDE_BIN (claude)
use super::backend::{self, Backend, SessionState};
use crate::hub::db::{self, TaskRow, iso_ago_ms, now, parse_ms};
use crate::hub::project::{clear_project_cache, project_root, same_project};
use crate::{opencode, paths, sys};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

type R<T> = Result<T, String>;

fn e<E: ToString>(err: E) -> String {
    err.to_string()
}

const WAKE_REQUESTER: [&str; 6] = [
    "verifying",
    "input-required",
    "auth-required",
    "completed",
    "failed",
    "rejected",
];

pub(super) fn log(msg: &str) {
    println!("{} {msg}", now());
}

/// A requester delivery, and ANY nudge whose claim keeps running out (its message could never be posted), is given up
/// after this many claims. Assignee deliveries follow the shared dispatch budget of `retry` instead.
const NUDGE_MAX_ATTEMPTS: i64 = 5;
/// Largest `DISPATCH_RETRY_BASE_MS` honoured: an hour.
pub(super) const MAX_RETRY_BASE_MS: u64 = 3_600_000;

/// `DISPATCH_RETRY_BASE_MS` as used: never above `MAX_RETRY_BASE_MS` (0 stays allowed, for tests).
pub(super) fn clamp_retry_base(value: u64) -> u64 {
    value.min(MAX_RETRY_BASE_MS)
}

/// Sessions opened for one task: the first, plus one replacement when a session is refused or gone.
/// More would mean every retry opens a new tab without the prompt ever landing.
const MAX_SESSIONS_PER_TASK: i64 = 2;

/// Delay before attempt `attempt + 1` (attempt counts from 1): base, base*3, base*9, ... capped at 2 minutes, or at the
/// base itself when that is larger.
fn retry_delay_ms(attempt: i64, base_ms: u64) -> i64 {
    let base = clamp_retry_base(base_ms) as i64;
    let doublings = u32::try_from((attempt - 1).max(0)).unwrap_or(u32::MAX);
    base.saturating_mul(3_i64.saturating_pow(doublings))
        .min(120_000.max(base))
}

pub(super) fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// Which backend runs which agent: `DISPATCH_BACKEND` is the default, `DISPATCH_BACKEND_<AGENT>`
/// overrides it for one agent. Names the dispatcher does not know are ignored.
#[derive(Debug, PartialEq)]
struct Choice {
    default: &'static str,
    global: Option<&'static str>,
    per_agent: HashMap<String, &'static str>,
}

const DEFAULT_BACKEND: &str = "opencode";
const BACKEND_VAR: &str = "DISPATCH_BACKEND";

/// `mentor-2` -> `MENTOR_2`: how an agent name is spelled in an environment variable.
fn env_key(agent: &str) -> String {
    agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn known_backend(name: &str) -> Option<&'static str> {
    backend::NAMES.iter().copied().find(|n| *n == name.trim())
}

impl Choice {
    fn from_vars(vars: impl Iterator<Item = (String, String)>) -> Choice {
        let (mut default, mut global, mut per_agent) = (DEFAULT_BACKEND, None, HashMap::new());
        for (key, value) in vars {
            let Some(name) = known_backend(&value) else {
                continue;
            };
            match key.strip_prefix(BACKEND_VAR) {
                Some("") => {
                    default = name;
                    global = Some(name);
                }
                Some(agent) if agent.starts_with('_') => {
                    per_agent.insert(agent[1..].to_ascii_uppercase(), name);
                }
                _ => {}
            }
        }
        Choice {
            default,
            global,
            per_agent,
        }
    }

    fn of(&self, agent: &str) -> &'static str {
        self.per_agent
            .get(&env_key(agent))
            .copied()
            .unwrap_or(self.default)
    }

    /// Configuration seam for automatic routing: explicit values are kept separate from the
    /// legacy OpenCode default so the resolver can apply identity only when no override exists.
    pub(super) fn overrides(&self, agent: &str) -> (Option<&str>, Option<&str>) {
        let per_agent = self.per_agent.get(&env_key(agent)).copied();
        (per_agent, self.global)
    }

    /// Every backend that has to be running.
    fn used(&self) -> BTreeSet<&'static str> {
        self.per_agent
            .values()
            .copied()
            .chain([self.default])
            .collect()
    }
}

struct Cfg {
    choice: Choice,
    poll_ms: u64,
    max_hops: i64,
    /// Lease length in seconds (`DISPATCH_LEASE_SECS`, at least 1).
    lease_secs: u64,
    /// The lease sweep runs (`DISPATCH_LEASE_SECS=0` is the only thing that turns it off).
    sweep: bool,
    /// Longest a session being mid-turn may keep one task's lease alive (`DISPATCH_LEASE_MAX_AGE_SECS`).
    lease_max_age_secs: u64,
    dry: bool,
    auto_open: bool,
    agent_dir: PathBuf,
    pid_file: PathBuf,
    /// First retry delay for a failed delivery; grows x3 per attempt (see `retry_delay_ms`).
    retry_base_ms: u64,
    /// A pending requester result nobody took for this long ends with an explicit event (`DISPATCH_PENDING_MAX_AGE_SECS`).
    pending_max_age_secs: u64,
    /// Open an orchestrator session for a result nobody is listening for (`DISPATCH_REOPEN=0` turns it off).
    reopen: bool,
}

impl Cfg {
    fn from_env() -> Self {
        Cfg {
            choice: Choice::from_vars(std::env::vars()),
            poll_ms: paths::env_u64("DISPATCH_POLL_MS", 3000),
            max_hops: paths::env_u64("DISPATCH_MAX_HOPS", 40) as i64,
            lease_secs: crate::hub::lease_ops::lease_secs(),
            sweep: crate::hub::lease_ops::sweep_enabled(),
            lease_max_age_secs: crate::hub::lease_ops::max_age_secs_from(
                std::env::var(crate::hub::lease_ops::MAX_AGE_VAR)
                    .ok()
                    .as_deref(),
                crate::hub::lease_ops::lease_secs(),
            ),
            dry: std::env::var("DISPATCH_DRY_RUN").as_deref() == Ok("1"),
            auto_open: std::env::var("DISPATCH_AUTO_OPEN").as_deref() != Ok("0"),
            agent_dir: paths::agent_dir(),
            pid_file: paths::dispatcher_pid_path(),
            retry_base_ms: clamp_retry_base(paths::env_u64("DISPATCH_RETRY_BASE_MS", 5000)),
            reopen: reopen::reopen_enabled_from(std::env::var("DISPATCH_REOPEN").ok().as_deref()),
            pending_max_age_secs: pending_flow::max_age_secs_from(
                std::env::var("DISPATCH_PENDING_MAX_AGE_SECS")
                    .ok()
                    .as_deref(),
            ),
        }
    }
}

struct Dispatcher {
    conn: Connection,
    cfg: Cfg,
    active: (Option<Instant>, HashSet<String>),
    backends: Vec<Box<dyn Backend>>,
    reopener: Box<dyn reopen::Reopener>,
    feed: usage_feed::Feed,
}

impl Dispatcher {
    /// The backend that runs `agent`'s sessions.
    fn backend_for(&self, agent: &str) -> &dyn Backend {
        let name = self.cfg.choice.of(agent);
        self.backends
            .iter()
            .find(|b| b.name() == name)
            .unwrap_or(&self.backends[0])
            .as_ref()
    }

    /// A task's context routing is stable after creation; environment changes must not move it.
    fn task_backend_name(&self, t: &TaskRow, agent: &str) -> &'static str {
        let stored: Option<String> = self
            .conn
            .query_row(
                "SELECT metadata FROM contexts WHERE id = ?",
                [&t.context_id],
                |r| r.get(0),
            )
            .ok();
        match stored_backend_name(stored.as_deref()) {
            Ok(Some(name)) => name,
            Ok(None) => self.cfg.choice.of(agent),
            Err(()) => {
                log("invalid persisted backend; using safe OpenCode routing");
                "opencode"
            }
        }
    }

    fn backend_for_task(&self, t: &TaskRow, agent: &str) -> &dyn Backend {
        let name = self.task_backend_name(t, agent);
        self.backends
            .iter()
            .find(|b| b.name() == name)
            .map(|b| b.as_ref())
            .unwrap_or_else(|| self.backend_for(agent))
    }

    /// Sessions running a turn in any backend in use (cached for 1.5 s). A backend that cannot be
    /// asked keeps the previous answer.
    fn active_sessions(&mut self) -> HashSet<String> {
        if self
            .active
            .0
            .is_some_and(|at| at.elapsed() < Duration::from_millis(1500))
        {
            return self.active.1.clone();
        }
        // Only ask a runtime that has open work: a Claude-only install never touches opencode.
        let needed = needed_backends(&self.conn);
        let asked: R<Vec<HashSet<String>>> = self
            .backends
            .iter()
            .filter(|b| needed.contains(b.name()))
            .map(|b| b.active_ids())
            .collect();
        match asked {
            Ok(sets) => {
                let mut busy: HashSet<String> = sets.into_iter().flatten().collect();
                // an interactive Claude session has no pid file: its pane says whether a turn is running
                if needed.contains("claude") {
                    busy.extend(super::wake_busy::sessions(&paths::claude_runs_dir()));
                }
                self.active = (Some(Instant::now()), busy);
            }
            Err(err) => log(&format!("active lookup failed: {}", first_line(&err))),
        }
        self.active.1.clone()
    }

    /// Valid assignee: a name of the right shape that the agent's backend knows.
    fn agent_known(&self, t: &TaskRow, name: &str, dir: Option<&str>) -> bool {
        Regex::new(r"^[A-Za-z0-9._-]+$").unwrap().is_match(name)
            && self.backend_for_task(t, name).agent_known(name, dir)
    }

    /// A task without a folder inherits the requester's stored folder, else its newest live session's.
    fn effective_directory(&self, t: &TaskRow) -> R<Option<String>> {
        if let Some(d) = t.directory.as_ref().filter(|d| !d.is_empty()) {
            return Ok(Some(d.clone()));
        }
        if let Some(d) = t.from_directory.as_ref().filter(|d| !d.is_empty()) {
            return Ok(Some(d.clone()));
        }
        let rows = db::sessions(
            &self.conn,
            "WHERE agent = ? AND status = 'live' ORDER BY created_at DESC",
            &[&t.from_agent],
        )?;
        Ok(rows.into_iter().next().map(|r| r.directory))
    }
}

/// Returns `Ok(None)` for legacy contexts without a routing association and `Err(())` for a
/// malformed or unsupported persisted association. Invalid stored values fail closed to OpenCode.
fn stored_backend_name(metadata: Option<&str>) -> Result<Option<&'static str>, ()> {
    let Some(metadata) = metadata else {
        return Ok(None);
    };
    let value = serde_json::from_str::<Value>(metadata).map_err(|_| ())?;
    let Some(routing) = value.get("routing") else {
        return Ok(None);
    };
    let Some(routing) = routing.as_object() else {
        return Err(());
    };
    let Some(backend) = routing.get("backend") else {
        return Err(());
    };
    match backend.as_str() {
        Some("opencode") => Ok(Some("opencode")),
        Some("claude") => Ok(Some("claude")),
        _ => Err(()),
    }
}

/// Runtimes that have open work: the backend each open task's context is routed to (NULL = opencode).
/// Nothing open means nothing to ask, so an idle or Claude-only install never contacts opencode.
fn needed_backends(conn: &rusqlite::Connection) -> BTreeSet<String> {
    let sql = "SELECT DISTINCT COALESCE(json_extract(c.metadata, '$.routing.backend'), 'opencode') \
               FROM tasks t JOIN contexts c ON c.id = t.context_id \
               WHERE t.state IN ('submitted','working','input-required','auth-required')";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return backend::NAMES.iter().map(|n| n.to_string()).collect();
    };
    stmt.query_map([], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/requester_tests.rs"]
mod requester_tests;

#[path = "delivery_budget.rs"]
mod delivery_budget;
#[path = "followup.rs"]
mod followup;
#[path = "hops.rs"]
mod hops;
#[path = "lease_sweep.rs"]
mod lease_sweep;
#[path = "lifecycle.rs"]
mod lifecycle;
#[path = "nudges.rs"]
mod nudges;
#[allow(dead_code)] // wired in by the dispatcher pending-state unit
#[path = "pending.rs"]
mod pending;
#[path = "pending_flow.rs"]
mod pending_flow;
#[path = "posting.rs"]
mod posting;
#[path = "prompts.rs"]
mod prompts;
#[path = "release.rs"]
mod release;
#[path = "reopen.rs"]
mod reopen;
#[path = "reopen_flow.rs"]
mod reopen_flow;
#[path = "sessions.rs"]
mod sessions;
#[path = "stall.rs"]
mod stall;
#[path = "tick_stages.rs"]
mod tick_stages;
#[path = "turn_inspect.rs"]
mod turn_inspect;
#[path = "usage_feed.rs"]
mod usage_feed;
#[path = "verify_run.rs"]
mod verify_run;
use delivery_budget::{Claim, error_class, session_class};
pub use lifecycle::{
    ensure_running, ensure_running_supervised, ensure_status_window, log_path, pid_is_dispatcher,
    registered, run, stop_all,
};
use nudges::{status_message_id, status_text};

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/dispatcher_tests.rs"]
mod dispatcher_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/tick_isolation_tests.rs"]
mod tick_isolation_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/usage_feed_test_support.rs"]
mod usage_feed_test_support;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/usage_feed_tests.rs"]
mod usage_feed_tests;
