use super::*;
use serde_json::json;

#[test]
fn comments_and_trailing_commas_go_but_strings_are_kept() {
    let v = parse("// c\n{ \"u\": \"http://x/*y*/\", /* b */ \"a\": [1,2,], }").unwrap();
    assert_eq!(v, json!({"u": "http://x/*y*/", "a": [1, 2]}));
}

#[test]
fn opencode_loses_only_our_entries() {
    let mut v = json!({"model":"m","default_agent":"orchestrator","mcp":{"servers":{"a2a":{},"engram":{},"mine":{}}},
        "provider":{"ollama-1-2":{},"other":{}}});
    let removed = clean_opencode(&mut v);
    assert_eq!(removed.len(), 4, "{removed:?}");
    assert_eq!(
        v,
        json!({"model":"m","mcp":{"servers":{"mine":{}}},"provider":{"other":{}}})
    );
    let mut keep = json!({"default_agent":"mine"});
    assert!(clean_opencode(&mut keep).is_empty());
}

#[test]
fn claude_settings_keep_other_tools_hooks() {
    let mut v = json!({"agent":"orchestrator",
        "statusLine":{"command":"'/x/codetypera2a' oc statusline"},
        "enabledPlugins":{"a2a-pane@codetypera2a":true,"other@x":true},
        "hooks":{"SessionStart":[{"hooks":[{"command":"'/x/codetypera2a' oc statusline --hook ensure"},{"command":"gentle-ai x"}]}],
                 "SubagentStart":[{"hooks":[{"command":"codetypera2a oc statusline --hook start"}]}]}});
    clean_claude_settings(&mut v);
    assert_eq!(
        v,
        json!({"enabledPlugins":{"other@x":true},
        "hooks":{"SessionStart":[{"hooks":[{"command":"gentle-ai x"}]}]}})
    );
}

#[test]
fn claude_json_loses_a2a_and_companions() {
    let mut v = json!({"mcpServers":{"a2a":{},"context7":{},"mine":{}}});
    assert_eq!(clean_claude_json(&mut v).len(), 2);
    assert_eq!(v, json!({"mcpServers":{"mine":{}}}));
}
