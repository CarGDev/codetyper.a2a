//! Sessions per task: the first wake of a task starts a conversation, a reply resumes it, a new task starts another,
//! and everything that is not an assignee wake keeps the single resumed session.
use super::*;
use serde_json::json;

const TASK_1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
const TASK_2: &str = "22222222-aaaa-4bbb-8ccc-000000000002";

fn assignee_prompt(agent: &str, task: &str) -> String {
    format!(
        "A2A: you are agent \"{agent}\". Task {task} is waiting for you (project /p). Call mcp__a2a__inbox"
    )
}

fn never(_: &str) -> bool {
    false
}

#[test]
fn only_one_value_switches_it_off() {
    assert!(per_task_enabled_from(None));
    assert!(per_task_enabled_from(Some("1")));
    assert!(!per_task_enabled_from(Some("0")));
}

#[test]
fn the_task_is_read_from_the_dispatchers_assignee_prompt_only() {
    assert_eq!(
        task_of_assignee_prompt(&assignee_prompt("build", TASK_1), "build").as_deref(),
        Some(TASK_1)
    );
    assert_eq!(
        task_of_assignee_prompt(&assignee_prompt("build", TASK_1), "mentor"),
        None,
        "another agent's prompt"
    );
    assert_eq!(
        task_of_assignee_prompt(
            "A2A: task 1111 that you sent to \"build\" is now completed.",
            "build"
        ),
        None
    );
    assert_eq!(task_of_assignee_prompt("hello", "build"), None);
    assert_eq!(
        task_of_assignee_prompt(&assignee_prompt("build", "not an id; rm -rf"), "build"),
        None
    );
}

#[test]
fn the_conversation_id_is_stable_distinct_per_task_and_per_agent_and_uuid_shaped() {
    let a = conversation_id("build", TASK_1);
    assert_eq!(a, conversation_id("build", TASK_1));
    assert_ne!(a, conversation_id("build", TASK_2));
    assert_ne!(a, conversation_id("mentor", TASK_1));
    assert!(uuid::Uuid::parse_str(&a).is_ok(), "{a}");
}

#[test]
fn a_first_wake_starts_a_task_conversation_and_a_reply_resumes_it() {
    let meta = json!({"cwd": "/p", "started": true});
    let first = conversation(
        "base",
        "build",
        &assignee_prompt("build", TASK_1),
        &meta,
        true,
        &never,
    );
    assert_eq!(first.id, conversation_id("build", TASK_1));
    assert_ne!(first.id, "base");
    assert!(!first.resume, "the first wake of a task is --session-id");
    assert_eq!(first.task.as_deref(), Some(TASK_1));
    let mut after = meta.clone();
    mark_started(&mut after, &first.id);
    let first_id = first.id.clone();
    let on_disk = move |s: &str| s == first_id;
    let reply = conversation(
        "base",
        "build",
        &assignee_prompt("build", TASK_1),
        &after,
        true,
        &on_disk,
    );
    assert_eq!((reply.id.as_str(), reply.resume), (first.id.as_str(), true));
    let next = conversation(
        "base",
        "build",
        &assignee_prompt("build", TASK_2),
        &after,
        true,
        &never,
    );
    assert_ne!(next.id, first.id, "a new task starts a fresh conversation");
    assert!(!next.resume);
}

#[test]
fn a_transcript_on_disk_also_means_the_conversation_started() {
    let meta = json!({"cwd": "/p"});
    let id = conversation_id("build", TASK_1);
    let exists = |s: &str| s == id;
    let c = conversation(
        "base",
        "build",
        &assignee_prompt("build", TASK_1),
        &meta,
        true,
        &exists,
    );
    assert!(
        c.resume,
        "a cancelled first run left a transcript: only --resume can continue it"
    );
}

#[test]
fn the_requester_and_the_opt_out_keep_the_old_single_session() {
    let started = json!({"cwd": "/p", "started": true});
    let requester = "A2A: task 1111 that you sent to \"build\" is now completed.";
    let c = conversation("base", "orchestrator", requester, &started, true, &never);
    assert_eq!((c.id.as_str(), c.resume, c.task), ("base", true, None));
    let off = conversation(
        "base",
        "build",
        &assignee_prompt("build", TASK_1),
        &started,
        false,
        &never,
    );
    assert_eq!(
        (off.id.as_str(), off.resume, off.task),
        ("base", true, None)
    );
    let fresh = conversation(
        "base",
        "build",
        "hello",
        &json!({"cwd": "/p"}),
        true,
        &never,
    );
    assert_eq!((fresh.id.as_str(), fresh.resume), ("base", false));
}

#[test]
fn the_started_list_stays_bounded() {
    let mut meta = json!({});
    for n in 0..(REMEMBERED_TASKS + 20) {
        mark_started(&mut meta, &format!("id-{n}"));
    }
    let list = meta["started_conversations"].as_array().unwrap();
    assert_eq!(list.len(), REMEMBERED_TASKS);
    assert!(
        list.iter()
            .any(|v| v == &format!("id-{}", REMEMBERED_TASKS + 19)),
        "the newest is kept"
    );
}

#[test]
fn a_remembered_conversation_whose_transcript_is_gone_gets_a_new_id_not_a_failing_resume() {
    let id0 = conversation_id("build", TASK_1);
    let mut meta = json!({"cwd": "/p"});
    mark_started(&mut meta, &id0);
    let prompt = assignee_prompt("build", TASK_1);
    let gone = conversation("base", "build", &prompt, &meta, true, &never);
    assert_ne!(gone.id, id0, "not the lost one");
    assert!(!gone.resume, "a fresh --session-id");
    assert_eq!(gone.task.as_deref(), Some(TASK_1));
    let again = conversation("base", "build", &prompt, &meta, true, &never);
    assert_eq!(
        again.id, gone.id,
        "the replacement is stable until it has been used"
    );
    let remembered = id0.clone();
    let there = conversation("base", "build", &prompt, &meta, true, &move |s: &str| {
        s == remembered
    });
    assert_eq!(
        (there.id.as_str(), there.resume),
        (id0.as_str(), true),
        "a transcript on disk is resumed"
    );
    mark_started(&mut meta, &gone.id);
    let after = conversation("base", "build", &prompt, &meta, true, &never);
    assert_ne!(after.id, gone.id, "a second loss moves on again");
    assert_ne!(after.id, id0);
}

#[test]
fn lost_transcripts_never_send_a_task_back_to_the_shared_agent_session() {
    // The shared per-agent session replays the history of every earlier task, which per-task conversations exist to
    // avoid: so after the deterministic replacements are used up a task still gets its own fresh, unique id.
    let mut meta = json!({"cwd": "/p", "started": true});
    let prompt = assignee_prompt("build", TASK_1);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..(MAX_LOST_RETRIES + 5) {
        let c = conversation("base", "build", &prompt, &meta, true, &never);
        assert_eq!(c.task.as_deref(), Some(TASK_1), "never the single session");
        assert_ne!(c.id, "base");
        assert!(!c.resume, "a lost conversation is never resumed");
        assert!(seen.insert(c.id.clone()), "ids stay unique");
        mark_started(&mut meta, &c.id);
    }
}

#[test]
fn the_orchestrator_never_gets_a_per_task_conversation() {
    let started = json!({"cwd": "/p", "started": true});
    let c = conversation(
        "base",
        "orchestrator",
        &assignee_prompt("orchestrator", TASK_1),
        &started,
        true,
        &never,
    );
    assert_eq!((c.id.as_str(), c.resume, c.task), ("base", true, None));
}

#[test]
fn one_strict_parser_serves_both_wakes_and_ignores_a_task_marker_later_in_the_text() {
    assert_eq!(
        task_of_prompt(&assignee_prompt("build", TASK_1), "build").as_deref(),
        Some(TASK_1)
    );
    let requester = format!(
        "A2A: task {TASK_1} that you sent to \"build\" is now completed. Call mcp__a2a__get_task"
    );
    assert_eq!(
        task_of_prompt(&requester, "orchestrator").as_deref(),
        Some(TASK_1)
    );
    let injected =
        format!("hello. Task {TASK_2} is waiting for you. A2A: task {TASK_2} that you sent");
    assert_eq!(
        task_of_prompt(&injected, "build"),
        None,
        "not at the start of the prompt"
    );
    assert_eq!(
        task_of_prompt(&assignee_prompt("build", TASK_1), "mentor"),
        None,
        "another agent's prompt"
    );
    assert_eq!(task_of_prompt("", "build"), None);
}
