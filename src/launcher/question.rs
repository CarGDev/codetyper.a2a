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
#[path = "../../tests/unit/launcher/question_tests.rs"]
mod tests;
