use super::config::{ConfigError, UsageConfig};
use super::render::{Level, render};
use super::window::{Row, WindowError, cycle, matches_provider, next_reset, total};
use chrono::{DateTime, FixedOffset, TimeZone, Utc};

fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
}

fn tz(hours: i32) -> FixedOffset {
    FixedOffset::east_opt(hours * 3600).unwrap()
}

fn start(now: DateTime<Utc>, offset: i32, day: u32) -> DateTime<Utc> {
    cycle(now, tz(offset), day).unwrap().start
}

#[test]
fn the_cycle_starts_on_the_reset_day_at_local_midnight() {
    assert_eq!(
        start(utc(2026, 12, 15, 12, 0), 0, 1),
        utc(2026, 12, 1, 0, 0)
    );
    assert_eq!(
        start(utc(2026, 12, 1, 0, 0), 0, 1),
        utc(2026, 12, 1, 0, 0),
        "now is exactly the reset instant"
    );
    assert_eq!(
        start(utc(2026, 11, 30, 23, 59), 0, 1),
        utc(2026, 11, 1, 0, 0),
        "one minute before it"
    );
    assert_eq!(
        start(utc(2026, 12, 10, 0, 0), 0, 15),
        utc(2026, 11, 15, 0, 0),
        "before this month's reset day"
    );
    assert_eq!(
        start(utc(2026, 12, 20, 0, 0), 0, 15),
        utc(2026, 12, 15, 0, 0)
    );
}

#[test]
fn month_ends_leap_days_and_the_year_rollover() {
    assert_eq!(
        start(utc(2027, 1, 5, 0, 0), 0, 28),
        utc(2026, 12, 28, 0, 0),
        "January falls back into December"
    );
    assert_eq!(
        next_reset(utc(2026, 12, 29, 0, 0), tz(0), 28).unwrap(),
        utc(2027, 1, 28, 0, 0),
        "December rolls into January"
    );
    assert_eq!(
        next_reset(utc(2026, 12, 15, 0, 0), tz(0), 1).unwrap(),
        utc(2027, 1, 1, 0, 0)
    );
    assert_eq!(
        start(utc(2027, 3, 1, 0, 0), 0, 28),
        utc(2027, 2, 28, 0, 0),
        "Feb 28 in a common year"
    );
    assert_eq!(
        next_reset(utc(2027, 2, 28, 0, 0), tz(0), 28).unwrap(),
        utc(2027, 3, 28, 0, 0)
    );
    assert_eq!(
        start(utc(2028, 2, 29, 12, 0), 0, 28),
        utc(2028, 2, 28, 0, 0),
        "the leap day is inside the Feb 28 cycle"
    );
    assert_eq!(
        next_reset(utc(2028, 2, 29, 12, 0), tz(0), 28).unwrap(),
        utc(2028, 3, 28, 0, 0)
    );
    assert_eq!(start(utc(2028, 3, 1, 0, 0), 0, 1), utc(2028, 3, 1, 0, 0));
}

#[test]
fn a_reset_day_outside_1_to_28_is_an_error_not_a_panic() {
    for day in [0, 29, 30, 31, 99] {
        assert_eq!(
            cycle(utc(2026, 12, 1, 0, 0), tz(0), day),
            Err(WindowError::ResetDay),
            "{day}"
        );
    }
}

#[test]
fn the_local_offset_moves_the_boundary() {
    // 2026-12-01 00:00 at +13 is 2026-11-30 11:00 UTC
    assert_eq!(
        start(utc(2026, 11, 30, 12, 0), 13, 1),
        utc(2026, 11, 30, 11, 0)
    );
    assert_eq!(
        start(utc(2026, 11, 30, 10, 59), 13, 1),
        utc(2026, 10, 31, 11, 0),
        "still the old cycle in UTC"
    );
    // 2026-12-01 00:00 at -11 is 2026-12-01 11:00 UTC
    assert_eq!(
        start(utc(2026, 12, 1, 11, 0), -11, 1),
        utc(2026, 12, 1, 11, 0)
    );
    assert_eq!(
        start(utc(2026, 12, 1, 10, 59), -11, 1),
        utc(2026, 11, 1, 11, 0)
    );
}

fn row(ts: DateTime<Utc>, model: &str, input: u64, output: u64, reasoning: u64) -> Row {
    Row {
        ts,
        model: model.to_string(),
        input,
        output,
        reasoning,
    }
}

#[test]
fn the_total_counts_rows_in_the_window_for_the_provider_only() {
    let now = utc(2026, 12, 15, 0, 0);
    let window = cycle(now, tz(0), 1).unwrap();
    let rows = [
        row(
            utc(2026, 11, 30, 23, 59),
            "github-copilot/gpt-5",
            1_000,
            0,
            0,
        ),
        row(utc(2026, 12, 1, 0, 0), "github-copilot/gpt-5", 10, 20, 30),
        row(
            utc(2026, 12, 14, 0, 0),
            "github-copilot-enterprise/x",
            500,
            0,
            0,
        ),
        row(utc(2026, 12, 14, 0, 0), "openai/x", 500, 0, 0),
        row(utc(2026, 12, 14, 0, 0), "github-copilot/claude", 1, 2, 3),
        row(utc(2026, 12, 15, 0, 0), "github-copilot/gpt-5", 9_999, 0, 0),
    ];
    assert_eq!(
        total(&rows, &window, now, "github-copilot"),
        66,
        "[start, now): start counts, now and earlier cycles do not"
    );
    assert_eq!(total(&rows, &window, now, "openai"), 500);
    assert_eq!(total(&[], &window, now, "github-copilot"), 0);
    let huge = [row(
        utc(2026, 12, 2, 0, 0),
        "github-copilot/a",
        u64::MAX,
        u64::MAX,
        5,
    )];
    assert_eq!(
        total(&huge, &window, now, "github-copilot"),
        u64::MAX,
        "saturates"
    );
}

#[test]
fn the_provider_is_matched_exactly_before_the_slash() {
    assert!(matches_provider("github-copilot/gpt-5", "github-copilot"));
    assert!(!matches_provider(
        "github-copilot-enterprise/x",
        "github-copilot"
    ));
    assert!(!matches_provider("openai/x", "github-copilot"));
    assert!(
        !matches_provider("github-copilot", "github-copilot"),
        "no slash: no provider"
    );
    assert!(matches_provider("a/b/c", "a"));
    assert!(!matches_provider("", "github-copilot"));
}

fn cfg(budget: Option<u64>) -> UsageConfig {
    UsageConfig {
        enabled: true,
        budget_tokens: budget,
        ..UsageConfig::default()
    }
}

fn show(used: u64, budget: Option<u64>) -> String {
    render(used, &cfg(budget), utc(2026, 12, 1, 0, 0), tz(0))
        .unwrap()
        .text
}

#[test]
fn the_text_has_thousands_separators_and_the_reset_date() {
    assert_eq!(
        show(22_798, Some(30_000)),
        "22,798 / 30,000 tokens · resets Dec 1"
    );
    assert_eq!(show(0, Some(30_000)), "0 / 30,000 tokens · resets Dec 1");
    assert_eq!(
        show(999, Some(30_000)),
        "999 / 30,000 tokens · resets Dec 1"
    );
    assert_eq!(
        show(1_000, Some(30_000)),
        "1,000 / 30,000 tokens · resets Dec 1"
    );
    assert_eq!(
        show(1_234_567, None),
        "1,234,567 tokens this cycle · resets Dec 1"
    );
    assert_eq!(
        show(45_000, Some(30_000)),
        "45,000 / 30,000 tokens · resets Dec 1",
        "over budget still shows the real numbers"
    );
    let jan = render(5, &cfg(None), utc(2027, 1, 28, 0, 0), tz(0))
        .unwrap()
        .text;
    assert_eq!(jan, "5 tokens this cycle · resets Jan 28");
}

#[test]
fn the_reset_date_is_the_local_date() {
    // 2026-12-01 00:00 at +13 is 2026-11-30 11:00 UTC: the user sees Dec 1
    let m = render(1, &cfg(None), utc(2026, 11, 30, 11, 0), tz(13)).unwrap();
    assert!(m.text.ends_with("resets Dec 1"), "{}", m.text);
}

#[test]
fn nothing_is_shown_without_usage_and_without_a_budget() {
    assert!(render(0, &cfg(None), utc(2026, 12, 1, 0, 0), tz(0)).is_none());
    assert!(render(1, &cfg(None), utc(2026, 12, 1, 0, 0), tz(0)).is_some());
    assert!(render(0, &cfg(Some(10)), utc(2026, 12, 1, 0, 0), tz(0)).is_some());
}

#[test]
fn the_level_follows_the_thresholds_exactly() {
    let level = |used: u64| {
        render(used, &cfg(Some(10_000)), utc(2026, 12, 1, 0, 0), tz(0))
            .unwrap()
            .level
    };
    assert_eq!(level(7_900), Level::Normal, "79%");
    assert_eq!(level(7_999), Level::Normal, "79.99%");
    assert_eq!(level(8_000), Level::Warn, "80%");
    assert_eq!(level(9_499), Level::Warn);
    assert_eq!(level(9_500), Level::Alert, "95%");
    assert_eq!(level(10_000), Level::Alert, "100%");
    assert_eq!(level(15_000), Level::Alert, "150%");
    let exact = render(19_000, &cfg(Some(20_000)), utc(2026, 12, 1, 0, 0), tz(0)).unwrap();
    assert_eq!(
        exact.level,
        Level::Alert,
        "95% of 20,000 has no float error"
    );
    let none = render(u64::MAX, &cfg(None), utc(2026, 12, 1, 0, 0), tz(0)).unwrap();
    assert_eq!(none.level, Level::Normal, "no budget, no level");
}

#[test]
fn no_rendered_text_says_credits() {
    for used in [0, 1, 999, 22_798, 50_000] {
        for budget in [None, Some(30_000)] {
            if used == 0 && budget.is_none() {
                continue;
            }
            let text = show(used, budget).to_lowercase();
            assert!(!text.contains("credit"), "{text}");
        }
    }
}

#[test]
fn the_config_defaults_are_off_and_valid() {
    let c = UsageConfig::default();
    assert!(!c.enabled && c.budget_tokens.is_none());
    assert_eq!(
        (c.provider.as_str(), c.reset_day, c.warn_at, c.alert_at),
        ("github-copilot", 1, 0.8, 0.95)
    );
    assert_eq!(c.validate(), Ok(()));
}

#[test]
fn an_invalid_config_names_the_field() {
    let field = |c: UsageConfig| match c.validate() {
        Err(ConfigError { field, .. }) => field,
        Ok(()) => "valid",
    };
    let base = UsageConfig::default;
    assert_eq!(
        field(UsageConfig {
            budget_tokens: Some(0),
            ..base()
        }),
        "budget_tokens"
    );
    assert_eq!(
        field(UsageConfig {
            budget_tokens: Some(1),
            ..base()
        }),
        "valid"
    );
    for day in [0, 29, 31] {
        assert_eq!(
            field(UsageConfig {
                reset_day: day,
                ..base()
            }),
            "reset_day"
        );
    }
    for day in [1, 28] {
        assert_eq!(
            field(UsageConfig {
                reset_day: day,
                ..base()
            }),
            "valid"
        );
    }
    assert_eq!(
        field(UsageConfig {
            warn_at: 0.0,
            ..base()
        }),
        "warn_at"
    );
    assert_eq!(
        field(UsageConfig {
            warn_at: -0.5,
            ..base()
        }),
        "warn_at"
    );
    assert_eq!(
        field(UsageConfig {
            warn_at: f64::NAN,
            ..base()
        }),
        "warn_at"
    );
    assert_eq!(
        field(UsageConfig {
            warn_at: 0.95,
            ..base()
        }),
        "warn_at",
        "warn must be below alert"
    );
    assert_eq!(
        field(UsageConfig {
            alert_at: 1.5,
            ..base()
        }),
        "alert_at"
    );
    assert_eq!(
        field(UsageConfig {
            alert_at: f64::INFINITY,
            ..base()
        }),
        "alert_at"
    );
    assert_eq!(
        field(UsageConfig {
            alert_at: 1.0,
            ..base()
        }),
        "valid"
    );
    for bad in ["", " ", "a b", "a/b", "../x", "x\n", "é", &"p".repeat(65)] {
        assert_eq!(
            field(UsageConfig {
                provider: bad.to_string(),
                ..base()
            }),
            "provider",
            "{bad:?}"
        );
    }
    assert_eq!(
        field(UsageConfig {
            provider: "github-copilot".into(),
            ..base()
        }),
        "valid"
    );
}
