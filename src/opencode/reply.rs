//! The text an opencode session's last turn ended with, for the dispatcher's turn inspector.
//!
//! UNVERIFIED against a live opencode: this repository only ever read `error.message` from
//! `GET /api/session/{id}/message`. The reader below accepts the message shapes opencode is known to use (a role on
//! the message or under `info`, text in `parts[].text`) and answers `None` for anything else, so an unexpected
//! shape means "cannot tell" and never a wrong reply.
use super::bin;
use crate::sys;
use serde_json::Value;

fn role(message: &Value) -> Option<&str> {
    message["role"]
        .as_str()
        .or(message["info"]["role"].as_str())
}

fn ended_ms(message: &Value) -> Option<i64> {
    ["completed", "updated", "created"].iter().find_map(|key| {
        message["time"][key]
            .as_i64()
            .or(message["info"]["time"][key].as_i64())
    })
}

/// The last assistant message's text, when it ended after `since_ms`. `messages` is the `/message` data.
pub fn parse_last_reply(messages: &Value, since_ms: i64) -> Option<String> {
    let last = messages
        .as_array()?
        .iter()
        .rev()
        .find(|m| role(m) == Some("assistant"))?;
    if ended_ms(last)? <= since_ms {
        return None;
    }
    let text: Vec<&str> = last["parts"]
        .as_array()?
        .iter()
        .filter(|part| part["type"].as_str().is_none_or(|kind| kind == "text"))
        .filter_map(|part| part["text"].as_str())
        .collect();
    let text = text.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// `parse_last_reply` against the live session.
pub fn last_reply(id: &str, since_ms: i64) -> Option<String> {
    let messages = sys::api(&bin(), "get", &format!("/api/session/{id}/message"), None).ok()?;
    parse_last_reply(&messages["data"], since_ms)
}

#[cfg(test)]
mod tests {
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
}
