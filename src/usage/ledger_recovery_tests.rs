//! Crash recovery: after a crash between the append and the baseline write, or a lost baseline, the baseline is SET from
//! the cumulative stored in the last row of each session, so the next real ingest adds exactly the right delta.
use super::ledger::{Ledger, LedgerError};
use super::ledger_test_support::*;

fn crash(l: &Ledger, session: &str, total: i64) {
    let failed = l.ingest_with(
        session,
        PROVIDER,
        MODEL,
        &usage(total),
        at(10),
        fresh(),
        &|| Err("crash".into()),
    );
    assert!(
        matches!(failed, Err(LedgerError::Injected(_))),
        "{failed:?}"
    );
}

#[test]
fn a_crash_after_a_counter_reset_does_not_double_count() {
    let t = Temp::new("reset-crash");
    let l = t.ledger();
    assert!(put(&l, "s", 1_000, at(10)));
    crash(&l, "s", 40);
    assert!(!put(&l, "s", 40, at(10)), "the replay is skipped");
    assert_eq!(billed(&l), 1_040);
    assert!(put(&l, "s", 90, at(10)));
    assert_eq!(
        rows(&l).last().unwrap().input,
        50,
        "exactly the new tokens, not 90 and not 0"
    );
    assert_eq!(billed(&l), 1_090);
}

#[test]
fn a_deleted_baseline_is_rebuilt_from_the_cumulative_of_the_last_row() {
    let t = Temp::new("lost");
    let l = t.ledger();
    put(&l, "s", 100, at(10));
    put(&l, "s", 160, at(10));
    std::fs::remove_file(t.file("baseline.json")).unwrap();
    assert!(!put(&l, "s", 160, at(10)), "nothing is billed again");
    assert_eq!(billed(&l), 160);
    assert!(put(&l, "s", 200, at(10)));
    assert_eq!(rows(&l).last().unwrap().input, 40);
}

#[test]
fn a_deleted_baseline_with_a_reset_in_the_history_is_still_exact() {
    let t = Temp::new("lost-reset");
    let l = t.ledger();
    put(&l, "s", 1_000, at(10));
    put(&l, "s", 40, at(10));
    put(&l, "s", 90, at(10));
    std::fs::remove_file(t.file("baseline.json")).unwrap();
    assert!(!put(&l, "s", 90, at(10)));
    assert!(put(&l, "s", 100, at(10)));
    assert_eq!(billed(&l), 1_000 + 40 + 50 + 10);
}

#[test]
fn a_crash_then_a_rotation_before_the_recovery_keeps_the_baseline_right() {
    let t = Temp::new("rotated");
    let l = t.ledger();
    put(&l, "s", 100, at(10));
    crash(&l, "s", 130);
    std::fs::rename(t.file("ledger.jsonl"), t.file("ledger.jsonl.1")).unwrap();
    assert!(
        !put(&l, "s", 130, at(10)),
        "the row in the rotated file is still found"
    );
    assert!(put(&l, "s", 150, at(10)));
    assert_eq!(billed(&l), 150);
}

#[test]
fn two_sessions_that_crashed_are_both_recovered() {
    let t = Temp::new("two");
    let l = t.ledger();
    crash(&l, "a", 70);
    crash(&l, "b", 30);
    assert!(!put(&l, "a", 70, at(10)));
    assert!(!put(&l, "b", 30, at(10)));
    assert!(put(&l, "a", 75, at(10)));
    assert!(put(&l, "b", 32, at(10)));
    assert_eq!(billed(&l), 70 + 30 + 5 + 2);
}

#[test]
fn every_new_row_carries_the_version_and_the_cumulative() {
    let t = Temp::new("cum");
    let l = t.ledger();
    put(&l, "s", 100, at(10));
    put(&l, "s", 130, at(10));
    let r = rows(&l);
    assert!(r.iter().all(|row| row.v == 2));
    let cum = r[1].cum.as_ref().unwrap();
    assert_eq!((cum.input, cum.output), (130, 0));
}
