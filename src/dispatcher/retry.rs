//! Retry rules for handing a task to its assignee (pure: no clock, no database).
//!
//! One budget of `MAX_DISPATCH_ATTEMPTS` per task is shared by delivery attempts and lease
//! re-dispatches (`tasks.dispatch_attempts`), so the two together can never exceed it. Waiting for a
//! requester session that does not exist yet is not an attempt and never spends the budget.

/// Dispatch attempts one task may use, deliveries and lease re-dispatches together.
pub const MAX_DISPATCH_ATTEMPTS: i64 = 3;
/// Delay before the next attempt, indexed by attempts already used minus one. While the budget is
/// `MAX_DISPATCH_ATTEMPTS` the failure of the last attempt dead-letters instead of waiting, so the final entry is
/// only used if the budget is ever raised to `BACKOFF_MS.len() + 1`; a larger budget keeps the final delay.
pub const BACKOFF_MS: [u64; 3] = [5_000, 30_000, 120_000];

/// Start of the dead-letter text; `dead_letter_text` adds the agent name and the budget.
pub const DEAD_LETTER_PREFIX: &str = "could not deliver to ";
/// Dead-letter reason when delivery attempts ran out.
pub const REASON_DELIVERY_EXHAUSTED: &str = "delivery attempts exhausted";
/// Dead-letter reason when lease re-dispatches (with deliveries) ran out.
pub const REASON_LEASE_EXHAUSTED: &str = "lease re-dispatches exhausted";

/// What just failed, and therefore which rule applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptKind {
    /// The nudge could not be delivered to the assignee's session.
    Delivery,
    /// A claimed task's lease ran out and it is sent again; this consumes one unit.
    LeaseExpiry,
    /// The requester has no session yet; governed by the pending-requester rules, not this budget.
    PendingRequesterWait,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryStep {
    /// Try again after `delay_ms`.
    Retry { delay_ms: u64 },
    /// Stop retrying; `reason` is one of the `REASON_*` constants.
    DeadLetter { reason: &'static str },
    /// Nothing to do here: the pending-requester rules decide.
    Idle,
}

/// The next step once `attempts_used` units of the budget are spent (including the one that just failed).
pub fn next_step(attempts_used: i64, kind: AttemptKind) -> RetryStep {
    let exhausted = match kind {
        AttemptKind::PendingRequesterWait => return RetryStep::Idle,
        AttemptKind::Delivery => REASON_DELIVERY_EXHAUSTED,
        AttemptKind::LeaseExpiry => REASON_LEASE_EXHAUSTED,
    };
    if attempts_used >= MAX_DISPATCH_ATTEMPTS {
        return RetryStep::DeadLetter { reason: exhausted };
    }
    // Nothing failed yet (0 or a bad negative value): no reason to wait.
    let Some(slot) = attempts_used
        .checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
    else {
        return RetryStep::Retry { delay_ms: 0 };
    };
    let delay_ms = BACKOFF_MS
        .get(slot)
        .copied()
        .unwrap_or(BACKOFF_MS[BACKOFF_MS.len() - 1]);
    RetryStep::Retry { delay_ms }
}

/// `could not deliver to <agent> after <budget> delivery attempts (some may not have been confirmed)`; `agent` must
/// already be validated by the caller. "Not confirmed": an attempt is counted when its claim is taken, so a dispatcher
/// that died between the claim and the send leaves a unit spent for a prompt that may never have gone out.
pub fn dead_letter_text(agent: &str) -> String {
    format!(
        "{DEAD_LETTER_PREFIX}{agent} after {MAX_DISPATCH_ATTEMPTS} delivery attempts (some may not have been confirmed)"
    )
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/retry_tests.rs"]
mod tests;
