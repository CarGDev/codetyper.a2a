//! Cleaning of untrusted text (run logs, agent questions) before a sidebar draws it: no escape sequences or
//! invisible controls, and nothing that looks like a credential.

const REDACTED: &str = "[redacted]";
/// `REDACTED` as a second pass reads it: its brackets are delimiters.
const REDACTED_WORD: &str = "redacted";
const SECRET_PREFIXES: [&str; 8] = [
    "sk-",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "xox",
    "AKIA",
    "eyJ",
];
const SECRET_KEYS: [&str; 6] = ["token", "secret", "password", "passwd", "api_key", "apikey"];
/// Words that announce a credential after a space, not only after `=` or `:`.
const SCHEMES: [&str; 2] = ["bearer", "basic"];
const SECRET_BLOB_LEN: usize = 32;
const DELIMITERS: &str = ",;{}()[]<>\"'`=:";

/// Remove ANSI/OSC sequences, control characters and direction overrides; newlines stay.
fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            '\n' => out.push(c),
            '\t' => out.push(' '),
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        // CSI ends at the first byte in @..~
        Some('[') => {
            chars.find(|c| ('@'..='~').contains(c));
        }
        // OSC ends at BEL or ESC \
        Some(']') => {
            while let Some(c) = chars.next() {
                if c == '\u{7}' || (c == '\u{1b}' && chars.next() == Some('\\')) {
                    break;
                }
            }
        }
        _ => {}
    }
}

fn looks_secret(word: &str) -> bool {
    let has = |test: fn(&char) -> bool| word.chars().any(|c| test(&c));
    let is_blob = word.len() >= SECRET_BLOB_LEN
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+_-".contains(c));
    let is_random = word.chars().all(|c| c.is_ascii_hexdigit())
        || (has(char::is_ascii_digit)
            && has(char::is_ascii_uppercase)
            && has(char::is_ascii_lowercase));
    (is_blob && is_random) || SECRET_PREFIXES.iter().any(|p| word.starts_with(p))
}

fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // set by a credential's name; the next word is its value when something announced one
    let (mut is_named, mut is_announced) = (false, false);
    while !rest.is_empty() {
        let split = |c: char| c.is_whitespace() || DELIMITERS.contains(c);
        let gap_len = rest.find(|c| !split(c)).unwrap_or(rest.len());
        let (gap, tail) = rest.split_at(gap_len);
        out.push_str(gap);
        is_announced |= is_named && gap.contains(['=', ':']);
        let word_len = tail.find(split).unwrap_or(tail.len());
        let (word, tail) = tail.split_at(word_len);
        rest = tail;
        if word.is_empty() {
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if SCHEMES.contains(&lower.as_str()) {
            out.push_str(word);
            (is_named, is_announced) = (true, true);
            continue;
        }
        let is_value = is_announced;
        is_named = SECRET_KEYS.iter().any(|k| lower.contains(k));
        is_announced = is_named && word.starts_with("--");
        // text that already went through here stays as it is
        let is_secret = (is_value && word != REDACTED_WORD) || looks_secret(word);
        out.push_str(if is_secret { REDACTED } else { word });
    }
    out
}

/// The whole text, safe to draw.
pub fn clean(text: &str) -> String {
    redact(&strip_controls(text))
}

/// One safe line of at most `max` characters.
pub fn line(text: &str, max: usize) -> String {
    let safe = clean(text).replace('\n', " ");
    let safe = safe.trim();
    if safe.chars().count() <= max {
        return safe.to_string();
    }
    let cut: String = safe.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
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
}
