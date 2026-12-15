//! `/a2a-answer`, `/a2a-continue` and `/a2a-cancel` are real command files (opencode and Claude Code read them), and the
//! optional panels plugin no longer registers the same slash names.
use std::path::Path;

fn read(file: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file))
        .unwrap_or_else(|e| panic!("{file}: {e}"))
}

const COMMANDS: [(&str, &[&str]); 3] = [
    (
        "a2a-answer",
        &[
            "a2a_inbox",
            "a2a_send_message",
            "VERBATIM",
            "Never answer a question on the user's behalf",
        ],
    ),
    ("a2a-continue", &["oc continue", "oc status", "HOP-CAPPED"]),
    (
        "a2a-cancel",
        &[
            "a2a_cancel_task",
            "a2a_list_tasks",
            "Do not cancel anything the user did not name",
        ],
    ),
];

#[test]
fn each_command_file_names_its_tool_and_stays_short() {
    for (name, needles) in COMMANDS {
        let text = read(&format!("commands/{name}.md"));
        assert!(
            text.lines().count() <= 35,
            "{name}: {} lines",
            text.lines().count()
        );
        assert!(text.starts_with("---\ndescription: "), "{name}");
        assert!(text.contains("\nagent: orchestrator\n"), "{name}");
        assert!(text.contains("$ARGUMENTS"), "{name}");
        for needle in needles {
            assert!(text.contains(needle), "{name} lacks {needle}");
        }
        assert!(
            text.contains("single chat-token rule does not apply"),
            "{name}: must say the one-token rule is for agents, not for the user"
        );
    }
}

#[test]
fn the_answer_command_never_chooses_for_the_user() {
    let text = read("commands/a2a-answer.md");
    assert!(text.contains("Never pick an option the user did not name"));
    assert!(!text.to_lowercase().contains("choose the default for"));
}

#[test]
fn the_answer_command_takes_the_users_own_words_without_an_id_or_an_option_number() {
    let text = read("commands/a2a-answer.md");
    for needed in [
        "in their own words",
        "no task id and no option number",
        "One task is waiting: send the whole text",
        "answer in the orchestrator chat instead",
    ] {
        assert!(text.contains(needed), "a2a-answer lacks '{needed}'");
    }
}

#[test]
fn a_waiting_question_points_the_user_at_the_chat_not_at_a_command() {
    let panels = read("plugins/a2a/src/panels.tsx");
    assert!(panels.contains("reply in the orchestrator chat in your own words"));
    assert!(
        !panels.contains("Run /a2a-answer"),
        "a slash command run in a worker's tab would switch that tab to the orchestrator"
    );
}

#[test]
fn the_panels_plugin_keeps_palette_entries_but_no_slash_names() {
    let panels = read("plugins/a2a/src/panels.tsx");
    for id in ["a2a.answer", "a2a.continue", "a2a.cancel"] {
        assert!(
            panels.contains(&format!("id: \"{id}\"")),
            "{id} left the palette"
        );
    }
    assert!(panels.matches("palette: true").count() >= 3);
    assert!(
        !panels.contains("slash:"),
        "the command files own the slash names now"
    );
}
