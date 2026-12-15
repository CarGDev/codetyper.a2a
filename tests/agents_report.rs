//! One compact report-back contract: the canonical block lives in `docs/report-back.md` and every template
//! that reports back carries it byte for byte.
use std::path::{Path, PathBuf};

const HEADING: &str = "### Report back (mandatory)";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn templates() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = std::fs::read_dir(root().join("agents"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
        .map(|e: std::fs::DirEntry| {
            let path: PathBuf = e.path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    found.sort();
    found
}

fn canonical() -> String {
    std::fs::read_to_string(root().join("docs/report-back.md"))
        .unwrap()
        .trim()
        .to_string()
}

/// The report-back section of a template: from its heading to the next heading or the end.
fn report_section(text: &str) -> Option<String> {
    let start = text.find(HEADING)?;
    let rest = &text[start..];
    let end = rest[HEADING.len()..]
        .find("\n#")
        .map_or(rest.len(), |at| at + HEADING.len());
    Some(rest[..end].trim().to_string())
}

#[test]
fn report_block_is_byte_equal_to_docs_in_every_template() {
    let expected = canonical();
    assert!(
        expected.starts_with(HEADING) && expected.len() < 1_400,
        "{expected}"
    );
    let mut carrying = 0;
    for (name, text) in templates() {
        let Some(section) = report_section(&text) else {
            assert_eq!(name, "orchestrator", "{name} has no report-back section");
            continue;
        };
        assert_eq!(section, expected, "{name} drifted from docs/report-back.md");
        carrying += 1;
    }
    assert_eq!(carrying, 21);
}

#[test]
fn no_template_reports_open_issues_or_suggested_next() {
    for (name, text) in templates() {
        assert!(
            !text.contains("SUGGESTED NEXT"),
            "{name} still asks for SUGGESTED NEXT"
        );
        assert!(
            !text.contains("OPEN ISSUES"),
            "{name} still asks for OPEN ISSUES"
        );
    }
}

#[test]
fn every_reporting_template_carries_the_one_token_chat_rule() {
    let block = canonical();
    for token in ["`send`", "`updated`", "`done`", "`failed`"] {
        assert!(block.contains(token), "canonical block lacks {token}");
    }
    assert!(block.contains("exactly one lowercase token"), "{block}");
    assert!(block.contains("everything else via A2A"), "{block}");
    for (name, text) in templates() {
        if name == "orchestrator" {
            continue;
        }
        let section = report_section(&text).unwrap_or_default();
        assert!(
            section.contains("exactly one lowercase token")
                && section.contains("everything else via A2A"),
            "{name} lacks the one-token chat rule"
        );
    }
}

/// A dispatcher-started turn is kept alive by the dispatcher, so a heartbeat there is a model call that buys nothing.
const HEARTBEAT_RULE: &str = "- Lease: woken by an `A2A:` prompt, your lease is renewed for you: never call `a2a_heartbeat_task`. Only for a task you picked up yourself, call it about every 15 s until you ask (`input-required`) or finish.";

/// Questions cost the user's attention: a worker assumes what is safe and says so.
const QUESTION_RULE: &str = "Ask only when no safe, reversible default exists (destructive step, secret, product decision); otherwise assume and continue.";

/// A question asked in a worker's tab is one the user never sees: it goes on the task and the orchestrator shows it.
const ASK_THROUGH_TASK_RULE: &str = "Ask through the task only (`input-required`), never in your own tab or with a question tool: the orchestrator shows it to the user.";

#[test]
fn every_reporting_template_asks_only_when_nothing_safe_can_be_assumed() {
    let block = canonical();
    assert!(block.contains(QUESTION_RULE), "{block}");
    assert!(block.contains("`ASSUMED:`"), "{block}");
    for (name, text) in templates() {
        let Some(section) = report_section(&text) else {
            continue;
        };
        assert!(
            section.contains(QUESTION_RULE),
            "{name} lacks the question rule"
        );
        assert!(
            section.contains(ASK_THROUGH_TASK_RULE),
            "{name} may ask in its own tab"
        );
    }
}

#[test]
fn every_reporting_template_spends_no_call_on_heartbeats_in_a_dispatched_turn() {
    assert!(
        canonical().contains(HEARTBEAT_RULE),
        "docs/report-back.md lacks the lease rule"
    );
    let mut carrying = 0;
    for (name, text) in templates() {
        let Some(section) = report_section(&text) else {
            continue;
        };
        assert!(
            section.contains(HEARTBEAT_RULE),
            "{name} lacks the heartbeat rule"
        );
        let lease = section.find(HEARTBEAT_RULE).unwrap();
        let chat = section.find("- Chat reply:").unwrap();
        assert!(lease < chat, "{name}: the chat reply stays the last bullet");
        carrying += 1;
    }
    assert_eq!(carrying, 21);
}
