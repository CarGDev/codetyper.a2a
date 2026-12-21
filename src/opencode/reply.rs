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
#[path = "../../tests/unit/opencode/reply_tests.rs"]
mod tests;
