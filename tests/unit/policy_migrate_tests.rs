use super::*;

const SECRET: &str = "sk-live-planted-SECRET";
const NONE: Accept = Accept {
    models: false,
    restrictions: false,
};
const MODELS: Accept = Accept {
    models: true,
    restrictions: false,
};
const RESTRICTIONS: Accept = Accept {
    models: false,
    restrictions: true,
};

fn release_with(edit: impl Fn(&mut Map<String, Value>)) -> String {
    let mut v: Value = serde_json::from_str(RELEASE).unwrap();
    edit(v.as_object_mut().unwrap());
    serde_json::to_string_pretty(&v).unwrap()
}

fn user(edit: impl Fn(&mut Map<String, Value>)) -> String {
    release_with(edit)
}

/// A release that, unlike the shipped one, carries deny patterns and a blocked model.
fn strict_release() -> String {
    release_with(|m| {
        m["denyPatterns"] = serde_json::json!(["rm -rf", "\u{1b}[31mred"]);
        m["blocked"] = serde_json::json!(["bad/model"]);
    })
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_release_policy_itself_is_current() {
    assert!(matches!(
        classify_text(RELEASE, RELEASE),
        PolicyState::Current
    ));
}

#[test]
fn a_key_the_guard_does_not_read_is_added_automatically() {
    let lacking = user(|m| {
        m.remove("smallDefault");
    });
    let PolicyState::PreRelease(plan) = classify_text(&lacking, RELEASE) else {
        panic!("not pre-release");
    };
    assert_eq!(plan.auto_added, ["smallDefault"]);
    let (merged, _) = merge(&lacking, RELEASE, NONE).unwrap();
    assert!(parsed(&merged)["smallDefault"].is_string());
}

#[test]
fn a_deleted_model_entry_is_listed_and_never_added_without_the_flag() {
    for (group, name, shown) in [
        ("allow", "github-copilot/claude-opus-5", "(deep)"),
        (
            "agentDefaults",
            "build",
            "(github-copilot/claude-sonnet-5.5)",
        ),
        (
            "reviewBy",
            "github-copilot/gemini-3.7-flash",
            "(2026-12-31)",
        ),
    ] {
        let edited = user(|m| {
            m[group].as_object_mut().unwrap().remove(name);
        });
        let PolicyState::PreRelease(plan) = classify_text(&edited, RELEASE) else {
            panic!("{group}: not pre-release");
        };
        assert_eq!(
            plan.new_models,
            [format!("{group}.{name} {shown}")],
            "{group}"
        );
        let (same, _) = merge(&edited, RELEASE, NONE).unwrap();
        assert_eq!(same, edited, "{group}: byte for byte, nothing added");
        let (more, _) = merge(&edited, RELEASE, MODELS).unwrap();
        assert!(
            parsed(&more)[group].get(name).is_some(),
            "{group}: the flag adds it"
        );
    }
}

#[test]
fn a_missing_release_restriction_is_its_own_state_and_is_appended_only_with_its_flag() {
    let release = strict_release();
    let edited = user(|m| {
        m["denyPatterns"] = serde_json::json!(["mine"]);
        m.remove("blocked");
        m["readOnlyAgents"]
            .as_array_mut()
            .unwrap()
            .retain(|a| a != "brain");
    });
    let PolicyState::MissingRestrictions(plan) = classify_text(&edited, &release) else {
        panic!("not a missing-restriction state");
    };
    assert_eq!(plan.restrictions.len(), 4, "{:?}", plan.restrictions);
    assert!(
        plan.restrictions
            .contains(&"denyPatterns: rm -rf".to_string())
    );
    assert!(
        plan.restrictions
            .contains(&"blocked: bad/model".to_string())
    );
    assert!(
        plan.restrictions
            .contains(&"readOnlyAgents: brain".to_string())
    );
    let (none, _) = merge(&edited, &release, NONE).unwrap();
    assert_eq!(none, edited, "no flag, no change");
    let (done, _) = merge(&edited, &release, RESTRICTIONS).unwrap();
    let v = parsed(&done);
    let deny: Vec<&str> = v["denyPatterns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(deny[0], "mine", "the user's entry keeps its place");
    assert_eq!(
        &deny[1..],
        ["rm -rf", "\u{1b}[31mred"],
        "release items appended in release order, raw"
    );
    assert_eq!(
        v["blocked"],
        serde_json::json!(["bad/model"]),
        "a key the user lacks is added whole"
    );
    assert_eq!(
        v["readOnlyAgents"].as_array().unwrap().last().unwrap(),
        "brain"
    );
    assert!(matches!(
        classify_text(&done, &release),
        PolicyState::Current | PolicyState::Edited(_)
    ));
    let (twice, _) = merge(&done, &release, RESTRICTIONS).unwrap();
    assert_eq!(twice, done, "idempotent");
}

#[test]
fn printed_restriction_items_are_cleaned_and_cut() {
    let release = release_with(|m| {
        m["denyPatterns"] = serde_json::json!(["\u{1b}[31mred", "x".repeat(200)]);
    });
    let PolicyState::MissingRestrictions(plan) = classify_text(RELEASE, &release) else {
        panic!("missing");
    };
    let shown = plan.restrictions.join("\n");
    assert!(
        !shown.chars().any(|c| c.is_control() && c != '\n'),
        "{shown:?}"
    );
    assert!(shown.contains("\\x1b") && shown.contains("..."), "{shown}");
}

#[test]
fn an_entry_only_the_user_has_is_kept_and_hides_nothing() {
    let edited = user(|m| {
        let list = m["readOnlyAgents"].as_array_mut().unwrap();
        list.retain(|a| a != "doc-lookup");
        list.push("mentor".into());
    });
    let PolicyState::MissingRestrictions(plan) = classify_text(&edited, RELEASE) else {
        panic!("the missing item must not be hidden by the extra one");
    };
    assert_eq!(plan.restrictions, ["readOnlyAgents: doc-lookup"]);
    let only_extra = user(|m| {
        m["readOnlyAgents"]
            .as_array_mut()
            .unwrap()
            .push("mentor".into())
    });
    let PolicyState::Edited(plan) = classify_text(&only_extra, RELEASE) else {
        panic!("a user-only entry is an edit");
    };
    assert!(
        plan.conflicts
            .iter()
            .any(|c| c.starts_with("readOnlyAgents")),
        "{:?}",
        plan.conflicts
    );
    let (done, _) = merge(&edited, RELEASE, RESTRICTIONS).unwrap();
    let list = parsed(&done)["readOnlyAgents"].to_string();
    assert!(
        list.contains("mentor") && list.contains("doc-lookup"),
        "{list}"
    );
}

#[test]
fn a_changed_value_is_edited_and_never_pre_release() {
    let edited = user(|m| m["default"] = "my/own-model".into());
    let PolicyState::Edited(plan) = classify_text(&edited, RELEASE) else {
        panic!("not edited");
    };
    assert_eq!(plan.conflicts, ["default"]);
    assert!(
        plan.auto_added.is_empty() && plan.new_models.is_empty() && plan.restrictions.is_empty()
    );
}

#[test]
fn invalid_json_and_repeated_keys_are_invalid() {
    assert!(matches!(
        classify_text("garbage", RELEASE),
        PolicyState::Invalid
    ));
    assert!(matches!(
        classify_text("[1]", RELEASE),
        PolicyState::Invalid
    ));
    let repeated = r#"{"default":"a","default":"b","allow":{}}"#;
    assert!(matches!(
        classify_text(repeated, RELEASE),
        PolicyState::Invalid
    ));
    assert!(merge(repeated, RELEASE, NONE).is_err());
}

#[test]
fn the_merge_keeps_every_user_value_the_user_order_and_prints_no_value() {
    let text = format!(
        r#"{{"extra":{{"token":"{SECRET}"}},"allow":{{"my/model":"cheap","github-copilot/claude-sonnet-5.5":"deep"}},"default":"my/default","agentDefaults":{{"build":"my/build"}}}}"#
    );
    let (merged, plan) = merge(&text, RELEASE, MODELS).unwrap();
    let v = parsed(&merged);
    assert_eq!(v["allow"]["my/model"], "cheap");
    assert_eq!(
        v["allow"]["github-copilot/claude-sonnet-5.5"], "deep",
        "the user's tier wins"
    );
    assert_eq!(v["default"], "my/default");
    assert_eq!(v["agentDefaults"]["build"], "my/build");
    assert_eq!(
        v["extra"]["token"], SECRET,
        "a key only the user has is kept"
    );
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        &keys[..4],
        ["extra", "allow", "default", "agentDefaults"],
        "user order first"
    );
    assert!(plan.conflicts.contains(&"default".to_string()));
    assert!(plan.conflicts.contains(&"agentDefaults.build".to_string()));
    let shown = format!("{plan:?}");
    assert!(
        !shown.contains(SECRET) && !shown.contains("my/default"),
        "{shown}"
    );
}

#[test]
fn an_unchanged_document_comes_back_byte_for_byte_and_a_merge_is_idempotent() {
    let odd = "{ \"default\":\"x\" ,\n \"allow\":{} }\n".to_string();
    let release = r#"{"default":"x","allow":{}}"#;
    let (same, plan) = merge(&odd, release, MODELS).unwrap();
    assert_eq!(same, odd, "the exact bytes, odd spacing included");
    assert_eq!(plan, Plan::default());
    let lacking = user(|m| {
        m.remove("smallDefault");
    });
    let (once, _) = merge(&lacking, RELEASE, MODELS).unwrap();
    let (twice, _) = merge(&once, RELEASE, MODELS).unwrap();
    assert_eq!(once, twice);
    assert!(once.ends_with("}\n"));
}

#[test]
fn the_hint_names_exactly_the_flags_that_clear_the_state() {
    let plan = Plan {
        new_models: vec!["allow.x (cheap)".into()],
        restrictions: vec!["blocked: y".into()],
        ..Plan::default()
    };
    assert_eq!(
        plan.hint(),
        "init --policy-migrate --yes --accept-new-models --accept-new-restrictions"
    );
    let only = Plan {
        restrictions: vec!["blocked: y".into()],
        ..Plan::default()
    };
    assert_eq!(
        only.hint(),
        "init --policy-migrate --yes --accept-new-restrictions"
    );
    let auto = Plan {
        auto_added: vec!["smallDefault".into()],
        ..Plan::default()
    };
    assert_eq!(auto.hint(), "init --policy-migrate --yes");
}

#[test]
fn a_missing_and_an_unreadable_file_are_told_apart() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("a2a-policy-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model-policy.json");
    assert!(matches!(read_state(&file), PolicyState::Missing));
    std::fs::write(&file, RELEASE).unwrap();
    assert!(matches!(read_state(&file), PolicyState::Current));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        println!("running as root: the unreadable case is skipped");
    } else {
        assert!(matches!(read_state(&file), PolicyState::Unreadable));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The top-level keys `model_guard::Policy` reads, taken from its source so the test follows the struct.
fn guard_read_keys() -> Vec<String> {
    let src = include_str!("../../src/model_guard.rs");
    let body = src
        .split("pub struct Policy {")
        .nth(1)
        .and_then(|r| r.split("\n}").next())
        .unwrap();
    body.lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("pub ")?
                .split(':')
                .next()
                .map(str::to_string)
        })
        .map(|snake| {
            let mut words = snake.split('_');
            let first = words.next().unwrap_or_default().to_string();
            words.fold(first, |acc, w| acc + &w[..1].to_uppercase() + &w[1..])
        })
        .collect()
}

#[test]
fn no_key_the_guard_reads_is_ever_auto_added() {
    let keys = guard_read_keys();
    assert!(
        keys.contains(&"readOnlyAgents".to_string()) && keys.contains(&"allow".to_string()),
        "{keys:?}"
    );
    for key in AUTO_ADDED_KEYS {
        assert!(
            !keys.contains(&key.to_string()),
            "{key} is read by the guard"
        );
    }
    assert_eq!(AUTO_ADDED_KEYS, ["smallDefault"]);
}

#[test]
fn a_new_top_level_key_is_listed_for_review_and_added_only_with_the_models_flag() {
    let release = release_with(|m| {
        m.insert("strictMode".into(), serde_json::json!(true));
    });
    let PolicyState::PreRelease(plan) = classify_text(RELEASE, &release) else {
        panic!("a new key must be listed");
    };
    assert!(plan.auto_added.is_empty());
    assert_eq!(plan.new_models, ["strictMode (needs review)"]);
    let (same, _) = merge(RELEASE, &release, NONE).unwrap();
    assert_eq!(same, RELEASE, "not added without the flag");
    let (more, _) = merge(RELEASE, &release, MODELS).unwrap();
    assert_eq!(parsed(&more)["strictMode"], true);
}

#[test]
fn restriction_items_match_exactly_so_case_and_spaces_make_them_missing() {
    let edited = user(|m| {
        let list = m["readOnlyAgents"].as_array_mut().unwrap();
        list.retain(|a| a != "summarizer");
        list.push(" Summarizer".into());
    });
    let PolicyState::MissingRestrictions(plan) = classify_text(&edited, RELEASE) else {
        panic!("not missing");
    };
    assert_eq!(plan.restrictions, ["readOnlyAgents: summarizer"]);
    let (done, _) = merge(&edited, RELEASE, RESTRICTIONS).unwrap();
    let list = parsed(&done)["readOnlyAgents"].to_string();
    assert!(
        list.contains("\" Summarizer\"") && list.contains("\"summarizer\""),
        "{list}"
    );
}

#[test]
fn an_item_is_cut_before_it_is_escaped_never_inside_an_escape() {
    let item = format!("{}\u{1b}tail", "x".repeat(MAX_ITEM_CHARS - 1));
    let release = release_with(|m| m["denyPatterns"] = serde_json::json!([item]));
    let PolicyState::MissingRestrictions(plan) = classify_text(RELEASE, &release) else {
        panic!("missing");
    };
    let shown = &plan.restrictions[0];
    assert!(shown.ends_with("\\x1b..."), "{shown}");
    assert!(!shown.contains("tail"));
}
