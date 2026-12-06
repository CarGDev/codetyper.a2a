use super::*;
use serde_json::{Value, json};

const EXE: &str = "/opt/bin/codetypera2a";

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_missing_file_gets_just_our_entry_with_exact_ids() {
    let out = merge(None, EXE).unwrap();
    let a2a = &parsed(&out)["mcpServers"]["a2a"];
    assert_eq!(a2a["type"], "stdio");
    assert_eq!(a2a["command"], EXE);
    assert_eq!(a2a["args"], json!(["hub"]));
    let tools: Vec<String> = serde_json::from_value(a2a["tools"].clone()).unwrap();
    assert_eq!(
        tools,
        crate::targets::allow::exact_ids(crate::targets::allow::Format::Vscode)
    );
    assert!(tools.iter().all(|t| !t.contains('*')));
    assert!(
        a2a.get("env").is_none(),
        "no env, so no secret can land in the file"
    );
    let keys: Vec<&str> = a2a
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["type", "command", "args", "tools"]);
}

#[test]
fn other_servers_and_unknown_keys_survive_and_only_a2a_is_replaced() {
    let before = r#"{"inputs":[{"id":"k"}],"mcpServers":{"mine":{"command":"x","env":{"K":"v"}},"a2a":{"command":"old"}},"extra":{"n":1}}"#;
    let out = merge(Some(before), EXE).unwrap();
    let (old, new) = (parsed(before), parsed(&out));
    assert_eq!(new["inputs"], old["inputs"]);
    assert_eq!(new["extra"], old["extra"]);
    assert_eq!(new["mcpServers"]["mine"], old["mcpServers"]["mine"]);
    assert_eq!(new["mcpServers"]["a2a"]["command"], EXE);
    let order: Vec<&str> = new["mcpServers"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(order, ["mine", "a2a"], "the user's order is kept");
}

#[test]
fn merging_twice_gives_identical_text() {
    let once = merge(Some(r#"{"mcpServers":{"mine":{"command":"x"}}}"#), EXE).unwrap();
    assert_eq!(merge(Some(&once), EXE).unwrap(), once);
    assert!(once.ends_with('\n'));
}

#[test]
fn anything_that_is_not_a_plain_object_config_is_refused() {
    for bad in [
        "",
        "{",
        "[]",
        "null",
        r#"{"mcpServers":[]}"#,
        r#"{"mcpServers":"x"}"#,
        "// c\n{}",
    ] {
        assert!(merge(Some(bad), EXE).is_err(), "{bad:?}");
    }
}

#[test]
fn the_command_must_be_an_absolute_path() {
    for bad in ["", "codetypera2a", "./codetypera2a", "../x/codetypera2a"] {
        assert!(merge(None, bad).is_err(), "{bad:?}");
    }
}

#[test]
fn an_empty_object_and_an_object_without_servers_are_fine() {
    for ok in ["{}", r#"{"mcpServers":{}}"#] {
        assert!(parsed(&merge(Some(ok), EXE).unwrap())["mcpServers"]["a2a"].is_object());
    }
}

#[test]
fn a_repeated_key_is_refused_instead_of_silently_dropping_one_value() {
    for dup in [
        r#"{"mcpServers":{"a":{"command":"x"},"a":{"command":"y"}}}"#,
        r#"{"mcpServers":{},"mcpServers":{"mine":{}}}"#,
        r#"{"inputs":[{"id":"1","id":"2"}]}"#,
    ] {
        let err = merge(Some(dup), EXE).unwrap_err();
        assert!(
            err.contains("repeats a key") && err.contains("left unchanged"),
            "{err}"
        );
    }
}

#[test]
fn the_invalid_input_message_names_comments_trailing_commas_and_a_bom() {
    for bad in ["{ nope", "\u{feff}{}", r#"{"a":1,}"#, "// c\n{}"] {
        let err = merge(Some(bad), EXE).unwrap_err();
        for word in [
            "comments",
            "trailing commas",
            "byte-order mark",
            "left unchanged",
        ] {
            assert!(err.contains(word), "{bad:?}: {err}");
        }
    }
}
