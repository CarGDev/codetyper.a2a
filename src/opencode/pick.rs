//! Which opencode session a tool call comes from, and how a session list is read. Pure, so it is tested without
//! opencode.
use super::{SessionInfo, Value, parse_info};
use std::collections::HashSet;

/// How long an idle tab stays a candidate for "the session this task was sent from": a person who just sent a task
/// and then waits is still in that tab; one untouched for longer may have been abandoned.
pub const IDLE_TAB_MAX_AGE_SECS: i64 = 600;

/// The answer of `pick_requester_session`.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    One(String),
    /// Several tabs qualify, so none is recorded; the text says which case, for the log.
    Ambiguous(&'static str),
    None,
}

/// Which session of `agent` in `dir` a tool call comes from: the one running a turn; else, when none is, the one
/// idle tab of that agent used within `IDLE_TAB_MAX_AGE_SECS`. Several of either kind are ambiguous, an unknown agent
/// is never taken (a result must not wake another agent's tab), and `updated` is opencode's `time.updated` (ms;
/// unverified that it moves on every turn, so a session without it counts as not recent).
pub fn pick_requester_session(
    dir: &str,
    running: &[SessionInfo],
    idle: &[SessionInfo],
    agent: &str,
    now_ms: i64,
) -> Pick {
    let mine = |s: &&SessionInfo| {
        s.agent.as_deref() == Some(agent)
            && (s.directory == dir || crate::hub::project::same_project(dir, &s.directory))
    };
    let running: Vec<SessionInfo> = running.iter().filter(mine).cloned().collect();
    if let Some(id) = pick_running(&running, agent) {
        return Pick::One(id);
    }
    if !running.is_empty() {
        return Pick::Ambiguous("two running orchestrator tabs");
    }
    let recent: Vec<&SessionInfo> = idle
        .iter()
        .filter(mine)
        .filter(|s| {
            s.updated > 0 && (0..=IDLE_TAB_MAX_AGE_SECS * 1000).contains(&(now_ms - s.updated))
        })
        .collect();
    match recent.as_slice() {
        [] => Pick::None,
        [one] => Pick::One(one.id.clone()),
        _ => Pick::Ambiguous("two idle orchestrator tabs"),
    }
}

/// The session `oc open-project --prompt` may talk to.
#[derive(Debug, PartialEq, Eq)]
pub enum PromptTarget {
    /// Already runs the agent: it is prompted as it is.
    Running(String),
    /// Appeared after the project was opened and belongs to no other agent: it becomes the agent's session.
    Fresh(String),
    None,
}

/// Which session of a folder gets the prompt meant for `agent` (the orchestrator). `sessions` is newest first,
/// `before` the ids that existed before the project was opened and `owned_by_others` the ids the hub knows as another
/// agent's session. A tab belongs to whoever opened it: a session that runs another agent, or that the dispatcher
/// opened for a worker, is never switched, so a result can never turn a worker's tab into a second orchestrator.
pub fn pick_prompt_target(
    sessions: &[SessionInfo],
    before: &HashSet<String>,
    owned_by_others: &HashSet<String>,
    agent: &str,
) -> PromptTarget {
    let free: Vec<&SessionInfo> = sessions
        .iter()
        .filter(|s| !s.is_child && !owned_by_others.contains(&s.id))
        .collect();
    if let Some(running) = free.iter().find(|s| s.agent.as_deref() == Some(agent)) {
        return PromptTarget::Running(running.id.clone());
    }
    // a new session that already reports another agent is someone's tab (a worker the dispatcher just opened)
    let is_unclaimed =
        |s: &&&SessionInfo| s.agent.as_deref().is_none_or(|running| running == agent);
    match free
        .iter()
        .filter(is_unclaimed)
        .find(|s| !before.contains(&s.id))
    {
        Some(fresh) => PromptTarget::Fresh(fresh.id.clone()),
        None => PromptTarget::None,
    }
}

pub(super) static LIST_CUT_OFF_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `list` asks opencode for at most this many sessions of a folder.
pub const LIST_LIMIT: usize = 25;

/// The sessions of a `GET /api/session` answer (children dropped, newest first) and whether the answer was cut off at
/// `LIST_LIMIT`, so a tab beyond it may be missing.
pub fn parse_sessions(data: &Value) -> (Vec<SessionInfo>, bool) {
    let raw = data.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut sessions: Vec<SessionInfo> = raw.iter().filter_map(parse_info).collect();
    sessions.retain(|s| !s.is_child);
    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated));
    (sessions, raw.len() >= LIST_LIMIT)
}

/// The one running session whose agent is `agent`; none when there are zero or several.
pub fn pick_running(running: &[SessionInfo], agent: &str) -> Option<String> {
    let mut mine = running.iter().filter(|s| s.agent.as_deref() == Some(agent));
    match (mine.next(), mine.next()) {
        (Some(one), None) => Some(one.id.clone()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/opencode_pick_tests.rs"]
mod pick_tests;
