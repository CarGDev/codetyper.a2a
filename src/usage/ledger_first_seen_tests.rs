//! A session the ledger has never seen is not billed for its whole life: it is seeded, unless it was created inside the
//! current cycle.
use super::ledger::{FirstSeen, Ledger};
use super::ledger_test_support::*;

fn first(l: &Ledger, session: &str, total: i64, seen: FirstSeen) -> bool {
    l.ingest(session, PROVIDER, MODEL, &usage(total), at(10), seen)
        .unwrap()
        .appended
}

#[test]
fn an_old_session_is_seeded_and_only_what_comes_after_is_counted() {
    let t = Temp::new("old");
    let l = t.ledger();
    assert!(
        !first(&l, "old", 50_000, FirstSeen::Seed),
        "no row for the lifetime total"
    );
    assert!(first(&l, "old", 50_120, FirstSeen::Seed));
    assert_eq!(rows(&l).last().unwrap().input, 120);
    assert_eq!(billed(&l), 120);
}

#[test]
fn seed_is_the_default_choice_and_a_session_created_before_the_cycle_seeds_too() {
    let t = Temp::new("before");
    let l = t.ledger();
    let before = FirstSeen::FromCreated(day_start(1) - chrono::Duration::seconds(1));
    assert!(!first(&l, "s", 9_000, before));
    assert!(first(&l, "s", 9_010, before));
    assert_eq!(billed(&l), 10);
}

#[test]
fn a_session_created_inside_the_cycle_counts_its_whole_cumulative() {
    let t = Temp::new("inside");
    let l = t.ledger();
    assert!(first(&l, "new", 700, FirstSeen::FromCreated(at(3))));
    assert_eq!(billed(&l), 700);
}

#[test]
fn a_session_created_exactly_at_the_cycle_start_counts() {
    let t = Temp::new("edge");
    let l = t.ledger();
    assert!(first(&l, "edge", 300, FirstSeen::FromCreated(day_start(1))));
    assert_eq!(billed(&l), 300);
}

#[test]
fn another_providers_first_sighting_is_seeded_too() {
    let t = Temp::new("provider");
    let l = t.ledger();
    assert!(
        !l.ingest("s", PROVIDER, "openai/gpt-5", &usage(500), at(10), fresh())
            .unwrap()
            .appended
    );
    assert!(
        first(&l, "s", 560, FirstSeen::Seed),
        "after the seed only the new tokens count"
    );
    assert_eq!(billed(&l), 60);
}

#[test]
fn a_seeded_baseline_survives_a_restart_and_a_crash() {
    let t = Temp::new("restart");
    assert!(!first(&t.ledger(), "s", 50_000, FirstSeen::Seed));
    let again = t.ledger();
    let failed = again.ingest_with(
        "s",
        PROVIDER,
        MODEL,
        &usage(50_100),
        at(10),
        FirstSeen::Seed,
        &|| Err("crash".into()),
    );
    assert!(failed.is_err());
    assert!(
        !first(&t.ledger(), "s", 50_100, FirstSeen::Seed),
        "the crashed row is recovered, not repeated"
    );
    assert!(first(&t.ledger(), "s", 50_150, FirstSeen::Seed));
    assert_eq!(billed(&t.ledger()), 100 + 50);
}

#[test]
fn without_a_cycle_a_created_session_is_seeded_not_guessed() {
    let t = Temp::new("nocycle");
    let l = Ledger::new(t.dir());
    assert!(!first(&l, "s", 400, FirstSeen::FromCreated(at(5))));
}
