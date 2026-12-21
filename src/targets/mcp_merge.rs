//! Put the a2a hub entry into a VS Code MCP config (`mcpServers` at the top level) without touching anything else.
//! Pure text in, text out: the caller reads and writes the file. Everything that is not our `a2a` entry (other servers,
//! other top-level keys such as `inputs`) is kept as parsed, in the user's order; numbers and string escapes are
//! re-written in serde_json's canonical form (same value, maybe different text). Comments are not valid JSON, so a
//! file that has any is refused instead of being rewritten without them, and so is one that repeats a key.
use super::allow::{Format, exact_ids};
use serde_json::{Map, Value, json};
use std::path::Path;

const SERVERS_KEY: &str = "mcpServers";
const SERVER_NAME: &str = "a2a";

/// Our entry. No `env`: nothing secret is ever written. UNVERIFIED: the `<server>/<tool>` spelling of `tools`.
fn hub_entry(exe: &str) -> Value {
    json!({
        "type": "stdio",
        "command": exe,
        "args": ["hub"],
        "tools": exact_ids(Format::Vscode),
    })
}

const INVALID: &str = "the MCP config is not valid JSON (comments, trailing commas and a byte-order mark are not allowed); the file is left unchanged";
const REPEATED_KEY: &str = "the MCP config repeats a key in one object, and rewriting it would drop a value; the file is left unchanged";

/// Accepts any JSON value and notes (in `repeated`) an object that repeats a key: `serde_json::Value` would silently
/// keep only the last one. The flag is how the caller tells "repeated key" from "not JSON" without reading error text.
struct NoRepeats<'a> {
    repeated: &'a std::cell::Cell<bool>,
}

impl<'de> serde::de::DeserializeSeed<'de> for NoRepeats<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for NoRepeats<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq
            .next_element_seed(NoRepeats {
                repeated: self.repeated,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen = std::collections::HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                self.repeated.set(true);
                return Err(serde::de::Error::custom("repeated key"));
            }
            map.next_value_seed(NoRepeats {
                repeated: self.repeated,
            })?;
        }
        Ok(())
    }
}

/// Parse an MCP config the strict way: valid JSON (no comments, trailing commas or byte-order mark) and no object that
/// repeats a key. The error text is the user-facing message and says the file is left unchanged. Shared by `merge` and
/// by the uninstall, so both refuse the same files.
pub fn parse_strict(text: &str) -> Result<Value, String> {
    let repeated = std::cell::Cell::new(false);
    let mut de = serde_json::Deserializer::from_str(text);
    let scanned = serde::de::DeserializeSeed::deserialize(
        NoRepeats {
            repeated: &repeated,
        },
        &mut de,
    )
    .and_then(|()| de.end());
    if scanned.is_err() {
        return Err(if repeated.get() {
            REPEATED_KEY
        } else {
            INVALID
        }
        .to_string());
    }
    serde_json::from_str::<Value>(text).map_err(|_| INVALID.to_string())
}

/// The new file text. `existing` is the current text (`None` when the file is absent). Errors change nothing.
pub fn merge(existing: Option<&str>, exe: &str) -> Result<String, String> {
    if !Path::new(exe).is_absolute() {
        return Err("the hub command must be an absolute path".to_string());
    }
    let mut root = match existing {
        None => Value::Object(Map::new()),
        Some(text) => parse_strict(text)?,
    };
    let servers = root
        .as_object_mut()
        .ok_or_else(|| "the MCP config is not a JSON object; left unchanged".to_string())?
        .entry(SERVERS_KEY)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "`mcpServers` is not an object; left unchanged".to_string())?;
    servers.insert(SERVER_NAME.to_string(), hub_entry(exe));
    let mut text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

#[cfg(test)]
#[path = "../../tests/unit/targets/mcp_merge_tests.rs"]
mod tests;
