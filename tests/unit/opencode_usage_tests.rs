use super::*;

#[test]
fn since_and_is_zero_never_overflow_on_odd_counters() {
    let big = Usage {
        input: i64::MAX,
        output: i64::MAX,
        ..Usage::default()
    };
    let negative = Usage {
        input: -5,
        output: -9,
        ..Usage::default()
    };
    assert_eq!(big.since(&negative).input, i64::MAX, "a - b saturates");
    assert!(!big.is_zero(), "summing i64::MAX twice must not wrap");
    assert!(negative.is_zero(), "a negative counter is not usage");
    assert!(Usage::default().is_zero());
    assert!(
        !Usage {
            cache_write: 1,
            ..Usage::default()
        }
        .is_zero()
    );
    let d = Usage {
        input: 10,
        ..Usage::default()
    }
    .since(&Usage {
        input: 4,
        ..Usage::default()
    });
    assert_eq!(d.input, 6);
}

#[test]
fn a_failed_turn_after_the_hand_over_is_reported_with_its_error() {
    let session = json!({"outcome":"failed","time":{"updated":2000}});
    let msgs = json!([{"type":"idle"},{"type":"assistant","error":{"type":"provider.auth","message":"HTTP 403: not licensed"}}]);
    assert_eq!(
        parse_failure(&session, &msgs, 1000).as_deref(),
        Some("HTTP 403: not licensed")
    );
    assert_eq!(
        parse_failure(&session, &msgs, 3000),
        None,
        "a failure from before the task was handed over"
    );
    assert_eq!(
        parse_failure(
            &json!({"outcome":"succeeded","time":{"updated":2000}}),
            &msgs,
            1000
        ),
        None
    );
}

#[test]
fn parses_the_session_totals_and_diffs_them() {
    let v = json!({"cost":0,"model":{"id":"claude-haiku-5.5","providerID":"github-copilot"},
        "tokens":{"input":1000,"output":200,"reasoning":50,"cache":{"read":4000,"write":10}}});
    let a = parse_usage(&v).unwrap();
    assert_eq!(
        (a.input, a.output, a.reasoning, a.cache_read, a.cache_write),
        (1000, 200, 50, 4000, 10)
    );
    assert_eq!(a.model.as_deref(), Some("github-copilot/claude-haiku-5.5"));
    let b = Usage {
        input: 1500,
        output: 260,
        ..a.clone()
    };
    let d = b.since(&a);
    assert_eq!((d.input, d.output, d.cache_read), (500, 60, 0));
    assert!(parse_usage(&json!({"id":"x"})).is_none());
}

#[test]
fn cost_uses_opencode_when_it_charges_else_the_price_table() {
    let mut u = Usage {
        input: 1_000_000,
        output: 1_000_000,
        model: Some("github-copilot/claude-haiku-5.5".into()),
        ..Default::default()
    };
    let (usd, est) = u.cost_usd().unwrap();
    assert!(est && (usd - 0.60).abs() < 1e-9, "{usd}"); // $0.10 in + $0.50 out
    u.cost = 0.25;
    assert_eq!(u.cost_usd(), Some((0.25, false)));
    let unknown = Usage {
        input: 5,
        model: Some("x/unknown".into()),
        ..Default::default()
    };
    assert_eq!(unknown.cost_usd(), None);
    let free = Usage {
        input: 9_000_000,
        model: Some("opencode/beam-free".into()),
        ..Default::default()
    };
    assert_eq!(free.cost_usd(), Some((0.0, true)));
}
