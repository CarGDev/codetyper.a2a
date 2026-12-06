//! A bounded lock (Busy), forward compatibility, pruning, rotation by cycle, string caps and O_NOFOLLOW.
use super::config::UsageConfig;
use super::ledger::FirstSeen;
use super::ledger::{Ledger, LedgerError, LedgerRow};
use super::ledger_test_support::*;
use chrono::{FixedOffset, TimeZone, Utc};
use std::time::{Duration, Instant};

fn busy_within_bounds(started: Instant) {
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(1_500) && waited < Duration::from_secs(4),
        "{waited:?}"
    );
}

fn hold(t: &Temp) -> std::fs::File {
    std::fs::create_dir_all(t.dir()).unwrap();
    let f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(t.file("ledger.lock"))
        .unwrap();
    f.lock().unwrap();
    f
}

#[test]
fn a_held_lock_makes_every_call_return_busy_in_about_two_seconds() {
    let t = Temp::new("busy");
    let l = t.ledger();
    put(&l, "s", 10, at(10));
    let held = hold(&t);
    let cfg = UsageConfig::default();
    let tz = FixedOffset::east_opt(0).unwrap();
    for call in 0..3 {
        let started = Instant::now();
        let result = match call {
            0 => l
                .ingest("s", PROVIDER, MODEL, &usage(20), at(10), fresh())
                .map(|_| ()),
            1 => l.rows(at(10)).map(|_| ()),
            _ => l.totals(at(10), tz, &cfg).map(|_| ()),
        };
        assert!(
            matches!(result, Err(LedgerError::Busy)),
            "call {call}: {result:?}"
        );
        busy_within_bounds(started);
    }
    drop(held);
    assert!(put(&l, "s", 30, at(10)), "free again");
}

/// Runs inside a child process that holds the lock for a few seconds; does nothing in a normal run.
#[test]
fn worker_that_holds_the_lock() {
    let Ok(dir) = std::env::var("A2A_LEDGER_HOLD_DIR") else {
        return;
    };
    let path = std::path::Path::new(&dir).join("ledger.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .unwrap();
    f.lock().unwrap();
    std::thread::sleep(Duration::from_secs(5));
}

#[test]
fn a_lock_held_by_another_process_is_busy_not_a_hang() {
    let t = Temp::new("busy-proc");
    std::fs::create_dir_all(t.dir()).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(exe)
        .args([
            "usage::ledger_misc_tests::worker_that_holds_the_lock",
            "--exact",
            "--nocapture",
        ])
        .env("A2A_LEDGER_HOLD_DIR", t.dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let probe = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(t.file("ledger.lock"))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.try_lock().is_ok() {
        probe.unlock().unwrap();
        assert!(Instant::now() < deadline, "the child never took the lock");
        std::thread::sleep(Duration::from_millis(20));
    }
    let started = Instant::now();
    let result = t
        .ledger()
        .ingest("s", PROVIDER, MODEL, &usage(5), at(10), fresh());
    assert!(matches!(result, Err(LedgerError::Busy)), "{result:?}");
    busy_within_bounds(started);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_row_written_by_a_newer_binary_with_an_extra_field_is_kept_not_quarantined() {
    let t = Temp::new("forward");
    let l = t.ledger();
    std::fs::create_dir_all(t.dir()).unwrap();
    let row = "{\"v\":3,\"seq\":1,\"ts\":\"2026-12-05T00:00:00Z\",\"session\":\"s\",\"provider\":\"github-copilot\",\"model\":\"gpt-5\",\"input\":7,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null,\"future\":{\"x\":1}}\n";
    std::fs::write(t.file("ledger.jsonl"), row).unwrap();
    std::fs::write(
        t.file("baseline.json"),
        "{\"v\":9,\"last_seq\":1,\"sessions\":{},\"touched\":{},\"later\":true}",
    )
    .unwrap();
    let (rows, warn) = l.rows(at(10)).unwrap();
    assert_eq!((rows.len(), warn), (1, None));
    assert!(
        l.ingest("s", PROVIDER, MODEL, &usage(1), at(10), fresh())
            .unwrap()
            .warn
            .is_none(),
        "the newer baseline is read too"
    );
    let aside = std::fs::read_dir(t.dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
        .count();
    assert_eq!(aside, 0);
}

#[test]
fn sessions_untouched_for_ninety_days_are_dropped_unless_they_have_rows_in_the_cycle() {
    let t = Temp::new("prune");
    let l = t.ledger();
    put(&l, "recent", 10, at(10));
    put(&l, "inside", 10, at(10));
    let old = "2026-08-01T00:00:00Z";
    let base = std::fs::read_to_string(t.file("baseline.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&base).unwrap();
    let zero = serde_json::json!({"input":5,"output":0,"reasoning":0,"cache_read":0,"cache_write":0,"cost":0.0});
    v["sessions"]["stale"] = zero.clone();
    v["sessions"]["inside"] = zero;
    v["touched"]["stale"] = old.into();
    v["touched"]["inside"] = old.into();
    std::fs::write(t.file("baseline.json"), v.to_string()).unwrap();
    put(&l, "recent", 20, at(11));
    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(t.file("baseline.json")).unwrap()).unwrap();
    assert!(after["sessions"].get("stale").is_none(), "{after}");
    assert!(
        after["sessions"].get("inside").is_some(),
        "a session with rows in the cycle stays"
    );
    assert!(after["sessions"].get("recent").is_some());
}

#[test]
fn open_drops_rotated_rows_older_than_the_previous_cycle_and_the_drop_is_visible() {
    let t = Temp::new("keepfrom");
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 12, 0, 0).unwrap();
    let tz = FixedOffset::east_opt(0).unwrap();
    let cfg = UsageConfig {
        enabled: true,
        ..UsageConfig::default()
    };
    // rows from the previous cycle (Nov 15, now Dec 12): still needed, so nothing may be dropped
    let old = Utc.with_ymd_and_hms(2026, 11, 15, 0, 0, 0).unwrap();
    let small = |n: u64| {
        Ledger::open(t.dir(), now, tz, &cfg)
            .unwrap()
            .with_max_bytes(n)
    };
    let l = small(200);
    for n in 1..=6 {
        // seed first (a session created before the cycle), then use some tokens: one old row each
        let id = format!("s{n}");
        l.ingest(&id, PROVIDER, MODEL, &usage(1_000), old, fresh_in_october())
            .unwrap();
        l.ingest(
            &id,
            PROVIDER,
            MODEL,
            &usage(1_000 + n),
            old,
            fresh_in_october(),
        )
        .unwrap();
    }
    assert!(
        t.file("ledger.jsonl.2").exists(),
        "three files are full of old rows"
    );
    let before: Vec<u64> = rows(&l).iter().map(|r| r.seq).collect();
    assert_eq!(
        before[0], 1,
        "nothing was dropped while it was still needed"
    );
    // a month later those rows are older than the previous cycle: the oldest file goes, and its rows with it
    let later = Utc.with_ymd_and_hms(2027, 1, 12, 12, 0, 0).unwrap();
    let l = Ledger::open(t.dir(), later, tz, &cfg)
        .unwrap()
        .with_max_bytes(200);
    l.ingest("new", PROVIDER, MODEL, &usage(9), later, FirstSeen::Seed)
        .unwrap();
    l.ingest("new", PROVIDER, MODEL, &usage(19), later, FirstSeen::Seed)
        .unwrap();
    let after: Vec<LedgerRow> = rows(&l);
    assert!(
        !after.iter().any(|r| r.seq == before[0]),
        "the oldest file's rows are gone: {:?}",
        after.iter().map(|r| r.seq).collect::<Vec<_>>()
    );
    assert!(after.iter().any(|r| r.session == "new"));
}

fn fresh_in_october() -> super::ledger::FirstSeen {
    super::ledger::FirstSeen::FromCreated(Utc.with_ymd_and_hms(2026, 10, 14, 0, 0, 0).unwrap())
}

#[test]
fn long_ids_are_cut_at_a_character_boundary() {
    let t = Temp::new("caps");
    let l = t.ledger();
    let session = format!("{}é", "s".repeat(255));
    let model = format!("github-copilot/{}", "m".repeat(400));
    l.ingest(&session, PROVIDER, &model, &usage(5), at(10), fresh())
        .unwrap();
    let r = &rows(&l)[0];
    assert!(
        r.session.len() <= 256 && r.session.is_char_boundary(r.session.len()),
        "{}",
        r.session.len()
    );
    assert_eq!(r.model.len(), 256);
    assert!(r.provider.len() <= 64);
    assert!(
        !put(&l, &session, 5, at(10)),
        "the same long id is the same session"
    );
}

#[test]
fn opening_a_symlink_with_nofollow_fails_even_after_the_check() {
    let t = Temp::new("nofollow");
    std::fs::create_dir_all(t.dir()).unwrap();
    let real = t.0.join("real");
    std::fs::write(&real, "").unwrap();
    std::os::unix::fs::symlink(&real, t.file("ledger.jsonl")).unwrap();
    assert!(super::ledger_files::open_append(&t.file("ledger.jsonl")).is_err());
}

fn cycle_total(l: &Ledger) -> u64 {
    let cfg = UsageConfig {
        enabled: true,
        ..UsageConfig::default()
    };
    l.totals(
        at(10) + chrono::Duration::seconds(1),
        FixedOffset::east_opt(0).unwrap(),
        &cfg,
    )
    .unwrap()
    .tokens
}

#[test]
fn only_the_configured_provider_counts_in_the_totals() {
    let t = Temp::new("totals");
    let l = t.ledger();
    put(&l, "s", 40, at(10));
    let line = "{\"seq\":2,\"ts\":\"2026-12-05T00:00:00Z\",\"session\":\"x\",\"provider\":\"openai\",\"model\":\"gpt\",\"input\":1000,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null}\n";
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(t.file("ledger.jsonl"))
        .unwrap();
    std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
    assert_eq!(cycle_total(&l), 40);
    let old = "{\"seq\":3,\"ts\":\"2026-11-20T00:00:00Z\",\"session\":\"x\",\"provider\":\"github-copilot\",\"model\":\"gpt\",\"input\":9999,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null}\n";
    std::io::Write::write_all(&mut f, old.as_bytes()).unwrap();
    assert_eq!(
        cycle_total(&l),
        40,
        "a row of the previous cycle does not count"
    );
}
