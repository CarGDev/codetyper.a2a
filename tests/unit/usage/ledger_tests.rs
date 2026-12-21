use super::config::UsageConfig;
use super::ledger::{FirstSeen, Ledger, LedgerError, LedgerRow, Warn};
use crate::opencode::Usage;
use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const PROVIDER: &str = "github-copilot";
const MODEL: &str = "github-copilot/gpt-5";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap()
}

fn at(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
}

/// A session created inside the cycle: its whole cumulative counts.
fn fresh() -> FirstSeen {
    FirstSeen::FromCreated(at(5))
}

/// Ingest, trying again while another thread or process holds the lock (a bounded `Busy` is normal under load).
fn patient(l: &Ledger, session: &str, total: i64) {
    loop {
        match l.ingest(session, PROVIDER, MODEL, &usage(total, 0), now(), fresh()) {
            Err(LedgerError::Busy) => continue,
            other => break other.map(|_| ()).unwrap(),
        }
    }
}

fn usage(input: i64, output: i64) -> Usage {
    Usage {
        input,
        output,
        ..Usage::default()
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("a2a-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn usage_dir(&self) -> PathBuf {
        self.0.join("usage")
    }

    fn ledger(&self) -> Ledger {
        Ledger::new(self.usage_dir()).with_cycle_start(Some(at(1)))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.usage_dir().join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn total_tokens(ledger: &Ledger) -> u64 {
    let cfg = UsageConfig {
        enabled: true,
        ..UsageConfig::default()
    };
    ledger
        .totals(
            now() + chrono::Duration::seconds(1),
            FixedOffset::east_opt(0).unwrap(),
            &cfg,
        )
        .unwrap()
        .tokens
}

fn rows(ledger: &Ledger) -> Vec<LedgerRow> {
    ledger.rows(now()).unwrap().0
}

fn ingest(ledger: &Ledger, session: &str, u: &Usage) -> bool {
    ledger
        .ingest(session, PROVIDER, MODEL, u, now(), fresh())
        .unwrap()
        .appended
}

#[test]
fn a_delta_is_appended_once_and_the_same_totals_add_nothing() {
    let t = Temp::new("dup");
    let l = t.ledger();
    assert!(ingest(&l, "s1", &usage(100, 50)));
    assert!(!ingest(&l, "s1", &usage(100, 50)), "same totals, no row");
    assert!(ingest(&l, "s1", &usage(130, 60)));
    let r = rows(&l);
    assert_eq!(r.len(), 2);
    assert_eq!((r[1].input, r[1].output), (30, 10), "only the difference");
    assert_eq!(total_tokens(&l), 190);
    assert_eq!((r[0].seq, r[1].seq), (1, 2));
    assert_eq!(
        (r[0].provider.as_str(), r[0].model.as_str()),
        (PROVIDER, "gpt-5")
    );
}

#[test]
fn a_counter_reset_counts_from_zero_and_sessions_do_not_mix() {
    let t = Temp::new("reset");
    let l = t.ledger();
    ingest(&l, "a", &usage(1_000, 0));
    ingest(&l, "b", &usage(10, 0));
    ingest(&l, "a", &usage(40, 0));
    ingest(&l, "b", &usage(15, 0));
    assert_eq!(
        total_tokens(&l),
        1_000 + 10 + 40 + 5,
        "the reset of a counts 40 from zero"
    );
}

#[test]
fn a_row_holds_ids_counts_and_a_timestamp_only() {
    let t = Temp::new("shape");
    let l = t.ledger();
    let u = Usage {
        input: 1,
        output: 2,
        reasoning: 3,
        cache_read: 4,
        cache_write: 5,
        cost: 0.5,
        model: Some("secret prompt text".into()),
    };
    l.ingest("sess-1", PROVIDER, MODEL, &u, now(), fresh())
        .unwrap();
    let line = std::fs::read_to_string(t.file("ledger.jsonl")).unwrap();
    assert!(
        !line.contains("secret prompt text"),
        "the model field of Usage is not copied: {line}"
    );
    let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "cache_read",
            "cache_write",
            "cost",
            "cum",
            "input",
            "model",
            "output",
            "provider",
            "reasoning",
            "seq",
            "session",
            "ts",
            "v"
        ]
    );
    assert_eq!(v["ts"], "2026-12-10T12:00:00Z");
    assert_eq!(v["cost"], 0.5);
}

#[test]
fn another_provider_is_ignored_and_its_baseline_still_advances() {
    let t = Temp::new("provider");
    let l = t.ledger();
    let other = l
        .ingest(
            "s",
            PROVIDER,
            "openai/gpt-5",
            &usage(500, 0),
            now(),
            fresh(),
        )
        .unwrap();
    assert!(!other.appended);
    assert!(
        !l.ingest("s", PROVIDER, "no-slash", &usage(600, 0), now(), fresh())
            .unwrap()
            .appended
    );
    assert!(rows(&l).is_empty());
    let base = std::fs::read_to_string(t.file("baseline.json")).unwrap();
    assert!(base.contains("\"s\""), "the baseline moved: {base}");
    assert!(
        ingest(&l, "s", &usage(650, 0)),
        "a later change of model bills only what is new"
    );
    assert_eq!(total_tokens(&l), 50);
}

#[test]
fn a_crash_between_the_append_and_the_baseline_does_not_double_count() {
    let t = Temp::new("crash");
    let l = t.ledger();
    let failed = l.ingest_with(
        "s",
        PROVIDER,
        MODEL,
        &usage(100, 0),
        now(),
        fresh(),
        &|| Err("crash".into()),
    );
    assert!(
        matches!(failed, Err(LedgerError::Injected(_))),
        "{failed:?}"
    );
    assert_eq!(rows(&l).len(), 1, "the row is on disk");
    assert!(!ingest(&l, "s", &usage(100, 0)), "the replay is skipped");
    assert_eq!(rows(&l).len(), 1);
    assert!(ingest(&l, "s", &usage(160, 0)));
    assert_eq!(total_tokens(&l), 160);
    let seqs: Vec<u64> = rows(&l).iter().map(|r| r.seq).collect();
    assert_eq!(seqs, [1, 2]);
}

#[test]
fn eight_threads_never_double_count_and_seq_is_unique() {
    let t = Temp::new("threads");
    let dir = t.usage_dir();
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let l = Ledger::new(dir).with_cycle_start(Some(at(1)));
                for step in 1..=25 {
                    patient(&l, &format!("s{n}"), step * 10);
                    // every thread also reports the same shared totals: one row in all
                    patient(&l, "shared", 7);
                }
            })
        })
        .collect();
    handles.into_iter().for_each(|h| h.join().unwrap());
    let l = t.ledger();
    assert_eq!(total_tokens(&l), 8 * 250 + 7);
    let mut seqs: Vec<u64> = rows(&l).iter().map(|r| r.seq).collect();
    let count = seqs.len();
    assert_eq!(count, 8 * 25 + 1);
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs.len(), count, "no seq twice");
    assert_eq!(seqs.last(), Some(&(count as u64)), "and none skipped");
}

/// Runs inside a child process started by `two_processes_never_double_count`; does nothing in a normal test run.
#[test]
fn worker_for_the_process_test() {
    let (Ok(dir), Ok(who)) = (
        std::env::var("A2A_LEDGER_WORKER_DIR"),
        std::env::var("A2A_LEDGER_WORKER_ID"),
    ) else {
        return;
    };
    let l = Ledger::new(PathBuf::from(dir)).with_cycle_start(Some(at(1)));
    for step in 1..=30 {
        patient(&l, &format!("p{who}"), step * 3);
        patient(&l, "shared-p", 11);
    }
}

fn spawn_worker(dir: &Path, who: &str, umask: Option<&str>) -> std::process::Child {
    let exe = std::env::current_exe().unwrap();
    let test = "usage::ledger_tests::worker_for_the_process_test";
    let mut cmd = match umask {
        Some(mask) => {
            let mut c = std::process::Command::new("sh");
            c.arg("-c")
                .arg(format!("umask {mask} && exec \"$0\" \"$@\""))
                .arg(&exe);
            c
        }
        None => std::process::Command::new(&exe),
    };
    cmd.args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env("A2A_LEDGER_WORKER_DIR", dir)
        .env("A2A_LEDGER_WORKER_ID", who)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn two_processes_never_double_count_and_files_are_private_even_with_a_open_umask() {
    let t = Temp::new("procs");
    let dir = t.usage_dir();
    let mut a = spawn_worker(&dir, "1", Some("000"));
    let mut b = spawn_worker(&dir, "2", None);
    assert!(a.wait().unwrap().success() && b.wait().unwrap().success());
    let l = t.ledger();
    assert_eq!(total_tokens(&l), 2 * 90 + 11);
    let mut seqs: Vec<u64> = rows(&l).iter().map(|r| r.seq).collect();
    let count = seqs.len();
    assert_eq!(count, 2 * 30 + 1);
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs.len(), count);
    let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir.clone()), 0o700);
    for name in ["ledger.jsonl", "baseline.json", "ledger.lock"] {
        assert_eq!(mode(t.file(name)), 0o600, "{name}");
    }
}

#[test]
fn a_corrupt_or_truncated_ledger_line_is_set_aside_and_the_good_lines_stay() {
    let t = Temp::new("corrupt");
    let l = t.ledger();
    ingest(&l, "s", &usage(10, 0));
    ingest(&l, "s", &usage(30, 0));
    let path = t.file("ledger.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("this is not json\n");
    text.push_str("{\"seq\":9,\"ts\":\"2026-12-");
    std::fs::write(&path, text).unwrap();
    let (good, warn) = l.rows(now()).unwrap();
    assert_eq!(good.len(), 2);
    assert_eq!(warn, Some(Warn::CorruptLedger { lines: 2 }));
    let aside: Vec<_> = std::fs::read_dir(t.usage_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ledger.jsonl.corrupt-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    let kept = std::fs::read_to_string(t.file(&aside[0])).unwrap();
    assert!(
        kept.contains("this is not json") && kept.contains("\"seq\":9"),
        "{kept}"
    );
    assert_eq!(
        rows(&l).len(),
        2,
        "the ledger is clean now and no warning repeats"
    );
    assert!(
        ingest(&l, "s", &usage(40, 0)),
        "the next append starts on a fresh line"
    );
    assert_eq!(total_tokens(&l), 40);
}

#[test]
fn a_corrupt_baseline_is_renamed_and_rebuilt_from_the_ledger_without_double_billing() {
    let t = Temp::new("badbase");
    let l = t.ledger();
    ingest(&l, "s", &usage(100, 0));
    std::fs::write(t.file("baseline.json"), "{ not json").unwrap();
    let out = l
        .ingest("s", PROVIDER, MODEL, &usage(100, 0), now(), fresh())
        .unwrap();
    assert!(!out.appended, "the same totals still add nothing");
    assert_eq!(out.warn, Some(Warn::CorruptBaseline));
    let aside = std::fs::read_dir(t.usage_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("baseline.json.corrupt-")
        })
        .count();
    assert_eq!(aside, 1);
    assert_eq!(total_tokens(&l), 100);
}

#[test]
fn a_symlinked_usage_dir_or_file_is_refused() {
    let t = Temp::new("links");
    let real = t.0.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, t.usage_dir()).unwrap();
    let l = t.ledger();
    assert!(matches!(
        l.ingest("s", PROVIDER, MODEL, &usage(1, 0), now(), fresh()),
        Err(LedgerError::Symlink(_))
    ));
    assert!(
        std::fs::read_dir(&real).unwrap().next().is_none(),
        "nothing written through the link"
    );
    std::fs::remove_file(t.usage_dir()).unwrap();
    let l = t.ledger();
    ingest(&l, "s", &usage(1, 0));
    std::fs::remove_file(t.file("ledger.jsonl")).unwrap();
    let elsewhere = t.0.join("elsewhere.jsonl");
    std::fs::write(&elsewhere, "").unwrap();
    std::os::unix::fs::symlink(&elsewhere, t.file("ledger.jsonl")).unwrap();
    assert!(matches!(
        l.ingest("s", PROVIDER, MODEL, &usage(5, 0), now(), fresh()),
        Err(LedgerError::Symlink(_))
    ));
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "");
}

#[test]
fn rotation_keeps_the_totals_and_never_keeps_more_than_three_files() {
    let t = Temp::new("rotate");
    let l = t.ledger().with_max_bytes(300);
    for step in 1..=12 {
        l.ingest("s", PROVIDER, MODEL, &usage(step * 10, 0), at(10), fresh())
            .unwrap();
    }
    assert!(t.file("ledger.jsonl.1").exists(), "rotated");
    assert_eq!(total_tokens(&l), 120);
    assert!(!t.file("ledger.jsonl.3").exists());
    let seqs: Vec<u64> = rows(&l).iter().map(|r| r.seq).collect();
    assert_eq!(
        seqs,
        (1..=12).collect::<Vec<u64>>(),
        "seq continues across the files"
    );
}

#[test]
fn the_oldest_file_is_dropped_only_when_it_is_older_than_what_is_still_needed() {
    let t = Temp::new("drop");
    let keep_all = t.ledger().with_max_bytes(200);
    let mut warned = false;
    for step in 1..=20 {
        let out = keep_all
            .ingest("s", PROVIDER, MODEL, &usage(step, 0), at(10), fresh())
            .unwrap();
        warned |= out.warn == Some(Warn::RotationSkipped);
    }
    assert!(
        warned,
        "with three full files and nothing old enough, rotation is skipped and said so"
    );
    assert!(!t.file("ledger.jsonl.3").exists());
    assert_eq!(
        total_tokens(&keep_all),
        20,
        "one token per step, none lost or counted twice"
    );
    let dropping = t.ledger().with_max_bytes(200).with_keep_from(Some(at(11)));
    dropping
        .ingest("s", PROVIDER, MODEL, &usage(500, 0), at(12), fresh())
        .unwrap();
    assert!(!t.file("ledger.jsonl.3").exists());
}

#[test]
fn odd_numbers_saturate_and_never_panic() {
    let t = Temp::new("odd");
    let l = t.ledger();
    assert!(!ingest(&l, "zero", &usage(0, 0)));
    assert!(
        !ingest(&l, "neg", &usage(-5, -7)),
        "a negative counter is nothing"
    );
    assert!(ingest(&l, "big", &usage(i64::MAX, i64::MAX)));
    assert!(ingest(&l, "big2", &usage(i64::MAX, i64::MAX)));
    assert_eq!(total_tokens(&l), u64::MAX, "the sum saturates exactly");
    let rows = rows(&l);
    assert_eq!(rows.len(), 2);
}

#[test]
fn a_clock_that_went_backwards_is_accepted_and_flagged() {
    let t = Temp::new("clock");
    let l = t.ledger();
    l.ingest("s", PROVIDER, MODEL, &usage(10, 0), at(12), fresh())
        .unwrap();
    let out = l
        .ingest("s", PROVIDER, MODEL, &usage(20, 0), at(11), fresh())
        .unwrap();
    assert!(out.appended);
    assert_eq!(out.warn, Some(Warn::ClockBackwards));
}
