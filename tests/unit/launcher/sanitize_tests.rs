use super::*;

#[test]
fn escape_sequences_and_controls_are_removed_and_newlines_stay() {
    let dirty =
        "\u{1b}[31mred\u{1b}[0m \u{1b}]8;;http://x\u{7}link\u{1b}]8;;\u{1b}\\\r\u{202e}\nb\tc";
    assert_eq!(clean(dirty), "red link\nb c");
}

#[test]
fn token_like_strings_are_redacted() {
    for secret in [
        "sk-ant-abc123",
        "ghp_0123456789",
        "API_KEY=hunter2",
        r#"{"password":"hunter2"}"#,
        "Authorization: Bearer hunter2",
        "--token hunter2",
        "0123456789abcdef0123456789abcdef",
        "Zm9vYmFyMTIzNDU2Nzg5MEFCQ0RFRkdISUpLTE1O",
    ] {
        let out = clean(secret);
        assert!(out.contains(REDACTED), "{secret} -> {out}");
        for part in ["hunter2", "abc123", "0123456789"] {
            assert!(!out.contains(part), "{secret} -> {out}");
        }
    }
}

#[test]
fn ordinary_text_paths_and_task_ids_are_kept() {
    let text = "1) edit src/launcher/panel.rs (default) for 09ace764-295a-4361-b96b-bfedb619f559: the token meter";
    assert_eq!(clean(text), text);
}

#[test]
fn cleaning_twice_changes_nothing() {
    let once = clean("API_KEY=abc Authorization: Bearer hunter2");
    assert_eq!(once, "API_KEY=[redacted] Authorization: Bearer [redacted]");
    assert_eq!(clean(&once), once);
}

#[test]
fn a_line_is_flat_and_capped() {
    assert_eq!(line("ab\ncdef", 20), "ab cdef");
    assert_eq!(line("abcdefgh", 5), "abcd…");
}
