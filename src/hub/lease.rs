//! Pure lease rules: what the dispatcher must do with a claimed task whose lease may have run out.
//! No I/O: the sweep reads the row, asks `next_action`, and applies the answer in one transaction.

/// The default lease length. The length in force is `lease_ops::lease_secs()` (`DISPATCH_LEASE_SECS`, default `LEASE_SECS`).
pub const LEASE_SECS: u64 = 60;

/// How often an assignee renews its lease while it works; four beats fit in one lease.
pub const HEARTBEAT_SECS: u64 = 15;

// A lease shorter than four heartbeats would expire between two renewals of a healthy assignee.
const _: () = assert!(LEASE_SECS >= 4 * HEARTBEAT_SECS);

/// Why a task is failed when its lease ran out and no retry is left.
pub const LEASE_EXPIRED: &str = "lease expired";

/// Why a task is failed when its assignee session kept it alive past the renewal cap without finishing it.
pub const LEASE_EXPIRED_STALLED: &str = "lease expired (session stalled)";

/// Why a task is failed when its lease ran out in a context that reached the hop cap.
pub const LEASE_EXPIRED_HOP_CAP: &str = "lease expired (hop cap)";

/// Why a task is failed when its lease ran out and the task already used its whole dispatch budget.
pub const LEASE_EXPIRED_BUDGET: &str = "lease expired (delivery budget exhausted)";

/// States whose assignee owes the hub a heartbeat. `input-required` and `auth-required` wait on
/// the requester, so they are exempt; terminal states never expire.
const LEASED_STATES: [&str; 2] = ["submitted", "working"];

/// What the sweep does with one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseAction {
    /// Nothing to do: the lease is live, absent, or the task does not owe a heartbeat.
    Ignore,
    /// Hand the task to its assignee once more and renew the lease.
    Redispatch,
    /// Fail the task with this reason.
    Fail(&'static str),
}

/// Decides the next step for a task. `lease_expires_at` and `now` share one unit (for example epoch
/// milliseconds). A lease that ends exactly at `now` is expired. Order when expired: hop-capped
/// contexts fail (no re-dispatch may add hops), else the first expiry is retried, else it fails.
pub fn next_action(
    state: &str,
    lease_expires_at: Option<i64>,
    now: i64,
    hop_capped: bool,
    retried: bool,
) -> LeaseAction {
    if !LEASED_STATES.contains(&state) {
        return LeaseAction::Ignore;
    }
    let Some(expires_at) = lease_expires_at else {
        return LeaseAction::Ignore;
    };
    if expires_at > now {
        return LeaseAction::Ignore;
    }
    if hop_capped {
        return LeaseAction::Fail(LEASE_EXPIRED_HOP_CAP);
    }
    if retried {
        return LeaseAction::Fail(LEASE_EXPIRED);
    }
    LeaseAction::Redispatch
}

/// Applies the shared dispatch budget to the sweep's answer. A re-dispatch is not a unit itself, but the delivery that
/// follows it needs one: when none is left, a re-dispatch (or the plain "retried once already" failure) becomes a
/// failure that names the budget. Other answers are unchanged.
pub fn apply_budget(action: LeaseAction, budget_left: bool) -> LeaseAction {
    match (&action, budget_left) {
        (LeaseAction::Redispatch, false) => LeaseAction::Fail(LEASE_EXPIRED_BUDGET),
        (LeaseAction::Fail(LEASE_EXPIRED), false) => LeaseAction::Fail(LEASE_EXPIRED_BUDGET),
        _ => action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spent_budget_turns_a_redispatch_into_a_named_failure_and_nothing_else() {
        assert_eq!(
            apply_budget(LeaseAction::Redispatch, true),
            LeaseAction::Redispatch
        );
        assert_eq!(
            apply_budget(LeaseAction::Redispatch, false),
            LeaseAction::Fail(LEASE_EXPIRED_BUDGET)
        );
        assert_eq!(
            apply_budget(LeaseAction::Fail(LEASE_EXPIRED), false),
            LeaseAction::Fail(LEASE_EXPIRED_BUDGET)
        );
        assert_eq!(
            apply_budget(LeaseAction::Fail(LEASE_EXPIRED_HOP_CAP), false),
            LeaseAction::Fail(LEASE_EXPIRED_HOP_CAP)
        );
        assert_eq!(
            apply_budget(LeaseAction::Ignore, false),
            LeaseAction::Ignore
        );
    }

    const NOW: i64 = 1_000_000;
    const PAST: Option<i64> = Some(NOW - 1);

    #[test]
    fn a_live_lease_is_left_alone() {
        for state in ["submitted", "working"] {
            assert_eq!(
                next_action(state, Some(NOW + 1), NOW, false, false),
                LeaseAction::Ignore
            );
            assert_eq!(
                next_action(state, Some(NOW + 1), NOW, true, true),
                LeaseAction::Ignore
            );
        }
    }

    #[test]
    fn a_lease_ending_exactly_now_is_expired() {
        assert_eq!(
            next_action("working", Some(NOW), NOW, false, false),
            LeaseAction::Redispatch
        );
    }

    #[test]
    fn a_task_without_a_lease_is_left_alone() {
        assert_eq!(
            next_action("working", None, NOW, false, false),
            LeaseAction::Ignore
        );
    }

    #[test]
    fn an_expired_hop_capped_task_fails_without_a_retry() {
        for retried in [false, true] {
            assert_eq!(
                next_action("working", PAST, NOW, true, retried),
                LeaseAction::Fail(LEASE_EXPIRED_HOP_CAP)
            );
        }
    }

    #[test]
    fn the_first_expiry_is_redispatched() {
        for state in ["submitted", "working"] {
            assert_eq!(
                next_action(state, PAST, NOW, false, false),
                LeaseAction::Redispatch
            );
        }
    }

    #[test]
    fn the_second_expiry_fails_with_lease_expired() {
        assert_eq!(
            next_action("working", PAST, NOW, false, true),
            LeaseAction::Fail("lease expired")
        );
    }

    #[test]
    fn terminal_and_waiting_states_never_expire() {
        for state in [
            "completed",
            "failed",
            "canceled",
            "rejected",
            "input-required",
            "auth-required",
        ] {
            assert_eq!(
                next_action(state, PAST, NOW, true, true),
                LeaseAction::Ignore,
                "{state}"
            );
        }
    }

    #[test]
    fn an_unknown_state_is_left_alone() {
        assert_eq!(
            next_action("bogus", PAST, NOW, false, false),
            LeaseAction::Ignore
        );
    }
}
