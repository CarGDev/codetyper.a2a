use super::*;

fn failure(code: &str) -> Failure<'_> {
    Failure {
        code,
        recoverable: true,
        side_effects: SideEffects::None,
        retries_used: 0,
        reassignments_used: 0,
        observed: false,
        age_secs: 0,
        cost_microusd: 0,
    }
}

#[test]
fn a_capability_mismatch_is_reassigned_and_a_rate_limit_is_retried_with_a_growing_wait() {
    let policy = Policy::default();
    assert_eq!(
        decide(&policy, &failure(failure::REQUIRED_CAPABILITY_UNAVAILABLE)),
        Decision::Reassign
    );
    let mut limited = failure(failure::MODEL_RATE_LIMITED);
    assert_eq!(
        decide(&policy, &limited),
        Decision::Retry { after_secs: 30 }
    );
    limited.retries_used = 2;
    assert_eq!(
        decide(&policy, &limited),
        Decision::Retry { after_secs: 120 }
    );
    assert_eq!(policy.backoff_for(60), MAX_BACKOFF_SECS);
}

#[test]
fn budgets_end_recovery_so_it_can_never_loop() {
    let policy = Policy::default();
    let mut spent = failure(failure::MODEL_RATE_LIMITED);
    spent.retries_used = policy.max_retries;
    assert!(matches!(decide(&policy, &spent), Decision::Notify(_)));
    let mut moved = failure(failure::REQUIRED_CAPABILITY_UNAVAILABLE);
    moved.reassignments_used = policy.max_reassignments;
    assert!(matches!(decide(&policy, &moved), Decision::Notify(_)));
}

#[test]
fn side_effects_that_occurred_or_are_unknown_stop_automatic_recovery() {
    let policy = Policy::default();
    for effects in [SideEffects::Occurred, SideEffects::Unknown] {
        let mut f = failure(failure::TOOL_TEMPORARILY_UNAVAILABLE);
        f.side_effects = effects;
        assert!(
            matches!(decide(&policy, &f), Decision::Notify(_)),
            "{effects:?}"
        );
    }
    let mut never_started = failure(failure::SESSION_DISCONNECTED);
    (never_started.side_effects, never_started.observed) = (SideEffects::Unknown, true);
    assert!(matches!(
        decide(&policy, &never_started),
        Decision::Retry { .. }
    ));
}

#[test]
fn decisions_for_people_and_unknown_codes_are_never_taken_automatically() {
    let policy = Policy::default();
    for code in [
        failure::PERMISSION_DENIED,
        failure::USER_DECISION_REQUIRED,
        failure::REQUIREMENTS_AMBIGUOUS,
        failure::UNKNOWN_SIDE_EFFECTS,
        failure::UNRECOVERABLE_ERROR,
        "NOT_A_CODE",
    ] {
        assert!(
            matches!(decide(&policy, &failure(code)), Decision::Notify(_)),
            "{code}"
        );
    }
    let mut refused = failure(failure::MODEL_RATE_LIMITED);
    refused.recoverable = false;
    assert!(matches!(decide(&policy, &refused), Decision::Notify(_)));
}

#[test]
fn a_task_that_is_too_old_or_already_cost_too_much_is_not_recovered_again() {
    let policy = Policy {
        max_age_secs: 3600,
        max_cost_microusd: 2_000_000,
        ..Policy::default()
    };
    let mut old = failure(failure::MODEL_RATE_LIMITED);
    old.age_secs = 3600;
    assert_eq!(
        decide(&policy, &old),
        Decision::Notify("the time budget for recovering this task is spent")
    );
    let mut costly = failure(failure::REQUIRED_CAPABILITY_UNAVAILABLE);
    costly.cost_microusd = 2_000_000;
    assert_eq!(
        decide(&policy, &costly),
        Decision::Notify("the cost budget for recovering this task is spent")
    );
    let mut fine = failure(failure::MODEL_RATE_LIMITED);
    (fine.age_secs, fine.cost_microusd) = (3599, 1_999_999);
    assert!(matches!(decide(&policy, &fine), Decision::Retry { .. }));
    let unlimited = Policy {
        max_age_secs: 0,
        ..Policy::default()
    };
    old.age_secs = u64::MAX;
    assert!(
        matches!(decide(&unlimited, &old), Decision::Retry { .. }),
        "0 switches a budget off"
    );
}

#[test]
fn the_policy_reads_its_variables_and_caps_them() {
    let off = Policy::from_values(Some("0"), None, None, None);
    assert!(!off.enabled);
    assert!(matches!(
        decide(&off, &failure(failure::MODEL_RATE_LIMITED)),
        Decision::Notify(_)
    ));
    let wild = Policy::from_values(None, Some("9999"), Some("x"), Some("99999"));
    assert_eq!(wild.max_retries, BUDGET_CEILING);
    assert_eq!(wild.max_reassignments, DEFAULT_MAX_REASSIGNMENTS);
    assert_eq!(wild.backoff_secs, MAX_BACKOFF_SECS);
}
