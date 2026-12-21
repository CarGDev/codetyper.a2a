//! The re-check findings of the ledger: rows without totals never back-bill, a bogus creation time is not trusted, the
//! platform's own `O_NOFOLLOW` is used, a baseline keeps fields it does not know, and the reading paths agree.
use super::config::UsageConfig;
use super::ledger::{FirstSeen, Ledger, Warn};
use super::ledger_test_support::*;
use chrono::{FixedOffset, TimeZone, Utc};

const V1_ROW: &str = "{\"seq\":1,\"ts\":\"2026-12-05T00:00:00Z\",\"session\":\"s\",\"provider\":\"github-copilot\",\"model\":\"gpt-5\",\"input\":100,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null}\n";

fn write_ledger(t: &Temp, text: &str) {
    std::fs::create_dir_all(t.dir()).unwrap();
    std::fs::write(t.file("ledger.jsonl"), text).unwrap();
}

fn ingest(l: &Ledger, total: i64) -> (bool, Option<Warn>) {
    let out = l
        .ingest("s", PROVIDER, MODEL, &usage(total), at(10), FirstSeen::Seed)
        .unwrap();
    (out.appended, out.warn)
}

#[test]
fn v1_rows_and_a_lost_baseline_never_back_bill_the_pre_seed_lifetime() {
    let t = Temp::new("v1-lost");
    write_ledger(&t, V1_ROW);
    let l = t.ledger();
    let (appended, warn) = ingest(&l, 80_000);
    assert!(!appended, "re-seeded at the current cumulative, no row");
    assert_eq!(warn, Some(Warn::ApproximateBaseline { lost_tokens: 100 }));
    assert!(ingest(&l, 80_030).0);
    assert_eq!(
        billed(&l),
        100 + 30,
        "the old row plus exactly the new tokens"
    );
}

#[test]
fn a_v1_row_unseen_after_a_crash_is_handled_the_same_way() {
    let t = Temp::new("v1-crash");
    write_ledger(&t, V1_ROW);
    std::fs::write(
        t.file("baseline.json"),
        "{\"last_seq\":0,\"sessions\":{\"s\":{\"input\":79900,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":0.0}}}",
    )
    .unwrap();
    let l = t.ledger();
    assert!(!ingest(&l, 80_000).0);
    assert!(ingest(&l, 80_030).0);
    assert_eq!(billed(&l), 130);
}

#[test]
fn the_last_v2_row_wins_over_older_v1_rows_of_the_same_session() {
    let t = Temp::new("mixed");
    let v2 = "{\"v\":2,\"seq\":2,\"ts\":\"2026-12-06T00:00:00Z\",\"session\":\"s\",\"provider\":\"github-copilot\",\"model\":\"gpt-5\",\"input\":40,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null,\"cum\":{\"input\":500,\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0}}\n";
    write_ledger(&t, &format!("{V1_ROW}{v2}"));
    let l = t.ledger();
    let (appended, warn) = ingest(&l, 500);
    assert!(
        !appended && warn.is_none(),
        "the v2 row's cumulative is the baseline"
    );
    assert!(ingest(&l, 530).0);
    assert_eq!(billed(&l), 100 + 40 + 30);
}

#[test]
fn a_reseeded_session_is_not_counted_from_zero_even_when_created_in_the_cycle() {
    let t = Temp::new("reseed-created");
    write_ledger(&t, V1_ROW);
    let l = t.ledger();
    let out = l
        .ingest(
            "s",
            PROVIDER,
            MODEL,
            &usage(80_000),
            at(10),
            FirstSeen::FromCreated(at(5)),
        )
        .unwrap();
    assert!(!out.appended);
    assert_eq!(billed(&l), 100);
}

#[test]
fn a_creation_time_in_the_future_or_before_the_cycle_is_not_trusted() {
    let cases = [
        ("future", at(10) + chrono::Duration::seconds(1), false),
        ("exactly now", at(10), true),
        ("cycle start", day_start(1), true),
        (
            "one second before",
            day_start(1) - chrono::Duration::seconds(1),
            false,
        ),
        ("epoch garbage", Utc.timestamp_opt(0, 0).unwrap(), false),
    ];
    for (name, created, counts) in cases {
        let t = Temp::new(&format!("created-{}", name.replace(' ', "-")));
        let l = t.ledger();
        let out = l
            .ingest(
                "s",
                PROVIDER,
                MODEL,
                &usage(900),
                at(10),
                FirstSeen::FromCreated(created),
            )
            .unwrap();
        assert_eq!(out.appended, counts, "{name}");
    }
}

#[test]
fn opening_a_symlink_fails_at_the_open_for_every_ledger_file() {
    let t = Temp::new("nofollow2");
    std::fs::create_dir_all(t.dir()).unwrap();
    let real = t.0.join("real");
    std::fs::write(&real, "{}").unwrap();
    for name in ["ledger.jsonl", "baseline.json", "ledger.lock", "usage.json"] {
        std::os::unix::fs::symlink(&real, t.file(name)).unwrap();
        assert!(
            super::ledger_files::open_nofollow(&t.file(name)).is_err(),
            "{name}"
        );
    }
    assert!(super::ledger_files::open_append(&t.file("ledger.jsonl")).is_err());
}

#[test]
fn a_baseline_keeps_the_fields_it_does_not_know_when_it_is_rewritten() {
    let t = Temp::new("baseline-extra");
    std::fs::create_dir_all(t.dir()).unwrap();
    std::fs::write(
        t.file("baseline.json"),
        "{\"v\":9,\"last_seq\":0,\"sessions\":{},\"touched\":{},\"later\":{\"x\":1}}",
    )
    .unwrap();
    put(&t.ledger(), "s", 10, at(10));
    put(&t.ledger(), "s", 25, at(10));
    let text = std::fs::read_to_string(t.file("baseline.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["later"]["x"], 1, "{text}");
    assert_eq!(v["v"], 9, "a newer version is not lowered");
}

fn v2_fixture() -> String {
    let row = |seq: u32, provider: &str, input: u32| {
        format!(
            "{{\"v\":2,\"seq\":{seq},\"ts\":\"2026-12-05T00:00:00Z\",\"session\":\"s{seq}\",\"provider\":\"{provider}\",\"model\":\"gpt-5\",\"input\":{input},\"output\":3,\"reasoning\":0,\"cache_read\":9,\"cache_write\":0,\"cost\":null,\"cum\":{{\"input\":{input},\"output\":3,\"reasoning\":0,\"cache_read\":9,\"cache_write\":0}},\"future\":{{\"a\":1}}}}\n"
        )
    };
    format!(
        "{}{}{}",
        row(1, "github-copilot", 40),
        row(2, "openai", 999),
        row(3, "github-copilot", 60)
    )
}

#[test]
fn the_command_reader_and_the_ledger_agree_on_one_v2_fixture() {
    let t = Temp::new("agree");
    write_ledger(&t, &v2_fixture());
    let cfg = UsageConfig {
        enabled: true,
        ..UsageConfig::default()
    };
    let tz = FixedOffset::east_opt(0).unwrap();
    let now = at(10);
    let (viewed, note) = super::view::totals(&t.dir(), now, tz, &cfg).unwrap();
    let ledgered = t.ledger().totals(now, tz, &cfg).unwrap().tokens;
    assert_eq!((viewed, note), (ledgered, None));
    assert_eq!(
        viewed,
        40 + 3 + 60 + 3,
        "input + output + reasoning of the configured provider"
    );
}

#[test]
fn the_dispatcher_and_the_ledger_never_read_the_display_clock() {
    for (name, src) in [
        (
            "usage_feed.rs",
            include_str!("../../../src/dispatcher/usage_feed.rs"),
        ),
        ("ledger.rs", include_str!("../../../src/usage/ledger.rs")),
        (
            "ledger_files.rs",
            include_str!("../../../src/usage/ledger_files.rs"),
        ),
        (
            "ledger_types.rs",
            include_str!("../../../src/usage/ledger_types.rs"),
        ),
        ("lock.rs", include_str!("../../../src/usage/lock.rs")),
    ] {
        assert!(
            !src.contains("A2A_USAGE_NOW"),
            "{name} must not read the display clock"
        );
    }
}

#[test]
fn a_reset_right_after_seeding_counts_the_new_counter_and_a_regrown_one_undercounts() {
    // the inherent limit: a counter that reset and grew past its old value looks like growth
    let t = Temp::new("reset-after-seed");
    let l = t.ledger();
    assert!(!ingest(&l, 1_000).0);
    assert!(ingest(&l, 40).0, "a visible reset counts from zero");
    assert_eq!(billed(&l), 40);
    let u = t.ledger();
    assert!(ingest(&u, 1_200).0);
    assert_eq!(
        billed(&u),
        40 + 1_160,
        "documented: the reset that was not seen is counted as growth"
    );
}

#[test]
fn a_lost_baseline_after_another_providers_ingest_bills_nothing() {
    let t = Temp::new("other-lost");
    let l = t.ledger();
    assert!(
        !l.ingest(
            "s",
            PROVIDER,
            "openai/gpt-5",
            &usage(500),
            at(10),
            FirstSeen::Seed
        )
        .unwrap()
        .appended
    );
    std::fs::remove_file(t.file("baseline.json")).unwrap();
    assert!(
        !l.ingest(
            "s",
            PROVIDER,
            "openai/gpt-5",
            &usage(600),
            at(10),
            FirstSeen::Seed
        )
        .unwrap()
        .appended
    );
    assert_eq!(billed(&l), 0);
}
