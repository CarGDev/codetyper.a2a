//! The recovery policy: given a classified failure, what the hub may do on its own. Pure and bounded: every automatic
//! action spends from a per-task budget, nothing is retried after side effects nobody inspected, and a decision that
//! belongs to a person is never taken here.
use super::failure::{self, Handling};

/// `A2A_RECOVERY=0` switches automatic recovery off; failures are then only reported to the requester.
pub const ENABLED_VAR: &str = "A2A_RECOVERY";
pub const MAX_RETRIES_VAR: &str = "A2A_MAX_RETRIES";
pub const MAX_REASSIGNMENTS_VAR: &str = "A2A_MAX_REASSIGNMENTS";
pub const BACKOFF_SECS_VAR: &str = "A2A_RETRY_BACKOFF_SECS";
/// No automatic recovery for a task older than this many seconds (default a day; `0` = no time budget).
pub const MAX_AGE_SECS_VAR: &str = "A2A_RECOVERY_MAX_AGE_SECS";
/// No automatic recovery once the task's recorded model cost reached this many dollars (default `0` = no cost budget).
pub const MAX_COST_USD_VAR: &str = "A2A_RECOVERY_MAX_COST_USD";

const DEFAULT_MAX_RETRIES: u32 = 3;
const DEFAULT_MAX_REASSIGNMENTS: u32 = 2;
const DEFAULT_BACKOFF_SECS: u64 = 30;
const DEFAULT_MAX_AGE_SECS: u64 = 24 * 3600;
/// A wait is never longer than this, whatever the attempt count.
const MAX_BACKOFF_SECS: u64 = 900;
/// A typo must not buy an unbounded loop.
const BUDGET_CEILING: u32 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub max_retries: u32,
    pub max_reassignments: u32,
    pub backoff_secs: u64,
    /// `0` = no time budget.
    pub max_age_secs: u64,
    /// In millionths of a dollar; `0` = no cost budget.
    pub max_cost_microusd: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            enabled: true,
            max_retries: DEFAULT_MAX_RETRIES,
            max_reassignments: DEFAULT_MAX_REASSIGNMENTS,
            backoff_secs: DEFAULT_BACKOFF_SECS,
            max_age_secs: DEFAULT_MAX_AGE_SECS,
            max_cost_microusd: 0,
        }
    }
}

fn number<T: std::str::FromStr>(value: Option<&str>) -> Option<T> {
    value.map(str::trim).and_then(|v| v.parse().ok())
}

impl Policy {
    /// The policy from the variables' text; unset or unreadable values are the defaults.
    pub fn from_values(
        enabled: Option<&str>,
        retries: Option<&str>,
        reassignments: Option<&str>,
        backoff: Option<&str>,
    ) -> Policy {
        let base = Policy::default();
        Policy {
            enabled: !matches!(enabled.map(str::trim), Some("0" | "off" | "false")),
            max_retries: number(retries)
                .unwrap_or(base.max_retries)
                .min(BUDGET_CEILING),
            max_reassignments: number(reassignments)
                .unwrap_or(base.max_reassignments)
                .min(BUDGET_CEILING),
            backoff_secs: number(backoff)
                .unwrap_or(base.backoff_secs)
                .min(MAX_BACKOFF_SECS),
            max_age_secs: base.max_age_secs,
            max_cost_microusd: base.max_cost_microusd,
        }
    }

    pub fn from_env() -> Policy {
        let var = |name: &str| std::env::var(name).ok();
        let mut policy = Policy::from_values(
            var(ENABLED_VAR).as_deref(),
            var(MAX_RETRIES_VAR).as_deref(),
            var(MAX_REASSIGNMENTS_VAR).as_deref(),
            var(BACKOFF_SECS_VAR).as_deref(),
        );
        policy.max_age_secs =
            number(var(MAX_AGE_SECS_VAR).as_deref()).unwrap_or(policy.max_age_secs);
        policy.max_cost_microusd = number::<f64>(var(MAX_COST_USD_VAR).as_deref())
            .filter(|usd| usd.is_finite() && *usd > 0.0)
            .map_or(0, |usd| (usd * 1_000_000.0) as u64);
        policy
    }

    /// The wait before retry number `retries_so_far + 1`: the base doubled per retry already made, capped.
    pub fn backoff_for(&self, retries_so_far: u32) -> u64 {
        self.backoff_secs
            .saturating_mul(1u64 << retries_so_far.min(10))
            .min(MAX_BACKOFF_SECS)
    }
}

/// What the report said about side effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideEffects {
    None,
    Occurred,
    Unknown,
}

impl SideEffects {
    pub fn from_text(text: &str) -> SideEffects {
        match text {
            "none" => SideEffects::None,
            "occurred" => SideEffects::Occurred,
            _ => SideEffects::Unknown,
        }
    }
}

/// What a failed attempt looks like to the policy.
#[derive(Debug, Clone, Copy)]
pub struct Failure<'a> {
    pub code: &'a str,
    /// The reporter's own claim. It can only make recovery stricter: `false` stops it, `true` grants nothing.
    pub recoverable: bool,
    pub side_effects: SideEffects,
    pub retries_used: u32,
    pub reassignments_used: u32,
    /// Was the code derived by the hub from an observed runtime event (not claimed by the agent)?
    pub observed: bool,
    /// How long ago the task was created, and what its recorded model use cost so far.
    pub age_secs: u64,
    pub cost_microusd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Retry {
        after_secs: u64,
    },
    Reassign,
    /// Left with the requester, with the reason (shown to it and kept on the audit event).
    Notify(&'static str),
}

pub fn decide(policy: &Policy, failure: &Failure) -> Decision {
    if !policy.enabled {
        return Decision::Notify("automatic recovery is switched off");
    }
    let handling = failure::handling(failure.code);
    if !matches!(handling, Handling::Retry | Handling::Reassign) {
        return Decision::Notify(match handling {
            Handling::Escalate => "needs a decision by a person or an explicit policy",
            Handling::AskRequester => "needs the requester's answer",
            Handling::Inspect => "side effects must be inspected before anything is retried",
            Handling::Wait => "waits for a dependency",
            _ => "no automatic recovery exists for this failure",
        });
    }
    if !failure.recoverable {
        return Decision::Notify("the assignee reported the failure as not recoverable");
    }
    // An attempt that never started (an observed delivery or session failure) cannot have changed anything; an
    // agent's own failure report must say that nothing was changed before the work is run a second time.
    let safe = failure.side_effects == SideEffects::None
        || (failure.observed && failure.side_effects == SideEffects::Unknown);
    if !safe {
        return Decision::Notify("side effects occurred or are unknown: inspect before retrying");
    }
    if policy.max_age_secs > 0 && failure.age_secs >= policy.max_age_secs {
        return Decision::Notify("the time budget for recovering this task is spent");
    }
    if policy.max_cost_microusd > 0 && failure.cost_microusd >= policy.max_cost_microusd {
        return Decision::Notify("the cost budget for recovering this task is spent");
    }
    match handling {
        Handling::Reassign if failure.reassignments_used >= policy.max_reassignments => {
            Decision::Notify("the reassignment budget of this task is spent")
        }
        Handling::Reassign => Decision::Reassign,
        _ if failure.retries_used >= policy.max_retries => {
            Decision::Notify("the retry budget of this task is spent")
        }
        _ => Decision::Retry {
            after_secs: policy.backoff_for(failure.retries_used),
        },
    }
}

#[cfg(test)]
#[path = "../../tests/unit/hub/recovery_tests.rs"]
mod tests;
