//! `--max-turns`, where extra flags go, and recognising a run that hit the turn limit.
use super::*;

fn args() -> Vec<String> {
    [
        "-p",
        "hi",
        "--agent",
        "build",
        "--allowedTools",
        "Read",
        "Bash",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn max_turns_defaults_to_one_hundred_and_can_be_set_or_switched_off() {
    assert_eq!(max_turns_from(None), 100);
    assert_eq!(max_turns_from(Some("25")), 25);
    assert_eq!(max_turns_from(Some(" 7 ")), 7);
    assert_eq!(max_turns_from(Some("0")), 0);
    for junk in ["", "abc", "-3", "1.5"] {
        assert_eq!(max_turns_from(Some(junk)), 100, "{junk}");
    }
}

#[test]
fn the_flag_is_there_unless_the_limit_is_zero() {
    assert_eq!(turn_flags(100), ["--max-turns", "100"]);
    assert!(turn_flags(0).is_empty());
}

#[test]
fn extra_flags_go_before_the_variadic_tools_list() {
    let out = insert_before_tools(args(), vec!["--max-turns".into(), "9".into()]);
    assert_eq!(
        out,
        [
            "-p",
            "hi",
            "--agent",
            "build",
            "--max-turns",
            "9",
            "--allowedTools",
            "Read",
            "Bash"
        ]
    );
    assert_eq!(insert_before_tools(args(), vec![]), args());
    let no_tools: Vec<String> = vec!["-p".into(), "x".into()];
    assert_eq!(
        insert_before_tools(no_tools, vec!["--max-turns".into(), "9".into()]),
        ["-p", "x", "--max-turns", "9"]
    );
}

#[test]
fn a_run_that_hit_the_turn_limit_names_the_limit() {
    let hit = r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":100}"#;
    let message = turn_limit_message(hit, 100).unwrap();
    assert!(message.contains("100"), "{message}");
    assert!(message.contains("DISPATCH_CLAUDE_MAX_TURNS"), "{message}");
    let other_spelling =
        r#"{"type":"result","subtype":"error_during_execution","stop_reason":"max_turns"}"#;
    assert!(
        turn_limit_message(other_spelling, 40)
            .unwrap()
            .contains("40")
    );
}

#[test]
fn an_ordinary_result_or_garbage_is_not_a_turn_limit() {
    let fine = r#"{"type":"result","subtype":"success","is_error":false,"result":"max_turns is a word here"}"#;
    assert_eq!(turn_limit_message(fine, 100), None);
    assert_eq!(turn_limit_message("not json", 100), None);
    assert_eq!(turn_limit_message("", 100), None);
}

#[test]
fn with_no_configured_limit_the_message_does_not_quote_a_number_from_the_run() {
    let hit = r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":100}"#;
    let message = turn_limit_message(hit, 0).unwrap();
    assert!(!message.contains("100"), "{message}");
    assert!(message.contains("DISPATCH_CLAUDE_MAX_TURNS"), "{message}");
}

#[test]
fn agent_names_are_checked_before_they_become_an_argument() {
    for good in ["build", "code-reviewer", "a.b_c", &"x".repeat(64)] {
        assert_eq!(check_agent_name(good), Ok(()), "{good}");
    }
    for bad in [
        "",
        "-p",
        "--agent",
        "bad\nname",
        "bell\u{7}",
        "tab\tname",
        &"x".repeat(65),
    ] {
        assert!(check_agent_name(bad).is_err(), "{bad:?}");
    }
}
