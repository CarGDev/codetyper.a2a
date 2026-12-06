use super::*;

#[test]
fn the_allow_list_tracks_the_hubs_tool_catalog_both_ways() {
    let mut hub = crate::hub::server::tool_names();
    hub.sort();
    let mut ours: Vec<String> = A2A_TOOLS.iter().map(|t| t.to_string()).collect();
    ours.sort();
    assert_eq!(
        ours, hub,
        "a tool was added to or removed from the hub without the allow list"
    );
}

#[test]
fn every_format_lists_exactly_the_catalog_with_its_own_prefix() {
    for (format, prefix) in [
        (Format::Claude, "mcp__a2a__"),
        (Format::Opencode, "a2a_"),
        (Format::Vscode, "a2a/"),
    ] {
        let ids = exact_ids(format);
        assert_eq!(ids.len(), A2A_TOOLS.len());
        assert!(ids.iter().all(|id| id.starts_with(prefix)), "{ids:?}");
        assert!(ids.contains(&format!("{prefix}send_message")));
        assert!(ids.iter().all(|id| !id.contains('*')), "{ids:?}");
    }
}

#[test]
fn the_claude_form_is_what_the_claude_backend_already_prefixes() {
    // the dispatcher's own wildcard (`mcp__a2a__*`) must cover every exact id: one prefix, no drift
    for id in exact_ids(Format::Claude) {
        assert!(id.starts_with("mcp__a2a__"), "{id}");
    }
}

#[test]
fn exact_ids_validate_and_broad_or_foreign_patterns_are_rejected() {
    for format in [Format::Claude, Format::Opencode, Format::Vscode] {
        for id in exact_ids(format) {
            assert_eq!(validate(format, &id), Ok(()), "{id}");
        }
    }
    for broad in [
        "*",
        "mcp__*",
        "mcp__a2a__*",
        "a2a_*",
        "a2a/*",
        "mcp__a2a",
        "a2a/",
        "--dangerously-skip-permissions",
        "--allow-all-tools",
        "--trust-all-tools",
        "--force",
        "mcp__a2a__send_message --force",
        "a2a/send_message?",
    ] {
        assert!(
            matches!(validate(Format::Claude, broad), Err(AllowError::Broad(_)))
                || matches!(validate(Format::Opencode, broad), Err(AllowError::Broad(_)))
                || matches!(validate(Format::Vscode, broad), Err(AllowError::Broad(_))),
            "{broad} must be refused as broad"
        );
        for format in [Format::Claude, Format::Opencode, Format::Vscode] {
            assert!(
                validate(format, broad).is_err(),
                "{broad} passed for {format:?}"
            );
        }
    }
    assert_eq!(validate(Format::Claude, ""), Err(AllowError::Empty));
    assert!(matches!(
        validate(Format::Claude, "mcp__a2a__drop_tables"),
        Err(AllowError::Unknown(_))
    ));
    assert!(matches!(
        validate(Format::Vscode, "mcp__a2a__send_message"),
        Err(AllowError::Unknown(_))
    ));
    assert!(validate(Format::Opencode, "a2a_send_message\n").is_err());
}

#[test]
fn prototype_like_and_path_like_entries_are_unknown_not_special() {
    for odd in [
        "__proto__",
        "constructor",
        "../a2a_send_message",
        "a2a_send_message/../x",
    ] {
        assert!(validate(Format::Opencode, odd).is_err(), "{odd}");
    }
}
