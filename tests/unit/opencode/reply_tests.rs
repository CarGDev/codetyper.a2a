use super::*;
use serde_json::json;

#[test]
fn the_last_assistant_text_is_read_from_either_known_shape() {
    let flat = json!([
        { "role": "user", "time": { "created": 5 }, "parts": [{ "type": "text", "text": "do it" }] },
        { "role": "assistant", "time": { "completed": 20 }, "parts": [
            { "type": "tool", "text": "ignored" }, { "type": "text", "text": "Should I reuse it?" }] },
    ]);
    assert_eq!(
        parse_last_reply(&flat, 10).as_deref(),
        Some("Should I reuse it?")
    );
    let nested = json!([{ "info": { "role": "assistant", "time": { "completed": 20 } }, "parts": [{ "type": "text", "text": "done" }] }]);
    assert_eq!(parse_last_reply(&nested, 10).as_deref(), Some("done"));
}

#[test]
fn an_old_turn_or_an_unknown_shape_is_cannot_tell() {
    let old = json!([{ "role": "assistant", "time": { "completed": 5 }, "parts": [{ "type": "text", "text": "x" }] }]);
    assert_eq!(parse_last_reply(&old, 10), None);
    for odd in [
        json!(null),
        json!({}),
        json!([{ "role": "assistant" }]),
        json!([{ "role": "assistant", "time": { "completed": 20 }, "parts": [] }]),
    ] {
        assert_eq!(parse_last_reply(&odd, 0), None, "{odd}");
    }
}
