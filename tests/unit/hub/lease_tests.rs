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
