use super::*;

/// The shape of the screenshot session of `/usage` (claude-sonnet-5-5): one turn per bucket total, with the
/// 5-minute / 1-hour write split the transcripts carry. Claude Code showed $18.52 for its own figures.
#[test]
fn the_screenshot_session_is_estimated_within_the_published_multipliers() {
    let line = r#"{"type":"assistant","sessionId":"s","timestamp":"t","message":{"id":"m","model":"claude-sonnet-5-5","usage":{"input_tokens":158200,"output_tokens":424500,"cache_read_input_tokens":80400000,"cache_creation_input_tokens":2000000,"cache_creation":{"ephemeral_5m_input_tokens":1400000,"ephemeral_1h_input_tokens":600000}}}}"#;
    let t = parse_line(line).unwrap();
    assert_eq!((t.cache_write, t.cache_write_1h), (2_000_000, 600_000));
    // 158.2k*2 + 424.5k*10 + 80.4M*0.2 + 1.4M*2.5 + 0.6M*4 per 1M = 0.3164 + 4.245 + 16.08 + 3.5 + 2.4
    let expected = 0.3164 + 4.245 + 16.08 + 3.5 + 2.4;
    assert!(
        (t.cost_usd().unwrap() - expected).abs() < 1e-6,
        "{:?}",
        t.cost_usd()
    );
    // same order of magnitude as Claude Code's $18.52: the estimate is ~1.43x, not tuned to match, because the
    // price table is GitHub Copilot's ($2/$10), which is not necessarily what Claude Code bills sonnet-5.5 at
    assert!((t.cost_usd().unwrap() / 18.52 - 1.0).abs() < 0.5);
    let haiku = Turn {
        model: "claude-haiku-5-5".into(),
        input: 149_100,
        output: 8_100,
        cache_write: 0,
        cache_write_1h: 0,
        cache_read: 0,
        ..t
    };
    assert!(
        (haiku.cost_usd().unwrap() - 0.0190).abs() < 5e-5,
        "{:?}",
        haiku.cost_usd()
    );
}
