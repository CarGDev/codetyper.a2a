use super::*;

fn line(id: &str, model: &str, out: i64) -> String {
    format!(
        r#"{{"type":"assistant","uuid":"u","sessionId":"s","timestamp":"t","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":1,"cache_creation_input_tokens":2,"cache_read_input_tokens":3,"output_tokens":{out}}}}}}}"#
    )
}

#[test]
fn a_line_becomes_a_turn_only_when_it_is_an_assistant_message_with_usage_and_a_real_model() {
    let t = parse_line(&line("m1", "claude-sonnet-5-5", 4)).unwrap();
    assert_eq!(
        (
            t.id.as_str(),
            t.input,
            t.cache_write,
            t.cache_read,
            t.output,
            t.session.as_str()
        ),
        ("m1", 1, 2, 3, 4, "s")
    );
    for skip in [
        line("m1", "<synthetic>", 1),
        r#"{"type":"user"}"#.into(),
        r#"{"type":"assistant","message":{"id":"m","model":"x"}}"#.into(),
        "{nope".into(),
        String::new(),
    ] {
        assert_eq!(parse_line(&skip), None, "{skip}");
    }
}

#[test]
fn a_chunk_keeps_one_turn_per_id_with_the_largest_output_and_leaves_a_partial_line_unread() {
    let text = format!(
        "{}\n{}\n{}\nbad json\n{}",
        line("a", "m", 5),
        line("a", "m", 9),
        line("b", "m", 1),
        &line("c", "m", 1)[..20]
    );
    let (turns, used) = parse_chunk(text.as_bytes());
    let got: Vec<(&str, i64)> = turns.iter().map(|t| (t.id.as_str(), t.output)).collect();
    assert_eq!(got, [("a", 9), ("b", 1)]);
    assert_eq!(
        &text[used..],
        &line("c", "m", 1)[..20],
        "the unterminated tail is not consumed"
    );
    assert_eq!(parse_chunk(b"no newline yet"), (Vec::new(), 0));
}

#[test]
fn model_names_map_onto_the_price_table_spelling() {
    assert_eq!(price_name("claude-sonnet-5-5"), "claude-sonnet-5.5");
    assert_eq!(price_name("claude-sonnet-5-6"), "claude-sonnet-5.6");
    assert_eq!(price_name("claude-opus-5-6"), "claude-opus-5.6");
    assert!(crate::models::price(&price_name("claude-opus-5-6")).is_some());
    assert_eq!(price_name("claude-haiku-4-5-20251001"), "claude-haiku-4.5");
    assert_eq!(price_name("claude-opus-5"), "claude-opus-5");
    let priced = Turn {
        id: "m".into(),
        ts: String::new(),
        session: String::new(),
        model: "claude-sonnet-5-5".into(),
        input: 1_000_000,
        output: 1_000_000,
        cache_write: 1_000_000,
        cache_write_1h: 0,
        cache_read: 1_000_000,
    };
    // $2/$10 per 1M: input 2 + output 10 + read 0.1x 0.2 + 5-minute write 1.25x 2.5
    assert!((priced.cost_usd().unwrap() - (2.0 + 10.0 + 0.2 + 2.5)).abs() < 1e-9);
    let hour = Turn {
        cache_write_1h: 1_000_000,
        ..priced.clone()
    };
    assert!(
        (hour.cost_usd().unwrap() - (2.0 + 10.0 + 0.2 + 4.0)).abs() < 1e-9,
        "1-hour writes cost 2x"
    );
    assert_eq!(
        Turn {
            model: "claude-unlisted-1".into(),
            ..priced
        }
        .cost_usd(),
        None
    );
}
