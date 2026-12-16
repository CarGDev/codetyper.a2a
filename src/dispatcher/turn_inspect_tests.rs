use super::super::lease_sweep::tests::{add_task, events, row};
use super::super::requester_tests::dispatcher;
use super::*;

fn is_question(reply: &str) -> bool {
    matches!(classify(reply), TurnEnd::Question(_))
}

#[test]
fn a_reply_that_ends_by_asking_the_reader_to_decide_is_a_question() {
    for reply in [
        "I looked at both services.\n\nShould I reuse the existing implementation or create a new service?",
        "The schema has two candidates. Which option do you want me to take?",
        "Tests need a database.\n\nDo you want me to start one with docker, or use the in-memory fake?",
        "I can not write outside the repository. May I edit /etc/hosts?",
        "Both approaches work. Let me know which one you prefer and I will continue.",
    ] {
        assert!(is_question(reply), "{reply}");
    }
}

#[test]
fn questions_that_are_not_for_the_reader_are_not_questions() {
    for reply in [
        // rhetorical, answered by the agent itself
        "Why did the test fail? Because the fixture was stale. I regenerated it and all 12 tests pass.",
        // inside documentation the agent wrote
        "I added the FAQ:\n\n```md\n## Should I use the v2 API?\nYes.\n```\n\nThe page builds.",
        // quoted
        "The user-facing prompt now reads \"Do you want to continue?\" and the handler is wired.",
        // inline code and a quoted line
        "Renamed `should_i_retry?` to `can_retry`.\n\n> Should I keep the old name?\n\nNo callers are left.",
        // a question mark without a decision for the reader
        "Fixed the regex for `a?b`. What a strange bug?",
        // asks in the middle, then goes on and finishes
        "Should I keep the cache? I kept it, since removing it changes behavior. Everything is committed to the task.",
        "",
    ] {
        assert!(!is_question(reply), "{reply}");
    }
}

#[test]
fn a_claimed_ending_without_a_report_is_told_apart_from_an_unclear_one() {
    assert_eq!(classify("done"), TurnEnd::ClaimsDone);
    assert_eq!(
        classify("All good.\n\nSTATUS: completed\nSUMMARY: shipped"),
        TurnEnd::ClaimsDone
    );
    assert_eq!(classify("failed"), TurnEnd::ClaimsFailed);
    assert_eq!(classify("I will now run the tests."), TurnEnd::Unclear);
}

#[test]
fn a_detected_question_parks_the_task_once_and_is_marked_as_detected() {
    let d = dispatcher(vec![]);
    add_task(&d, "task-q", "working", Some("2000-01-01T00:00:00.000Z"), 0);
    let text = "Should I reuse the existing service or create a new one?";
    d.park_detected_question(&row(&d, "task-q"), text).unwrap();
    let parked = row(&d, "task-q");
    assert_eq!(
        parked.state, "input-required",
        "it waits for an answer instead of being failed"
    );
    assert!(
        parked.status_message.unwrap().contains(text),
        "the agent's words are data on the task"
    );
    let (mechanism, state): (String, String) = d
        .conn
        .query_row(
            "SELECT mechanism, state FROM task_questions WHERE task_id = 'task-q'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((mechanism.as_str(), state.as_str()), ("detected", "open"));
    assert_eq!(events(&d, "task-q", "question_detected"), 1);
    assert_eq!(
        d.detected_question(&row(&d, "task-q")),
        None,
        "a task is inspected for a question only once"
    );
}
