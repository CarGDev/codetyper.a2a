//! Coordination and read-only agents carry no writer standards: the synced "Engineering Standards" block is
//! gone from every template, each keeps its own `## Role boundary`, and the orchestrator's helpers note is short.
use std::path::{Path, PathBuf};

fn agents_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("agents")
}

fn templates() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = std::fs::read_dir(agents_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
        .map(|e| {
            let name = e.path().file_stem().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(e.path()).unwrap())
        })
        .collect();
    found.sort();
    found
}

fn template(name: &str) -> String {
    std::fs::read_to_string(agents_dir().join(format!("{name}.md"))).unwrap()
}

#[test]
fn no_template_has_the_synced_engineering_standards_block() {
    let all = templates();
    assert_eq!(all.len(), 22);
    for (name, text) in all {
        assert!(
            !text.contains("Engineering Standards (Synchronized)"),
            "{name} still carries the synced block"
        );
        assert!(
            !text.contains("Keep modified source files under 500 lines"),
            "{name} still carries the writer sentence"
        );
    }
}

/// The orchestrator after the stage-triage block and the dependency block (about 650 bytes), with about 1% headroom.
const ORCHESTRATOR_BUDGET: usize = 27_200;

#[test]
fn orchestrator_stays_within_its_byte_budget() {
    let size = template("orchestrator").len();
    assert!(size <= ORCHESTRATOR_BUDGET, "orchestrator is {size} bytes");
}

/// Template sizes after the stage-triage and shared report blocks, each with 5% headroom. summarizer and doc-lookup
/// were re-baselined when their `tools` maps gained the lines that switch unneeded companion servers off.
const SIZE_TABLE: [(&str, usize); 6] = [
    ("brain", 8_047),
    ("mentor", 7_990),
    ("summarizer", 3_970),
    ("doc-lookup", 3_585),
    ("git-historian", 4_493),
    ("test-runner", 5_720),
];

#[test]
fn small_templates_stay_within_their_size_table() {
    for (name, expected) in SIZE_TABLE {
        let size = template(name).len();
        let limit = expected + expected / 20;
        assert!(size <= limit, "{name} is {size} bytes, limit {limit}");
    }
}

/// The body of `# <heading>` in `text`, up to the next `# ` heading.
fn section<'a>(text: &'a str, heading: &str) -> Option<&'a str> {
    let marker = format!("\n# {heading}\n");
    let start = text.find(&marker)? + 1;
    let rest = &text[start..];
    let end = rest[2..].find("\n# ").map_or(rest.len(), |at| at + 2);
    Some(&rest[..end])
}

#[test]
fn brain_mentor_and_orchestrator_carry_one_stage_triage_table() {
    for name in ["brain", "mentor", "orchestrator"] {
        let text = template(name);
        assert_eq!(text.matches("\n# Stage Triage\n").count(), 1, "{name}");
        let body = section(&text, "Stage Triage").expect("the section");
        for phrase in [
            "lines/files touched",
            "risk",
            "requirement clarity",
            "reversibility",
            "| Small |",
            "| Medium |",
            "| Large / high-risk |",
            "implementer + targeted test",
            "short combined plan",
            "plan, architect, tasks, implementers, independent review + tests",
            "one-line reason",
        ] {
            assert!(body.contains(phrase), "{name} lacks '{phrase}'");
        }
        assert!(body.len() <= 1_400, "{name}: {} bytes", body.len());
    }
}

#[test]
fn orchestrator_follows_brain_triage_and_never_defaults_to_the_full_chain() {
    let text = template("orchestrator");
    let body = section(&text, "Stage Triage").expect("the section");
    assert!(body.contains("Follow brain's triage"));
    assert!(body.contains("Never default to the full chain"));
}

#[test]
fn high_risk_signals_force_the_full_chain_in_every_triage_block() {
    for name in ["brain", "mentor", "orchestrator"] {
        let text = template(name);
        let body = section(&text, "Stage Triage").expect("the section");
        assert!(
            body.contains("Any high-risk signal forces the last row"),
            "{name}"
        );
    }
}

#[test]
fn brain_dispatch_rule_matches_if_present() {
    let brain = template("brain");
    assert!(
        brain.contains("a2a_send_message {from:\"brain\""),
        "brain is expected to dispatch work"
    );
    assert!(brain.contains("12 lines"), "brain lacks the size limit");
}

/// How the orchestrator is told to use dependencies and what a dead letter means: one short section, orchestrator only.
const DEPENDENCY_HEADING: &str = "## Dependencies, dead letters and retries";

#[test]
fn orchestrator_explains_blocked_by_dead_letters_and_automatic_retries_in_a_short_block() {
    let text = template("orchestrator");
    let start = text
        .find(DEPENDENCY_HEADING)
        .expect("the dependency block is missing");
    let section: Vec<&str> = text[start..]
        .lines()
        .skip(1)
        .take_while(|l| !l.starts_with('#'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert!(section.len() <= 8, "{} lines", section.len());
    let block = section.join("\n");
    for needed in [
        "blockedBy",
        "dead_letter",
        "reply on the task",
        "cancel",
        "automatic",
    ] {
        assert!(
            block.contains(needed),
            "the block must mention {needed:?}:\n{block}"
        );
    }
    for (name, other) in templates() {
        if name != "orchestrator" {
            assert!(
                !other.contains("blockedBy"),
                "{name} must not carry the block"
            );
        }
    }
}
