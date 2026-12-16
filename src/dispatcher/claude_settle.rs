//! How a finished headless Claude turn maps to the dispatcher's failure path.
use super::claude_flags;
use super::claude_stream::parse_result;
use super::dispatcher::first_line;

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
