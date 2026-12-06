use super::*;

const NOW: i64 = 1_000_000;

fn row() -> Row {
    Row {
        status: RowStatus::Pending,
        attempts: 0,
        next_attempt_at_ms: NOW,
        reopen_attempts: 0,
    }
}

fn world() -> World {
    World {
        requester_sessions: 0,
        hop_capped: false,
        folder_reopens_last_hour: 0,
    }
}

#[test]
fn the_backoff_doubles_from_15_seconds_and_caps_at_5_minutes() {
    let seconds: Vec<u64> = (0..8).map(|n| backoff_ms(n) / 1000).collect();
    assert_eq!(seconds, [15, 30, 60, 120, 240, 300, 300, 300]);
    assert_eq!(backoff_ms(u32::MAX), BACKOFF_CAP_MS);
}

#[test]
fn a_single_requester_session_gets_the_delivery() {
    let world = World {
        requester_sessions: 1,
        ..world()
    };
    assert_eq!(next_step(&row(), &world, NOW), Step::Deliver);
}

#[test]
fn a_row_that_is_not_pending_gets_no_step() {
    let world = World {
        requester_sessions: 1,
        ..world()
    };
    for status in [RowStatus::Delivered, RowStatus::Delivering, RowStatus::Dead] {
        let row = Row { status, ..row() };
        assert_eq!(next_step(&row, &world, NOW), Step::Idle, "{status:?}");
    }
}

#[test]
fn a_row_not_yet_due_waits_until_its_time() {
    let row = Row {
        next_attempt_at_ms: NOW + 1,
        ..row()
    };
    let world = World {
        requester_sessions: 1,
        ..world()
    };
    assert_eq!(
        next_step(&row, &world, NOW),
        Step::Wait { until_ms: NOW + 1 }
    );
    assert_eq!(next_step(&row, &world, NOW + 1), Step::Deliver);
}

#[test]
fn no_session_and_no_reopen_yet_reopens_once() {
    assert_eq!(next_step(&row(), &world(), NOW), Step::Reopen);
}

#[test]
fn no_session_after_a_reopen_gives_up_and_keeps_the_result_in_the_hub() {
    let row = Row {
        reopen_attempts: 1,
        ..row()
    };
    let step = next_step(&row, &world(), NOW);
    assert_eq!(step, Step::GiveUp(GiveUpReason::ReopenProducedNoSession));
    assert_eq!(
        GiveUpReason::ReopenProducedNoSession.reason(),
        "reopen did not produce a session"
    );
}

#[test]
fn a_session_found_after_a_reopen_is_still_delivered_to() {
    let row = Row {
        reopen_attempts: 1,
        ..row()
    };
    let world = World {
        requester_sessions: 1,
        ..world()
    };
    assert_eq!(next_step(&row, &world, NOW), Step::Deliver);
}

#[test]
fn two_requester_sessions_hold_the_row_and_never_reopen() {
    let world = World {
        requester_sessions: 2,
        ..world()
    };
    let step = next_step(&row(), &world, NOW);
    assert_eq!(step, Step::Hold(HoldReason::TwoRequesterSessions));
    assert_eq!(
        HoldReason::TwoRequesterSessions.reason(),
        "two requester sessions"
    );
    assert_eq!(HoldReason::TwoRequesterSessions.suggestion(), None);
}

#[test]
fn a_hop_capped_context_holds_even_with_a_session_and_suggests_oc_continue() {
    for requester_sessions in [0, 1, 2] {
        let world = World {
            requester_sessions,
            hop_capped: true,
            ..world()
        };
        assert_eq!(
            next_step(&row(), &world, NOW),
            Step::Hold(HoldReason::HopCap),
            "{requester_sessions} sessions"
        );
    }
    assert_eq!(HoldReason::HopCap.reason(), "hop cap");
    assert_eq!(HoldReason::HopCap.suggestion(), Some("oc continue"));
}

#[test]
fn the_folder_reopen_cap_holds_instead_of_reopening() {
    let under = World {
        folder_reopens_last_hour: FOLDER_REOPEN_CAP_PER_HOUR - 1,
        ..world()
    };
    assert_eq!(next_step(&row(), &under, NOW), Step::Reopen);
    let at_cap = World {
        folder_reopens_last_hour: FOLDER_REOPEN_CAP_PER_HOUR,
        ..world()
    };
    let step = next_step(&row(), &at_cap, NOW);
    assert_eq!(step, Step::Hold(HoldReason::ReopenCap));
    assert_eq!(HoldReason::ReopenCap.reason(), "reopen cap");
}

#[test]
fn the_folder_cap_never_blocks_delivery_to_an_existing_session() {
    let world = World {
        requester_sessions: 1,
        folder_reopens_last_hour: 99,
        ..world()
    };
    assert_eq!(next_step(&row(), &world, NOW), Step::Deliver);
}

#[test]
fn the_row_cap_is_checked_before_the_folder_cap() {
    let row = Row {
        reopen_attempts: ROW_REOPEN_CAP,
        ..row()
    };
    let world = World {
        folder_reopens_last_hour: FOLDER_REOPEN_CAP_PER_HOUR,
        ..world()
    };
    assert_eq!(
        next_step(&row, &world, NOW),
        Step::GiveUp(GiveUpReason::ReopenProducedNoSession)
    );
}
