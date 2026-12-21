//! The usage feed against a scripted opencode: what it reads, what it writes, how long it may take and that it can
//! never fail a tick. Every path is a temp folder.
use super::requester_tests::register;
use super::usage_feed::{FEED_DEADLINE, FEED_EVERY, Feed, State, feed_with};
use super::usage_feed_test_support::*;
use super::*;
use std::sync::atomic::Ordering;

#[test]
fn a_disabled_meter_makes_no_calls_and_creates_nothing() {
    let rig = Rig::new("off", 0);
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 100, Some(COPILOT));
    let mut st = rig.state();
    let report = feed_with(&mut d, &mut st, &clock(Instant::now(), 0), &rig.env());
    assert!(!report.ran);
    assert_eq!(rig.script.calls.load(Ordering::SeqCst), 0);
    assert!(!rig.dir.join("usage").exists(), "no ledger folder");
}

#[test]
fn the_first_sighting_is_seeded_and_the_next_one_adds_exactly_the_delta() {
    let rig = Rig::new("seed", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 50_000, Some(COPILOT));
    let (mut st, base) = (rig.state(), Instant::now());
    let first = feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    assert!(
        (first.ran, first.fed, first.appended) == (true, 1, 0),
        "{first:?}"
    );
    assert_eq!(rig.row_count(), 0, "the lifetime total is not billed");
    rig.script.set("ses-1", 50_120, Some(COPILOT));
    let second = feed_with(&mut d, &mut st, &clock(base, 31), &rig.env());
    assert_eq!(second.appended, 1);
    assert_eq!(rig.billed(), 120);
}

#[test]
fn another_provider_and_a_session_without_provider_info_add_no_row() {
    let rig = Rig::new("provider", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    for s in ["a", "b", "c"] {
        register(&d, "build", s);
    }
    rig.script.set("a", 10, Some("openai/gpt-5"));
    rig.script.set("b", 10, None);
    rig.script.set("c", 10, Some("no-slash"));
    let (mut st, base) = (rig.state(), Instant::now());
    feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    for (s, model) in [
        ("a", Some("openai/gpt-5")),
        ("b", None),
        ("c", Some("no-slash")),
    ] {
        rig.script.set(s, 500, model);
    }
    let second = feed_with(&mut d, &mut st, &clock(base, 31), &rig.env());
    assert_eq!(second.appended, 0);
    assert_eq!(rig.row_count(), 0);
}

#[test]
fn a_failing_session_does_not_stop_the_others_and_is_logged_once() {
    let rig = Rig::new("fail", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    for s in ["a-bad", "b-good"] {
        register(&d, "build", s);
    }
    rig.script.failing.lock().unwrap().insert("a-bad".into());
    rig.script.set("b-good", 10, Some(COPILOT));
    let (mut st, base) = (rig.state(), Instant::now());
    feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    rig.script.set("b-good", 40, Some(COPILOT));
    feed_with(&mut d, &mut st, &clock(base, 31), &rig.env());
    assert_eq!(rig.billed(), 30, "the good session was fed on both runs");
    let lines: Vec<_> = st
        .lines()
        .iter()
        .filter(|l| l.contains("usage read failed"))
        .collect();
    assert_eq!(lines.len(), 1, "{:?}", st.lines());
    assert!(
        !st.lines().iter().any(|l| l.contains("a-bad")),
        "no session id in a log line"
    );
}

#[test]
fn a_busy_ledger_returns_within_the_deadline_without_a_panic() {
    let rig = Rig::new("busy", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 10, Some(COPILOT));
    std::fs::create_dir_all(rig.dir.join("usage")).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(rig.dir.join("usage/ledger.lock"))
        .unwrap();
    held.lock().unwrap();
    let started = Instant::now();
    let mut st = rig.state();
    let report = feed_with(&mut d, &mut st, &clock(Instant::now(), 0), &rig.env());
    assert!(
        started.elapsed() < FEED_DEADLINE + Duration::from_millis(400),
        "{:?}",
        started.elapsed()
    );
    assert!(report.busy, "{report:?}");
    assert!(
        st.lines().iter().any(|l| l.contains("usage ledger busy")),
        "{:?}",
        st.lines()
    );
    drop(held);
}

#[test]
fn many_slow_sessions_stop_at_the_deadline_and_the_next_run_resumes_where_it_stopped() {
    let rig = Rig::new("deadline", 600);
    rig.enable("");
    let mut d = rig.dispatcher();
    let ids: Vec<String> = (0..6).map(|n| format!("s{n}")).collect();
    for id in &ids {
        register(&d, "build", id);
        rig.script.set(id, 10, Some(COPILOT));
    }
    let (mut st, base) = (rig.state(), Instant::now());
    let started = Instant::now();
    let one = feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    assert!(
        started.elapsed() < FEED_DEADLINE + Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
    assert!(one.fed < 6 && one.fed >= 2, "{one:?}");
    // the call that ran out of time was abandoned; by the next real run (30 s later) it has long finished
    std::thread::sleep(Duration::from_millis(700));
    let two = feed_with(&mut d, &mut st, &clock(base, 31), &rig.env());
    let asked = rig.script.asked.lock().unwrap().clone();
    let reached = one.fed + 1;
    assert_eq!(
        asked[reached], ids[reached],
        "the second run starts after the session the first one reached: {asked:?}"
    );
    assert!(two.fed >= 1, "{one:?} {two:?}");
}

#[test]
fn an_invalid_settings_file_makes_no_calls_and_is_logged_once_per_change() {
    let rig = Rig::new("invalid", 0);
    std::fs::write(
        rig.dir.join("usage.json"),
        r#"{"enabled":true,"colour":"red"}"#,
    )
    .unwrap();
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 10, Some(COPILOT));
    let (mut st, base) = (rig.state(), Instant::now());
    for n in 0..3 {
        feed_with(&mut d, &mut st, &clock(base, n * 31), &rig.env());
    }
    assert_eq!(rig.script.calls.load(Ordering::SeqCst), 0);
    let invalid = |st: &State| {
        st.lines()
            .iter()
            .filter(|l| l.contains("usage.json is invalid"))
            .count()
    };
    assert_eq!(invalid(&st), 1);
    std::fs::write(
        rig.dir.join("usage.json"),
        r#"{"enabled":true,"colour":"blue","x":1}"#,
    )
    .unwrap();
    feed_with(&mut d, &mut st, &clock(base, 200), &rig.env());
    assert_eq!(invalid(&st), 2, "a changed file is logged again");
    assert_eq!(
        st.loads(),
        2,
        "the file is parsed once per change, not once per run"
    );
}

#[test]
fn a_restart_and_a_second_dispatcher_never_double_count() {
    let rig = Rig::new("restart", 0);
    rig.enable("");
    let mut first = rig.dispatcher();
    register(&first, "build", "ses-1");
    rig.script.set("ses-1", 1_000, Some(COPILOT));
    let (mut st1, base) = (rig.state(), Instant::now());
    feed_with(&mut first, &mut st1, &clock(base, 0), &rig.env());
    rig.script.set("ses-1", 1_050, Some(COPILOT));
    // the dispatcher restarts: a new connection, no memory of the old run
    drop(first);
    let (mut again, mut st2) = (rig.dispatcher(), rig.state());
    feed_with(&mut again, &mut st2, &clock(base, 5), &rig.env());
    assert_eq!(rig.billed(), 50);
    // and a second dispatcher (another process in real life) reports the same totals
    let (mut other, mut st3) = (rig.dispatcher(), rig.state());
    feed_with(&mut other, &mut st3, &clock(base, 6), &rig.env());
    feed_with(&mut again, &mut st2, &clock(base, 40), &rig.env());
    assert_eq!(rig.billed(), 50, "each delta once");
}

#[test]
fn two_feeds_racing_add_each_delta_once() {
    let rig = Rig::new("race", 0);
    rig.enable("");
    {
        let mut d = rig.dispatcher();
        register(&d, "build", "ses-1");
        rig.script.set("ses-1", 100, Some(COPILOT));
        feed_with(
            &mut d,
            &mut rig.state(),
            &clock(Instant::now(), 0),
            &rig.env(),
        );
    }
    rig.script.set("ses-1", 160, Some(COPILOT));
    let handles: Vec<_> = (0..2)
        .map(|n| {
            let (dir, script) = (rig.dir.clone(), rig.script.clone());
            let env = rig.env();
            std::thread::spawn(move || {
                let helper = Rig { dir, script };
                let mut d = helper.dispatcher();
                let mut st = helper.state();
                std::mem::forget(helper);
                feed_with(&mut d, &mut st, &clock(Instant::now(), 31 + n), &env)
            })
        })
        .collect();
    handles.into_iter().for_each(|h| {
        h.join().unwrap();
    });
    assert_eq!(rig.billed(), 60);
}

#[test]
fn it_runs_at_most_once_per_interval() {
    let rig = Rig::new("interval", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 1, Some(COPILOT));
    let (mut st, base) = (rig.state(), Instant::now());
    assert!(feed_with(&mut d, &mut st, &clock(base, 0), &rig.env()).ran);
    assert!(!feed_with(&mut d, &mut st, &clock(base, 10), &rig.env()).ran);
    assert!(
        !feed_with(
            &mut d,
            &mut st,
            &clock(base, FEED_EVERY.as_secs() - 1),
            &rig.env()
        )
        .ran
    );
    assert!(
        feed_with(
            &mut d,
            &mut st,
            &clock(base, FEED_EVERY.as_secs()),
            &rig.env()
        )
        .ran
    );
    assert_eq!(rig.script.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn the_fed_event_is_rate_limited_and_carries_counts_only() {
    let rig = Rig::new("event", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "secret-session-id");
    let (mut st, base) = (rig.state(), Instant::now());
    let mut total = 100;
    rig.script.set("secret-session-id", total, Some(COPILOT));
    feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    let events = |d: &Dispatcher| -> Vec<String> {
        let mut q = d
            .conn
            .prepare("SELECT detail FROM events WHERE kind = 'usage_fed'")
            .unwrap();
        q.query_map([], |r| r.get::<_, Option<String>>(0))
            .unwrap()
            .flatten()
            .flatten()
            .collect()
    };
    for secs in [31u64, 120, 300, 700] {
        total += 10;
        rig.script.set("secret-session-id", total, Some(COPILOT));
        feed_with(&mut d, &mut st, &clock(base, secs), &rig.env());
    }
    let seen = events(&d);
    assert_eq!(
        seen.len(),
        2,
        "one at the first append, the next after ten minutes: {seen:?}"
    );
    assert!(
        seen.iter()
            .all(|e| e.starts_with("sessions=") && !e.contains("secret")),
        "{seen:?}"
    );
}

#[test]
fn a_hung_opencode_call_is_abandoned_at_the_deadline_and_never_stacks() {
    let rig = Rig::new("hung", 3_000);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 10, Some(COPILOT));
    let (mut st, base) = (rig.state(), Instant::now());
    let started = Instant::now();
    let one = feed_with(&mut d, &mut st, &clock(base, 0), &rig.env());
    assert!(
        started.elapsed() < FEED_DEADLINE + Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    assert!(one.slow, "{one:?}");
    let again = Instant::now();
    let two = feed_with(&mut d, &mut st, &clock(base, 31), &rig.env());
    assert!(again.elapsed() < Duration::from_millis(500));
    assert!(
        two.slow,
        "the abandoned call is still running: no second one starts"
    );
    assert_eq!(
        rig.script.calls.load(Ordering::SeqCst),
        1,
        "never more than one helper alive"
    );
}

#[test]
fn a_panicking_backend_is_a_lost_answer_not_a_panic() {
    let rig = Rig::new("panic", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.panics.store(true, Ordering::SeqCst);
    let mut st = rig.state();
    let report = feed_with(&mut d, &mut st, &clock(Instant::now(), 0), &rig.env());
    assert!(report.ran && report.fed == 0, "{report:?}");
    assert_eq!(rig.row_count(), 0);
    assert!(
        !st.lines().iter().any(|l| l.contains("secret")),
        "{:?}",
        st.lines()
    );
}

#[test]
fn the_real_stage_feeds_the_ledger_through_an_injected_environment() {
    let rig = Rig::new("stage", 0);
    rig.enable("");
    let mut d = rig.dispatcher();
    register(&d, "build", "ses-1");
    rig.script.set("ses-1", 1_000, Some(COPILOT));
    let (base, step) = (Instant::now(), std::sync::atomic::AtomicU64::new(0));
    d.feed = Feed {
        state: rig.state(),
        env: rig.env(),
        clock: Box::new(move || clock(base, step.fetch_add(31, Ordering::SeqCst))),
    };
    d.feed_usage().unwrap();
    rig.script.set("ses-1", 1_075, Some(COPILOT));
    d.feed_usage().unwrap();
    assert_eq!(rig.row_count(), 1);
    assert_eq!(rig.billed(), 75);
}
