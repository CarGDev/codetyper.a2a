use super::*;

fn retry(delay_ms: u64) -> RetryStep {
    RetryStep::Retry { delay_ms }
}

#[test]
fn delivery_backs_off_5s_then_30s_then_dead_letters() {
    assert_eq!(next_step(1, AttemptKind::Delivery), retry(5_000));
    assert_eq!(next_step(2, AttemptKind::Delivery), retry(30_000));
    assert_eq!(
        next_step(3, AttemptKind::Delivery),
        RetryStep::DeadLetter {
            reason: REASON_DELIVERY_EXHAUSTED
        }
    );
}

#[test]
fn the_backoff_table_is_5_30_120_seconds() {
    assert_eq!(BACKOFF_MS, [5_000, 30_000, 120_000]);
    assert_eq!(MAX_DISPATCH_ATTEMPTS, 3);
}

#[test]
fn a_delivery_and_a_lease_redispatch_share_one_budget() {
    // 1 delivery + 1 lease expiry = 2 used: the next attempt is the third, after 30 s.
    assert_eq!(next_step(2, AttemptKind::LeaseExpiry), retry(30_000));
    assert_eq!(next_step(2, AttemptKind::Delivery), retry(30_000));
}

#[test]
fn the_third_lease_expiry_dead_letters() {
    assert_eq!(
        next_step(3, AttemptKind::LeaseExpiry),
        RetryStep::DeadLetter {
            reason: REASON_LEASE_EXHAUSTED
        }
    );
}

#[test]
fn nothing_beyond_the_budget_ever_retries() {
    for used in 3..50 {
        for kind in [AttemptKind::Delivery, AttemptKind::LeaseExpiry] {
            assert!(
                matches!(next_step(used, kind), RetryStep::DeadLetter { .. }),
                "{used} {kind:?}"
            );
        }
    }
}

#[test]
fn a_pending_requester_wait_never_spends_the_budget() {
    for used in [-1, 0, 1, 2, 3, 99] {
        assert_eq!(
            next_step(used, AttemptKind::PendingRequesterWait),
            RetryStep::Idle
        );
    }
}

#[test]
fn a_task_with_no_attempts_used_retries_at_once() {
    assert_eq!(next_step(0, AttemptKind::Delivery), retry(0));
    assert_eq!(next_step(-5, AttemptKind::LeaseExpiry), retry(0));
}

#[test]
fn extreme_attempt_counts_never_panic() {
    for kind in [AttemptKind::Delivery, AttemptKind::LeaseExpiry] {
        assert_eq!(next_step(i64::MIN, kind), retry(0));
        assert!(matches!(
            next_step(i64::MAX, kind),
            RetryStep::DeadLetter { .. }
        ));
    }
    for used in -3..=MAX_DISPATCH_ATTEMPTS + 2 {
        let _ = next_step(used, AttemptKind::Delivery);
    }
}

#[test]
fn the_dead_letter_text_follows_the_budget_constant() {
    assert!(
        dead_letter_text("x").contains(&format!("after {MAX_DISPATCH_ATTEMPTS} delivery attempts"))
    );
}

#[test]
fn the_dead_letter_text_is_built_from_constants_and_the_agent() {
    assert_eq!(
        dead_letter_text("build"),
        "could not deliver to build after 3 delivery attempts (some may not have been confirmed)"
    );
}
