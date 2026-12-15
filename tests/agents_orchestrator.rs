//! The orchestrator template stays small, keeps each gate exactly once and always shows task progress.
use std::path::Path;

/// The compact template with about 3% headroom; no capability is dropped to go lower.
const BYTE_BUDGET: usize = 16_000;

fn orchestrator() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("agents/orchestrator.md"))
        .unwrap()
}

#[test]
fn the_template_stays_within_the_compact_budget() {
    let size = orchestrator().len();
    assert!(size <= BYTE_BUDGET, "orchestrator is {size} bytes");
}

#[test]
fn every_gate_is_stated_exactly_once() {
    let text = orchestrator();
    for gate in [
        "# Autonomy and Questions",
        "without asking",
        "interactive question tool",
        "Destructive or irreversible",
        "Publishing or posting externally",
        "Secrets or credentials",
        "scope expansion",
        "# Bash Allowlist",
        "# Pre-Dispatch Gate",
        "HOP-CAPPED",
        "# Artifact Gates",
        "plan.md → design.md → tasks.md → implementation",
        "no task, no `build`",
        "Never downgrade high-risk work",
        "# Independent Verification",
        "Never claim skipped checks passed",
        "Stop after two failures",
        "Only the hub's `completed` state",
        "Never poll or sleep",
        "Never dispatch to `orchestrator`",
        "Never write or edit project files",
        "explicit posting approval",
    ] {
        assert_eq!(text.matches(gate).count(), 1, "gate '{gate}'");
    }
}

#[test]
fn dispatch_rules_keep_context_small() {
    let text = orchestrator();
    for rule in [
        "Batch related changes into one task",
        "Answer small lookups yourself",
        "at most 1200 characters",
        "Do not re-read tasks or lists without a new event",
    ] {
        assert!(text.contains(rule), "missing '{rule}'");
    }
}

#[test]
fn the_task_footer_is_a_one_line_reference() {
    let text = orchestrator();
    assert!(!text.contains("# Mandatory Dispatch Footer"));
    let footer = text
        .lines()
        .find(|line| line.trim_start().starts_with("REPORT BACK:"))
        .expect("the footer line");
    for field in [
        "Report back (mandatory)",
        "STATUS",
        "SUMMARY",
        "FILES",
        "EVIDENCE",
        "BLOCKERS",
        "a2a_update_task",
        "one token",
        "completed|failed|input-required",
        "never leave `working`",
        "no secrets",
        "complete choices",
    ] {
        assert!(footer.contains(field), "footer lacks {field}: {footer}");
    }
}

#[test]
fn the_ask_list_keeps_the_approval_and_consent_gates() {
    let text = orchestrator();
    let (_, rest) = text.split_once("Ask only for:").expect("the ask list");
    let list = rest.split("When you must ask").next().unwrap();
    for gate in ["Level 4 approvals", "review consent"] {
        assert!(list.contains(gate), "ask list lacks {gate}: {list}");
    }
}

#[test]
fn every_reply_with_tasks_shows_a_table_and_a_progress_bar_at_any_level() {
    let text = orchestrator();
    for rule in [
        "Every reply that reports or dispatches A2A tasks, at any workflow level",
        "| Agent | Task | State |",
        "Progress: [####------] 2/5 completed",
        "Only a reply with no tasks omits them",
    ] {
        assert!(text.contains(rule), "missing '{rule}'");
    }
    for conflict in [
        "For Level 3/4:",
        "No status table",
        "No artificial progress table",
        "Task table when multi-step",
        "Mention delegation only when useful",
    ] {
        assert!(!text.contains(conflict), "conflicting line '{conflict}'");
    }
}

#[test]
fn a_trivial_change_goes_to_one_implementer_with_no_plan_review_or_status_round() {
    let text = orchestrator();
    for rule in [
        "| Trivial | a value, port, flag, typo or one-line fix; obvious, reversible | one implementer; no plan, review or test run |",
        "size:\"trivial|small|medium|large\"",
        "your brief is the approved task: the implementer needs no plan.md, design.md or tasks.md",
        "A trivial or small brief is only `GOAL` and `ACCEPTANCE`, at most 400 characters, no footer",
        "never for a first trivial or small dispatch",
        "A trivial or small request with nothing open goes straight to this step",
        "never for trivial or small work",
    ] {
        assert!(text.contains(rule), "missing '{rule}'");
    }
    assert!(
        !text.contains("If the implementer's own instructions require saved plan/design/tasks"),
        "that line sent every small task through plan, design and tasks"
    );
}

#[test]
fn a_workers_question_is_always_popped_up_for_the_user_at_once() {
    let text = orchestrator();
    for rule in [
        "**A worker's question** (`input-required`) reaches you by an `A2A:` wake-up",
        "Always pop it up for the user at once, in that same turn",
        "never hold it, answer it for them or wait to be asked",
        "`answeredBefore`",
    ] {
        assert!(text.contains(rule), "missing '{rule}'");
    }
}

#[test]
fn the_user_answers_in_the_chat_in_their_own_words() {
    let text = orchestrator();
    for rule in [
        "one call with every question, option and the default, unchanged, plus a free-text answer",
        "Without that tool, write the whole question in your reply",
        "Any reply the user gives in their own words is the answer",
        "Never make the user name a task id, an option number or a command",
    ] {
        assert!(text.contains(rule), "missing '{rule}'");
    }
    assert!(
        !text.contains("Never ask in plain chat text"),
        "a question hidden behind a tool or a command is the thing being removed"
    );
}

#[test]
fn a_tab_that_belongs_to_another_agent_never_coordinates() {
    let text = orchestrator();
    assert!(text.contains("this tab is a worker's: say so and stop"));
}
