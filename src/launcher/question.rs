//! What a task waiting for the requester asks: the whole question, not its `STATUS:` first line.
use super::sanitize;
use serde_json::Value;

const BLOCKERS: &str = "BLOCKERS";
const HEADERS: [&str; 5] = ["STATUS:", "SUMMARY:", "FILES:", "EVIDENCE:", BLOCKERS];

/// The `BLOCKERS` section of a report, without its label; `None` when absent or `none`.
fn blockers(report: &str) -> Option<String> {
    let mut lines = report
        .lines()
        .skip_while(|l| !l.trim_start().starts_with(BLOCKERS));
    let first = lines.next()?.trim_start().trim_start_matches(BLOCKERS);
    let first = first.trim_start_matches(':').trim();
    let rest = lines.take_while(|l| !HEADERS.iter().any(|h| l.trim_start().starts_with(h)));
    let section = std::iter::once(first)
        .chain(rest)
        .collect::<Vec<_>>()
        .join("\n");
    let section = section.trim().to_string();
    let is_empty = section.is_empty() || section.eq_ignore_ascii_case("none");
    (!is_empty).then_some(section)
}

fn artifact_texts(raw: &str) -> String {
    let artifacts: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    artifacts
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .flat_map(|a| a["parts"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| p["text"].as_str().map(String::from))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The message's blockers, else the artifacts' ones, else the whole message (or artifact); sanitized, never cut.
pub fn question_text(message: &str, artifacts: &str) -> String {
    let artifact = artifact_texts(artifacts);
    let text = blockers(message)
        .or_else(|| blockers(&artifact))
        .unwrap_or_else(|| match message.trim().is_empty() {
            true => artifact.clone(),
            false => message.to_string(),
        });
    sanitize::clean(&text).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "STATUS: input-required\nSUMMARY: stuck\nBLOCKERS: which way?\n1) split (default)\n2) \u{1b}[1mmerge\nFILES: a.rs";

    #[test]
    fn every_option_and_default_of_the_blockers_is_kept() {
        assert_eq!(
            question_text(REPORT, "[]"),
            "which way?\n1) split (default)\n2) merge"
        );
    }

    #[test]
    fn blockers_in_the_artifact_are_used_when_the_message_has_none() {
        let artifacts = serde_json::json!([{"parts":[{"text":REPORT}]}]).to_string();
        let got = question_text("STATUS: input-required, see artifact", &artifacts);
        assert!(got.contains("1) split (default)"), "{got}");
    }

    #[test]
    fn a_plain_question_stays_whole_however_long() {
        let long = format!("Which?\n{}", "word ".repeat(500));
        assert_eq!(question_text(&long, "[]"), long.trim());
        assert_eq!(
            question_text("a\nBLOCKERS: none", "[]"),
            "a\nBLOCKERS: none"
        );
    }
}
