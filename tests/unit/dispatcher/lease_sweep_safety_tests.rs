//! The lease sweep's safety net: a mid-turn assignee never expires, the kill switch, a hop-capped failure still wakes
//! the requester, malformed leases and stale snapshots are left alone, and what the prompts ask of each side.
use super::super::nudges::{nudge_text, size_note};
use super::super::requester_tests::{dispatcher, register};
use super::tests::{
    EXPIRED, LIVE, NOW_MS, add_task, events, last_message, requester_nudges, retried, row,
};
use super::*;

fn mid_turn(d: &mut Dispatcher, session: &str) {
    d.active = (Some(Instant::now()), HashSet::from([session.to_string()]));
}

#[test]
fn a_task_whose_assignee_session_is_mid_turn_is_renewed_never_expired() {
    for retried_already in [0, 1] {
        let mut d = dispatcher(vec![]);
        register(&d, "build", "tab-build");
        add_task(&d, "task-001", "working", Some(EXPIRED), retried_already);
        d.conn
            .execute(
                "INSERT INTO events (ts, task_id, context_id, kind, agent, detail) VALUES (?, 'task-001', 'ctx', 'handover', 'build', 'tab-build')",
                [db::now()],
            )
            .unwrap();
        mid_turn(&mut d, "tab-build");
        d.lease_sweep(db::parse_ms(&db::now()) + 1000).unwrap();
        let t = row(&d, "task-001");
        assert_eq!(t.state, "working", "retried={retried_already}");
        assert_eq!(t.version, 3, "a renewal is not a change of the task");
        assert!(
            t.lease_expires_at.unwrap() > db::now(),
            "the lease was pushed out"
        );
        assert_eq!(retried(&d, "task-001"), retried_already);
        assert_eq!(
            events(&d, "task-001", "lease_retry") + events(&d, "task-001", "lease_failed"),
            0
        );
    }
}

#[test]
fn an_idle_assignee_session_does_not_keep_a_lease_alive() {
    let mut d = dispatcher(vec![]);
    register(&d, "build", "tab-build");
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    mid_turn(&mut d, "some-other-tab");
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, "task-001").state, "submitted");
}

#[test]
fn a_hop_capped_failure_wakes_the_requester_once_and_leaves_other_tasks_alone() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    d.cfg.max_hops = 0;
    register(&d, "orchestrator", "tab-orch");
    add_task(&d, "task-001", "working", Some(EXPIRED), 0);
    add_task(&d, "task-other", "working", Some(LIVE), 0);
    d.lease_sweep(NOW_MS).unwrap();
    assert_eq!(row(&d, "task-001").state, "failed");
    d.tick().unwrap();
    d.tick().unwrap();
    assert_eq!(requester_nudges(&d, "task-001"), 1, "woken exactly once");
    let delivered: i64 = d
        .conn
        .query_row(
            "SELECT COUNT(*) FROM nudges WHERE task_id = 'task-001' AND key LIKE '%:requester' AND status = 'delivered'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(delivered, 1);
    let other = row(&d, "task-other");
    assert_eq!(
        (other.state.as_str(), other.version),
        ("working", 3),
        "no hop-cap notice on an unrelated task"
    );
}

#[test]
fn a_lease_that_is_not_a_timestamp_is_never_swept() {
    let mut d = dispatcher(vec![]);
    add_task(&d, "task-bad", "working", Some("not a timestamp"), 0);
    add_task(&d, "task-empty", "working", Some(""), 0);
    d.lease_sweep(NOW_MS).unwrap();
    for id in ["task-bad", "task-empty"] {
        let t = row(&d, id);
        assert_eq!((t.state.as_str(), t.version), ("working", 3), "{id}");
        assert_eq!(retried(&d, id), 0);
    }
}

fn assignee_task() -> TaskRow {
    let d = dispatcher(vec![]);
    add_task(&d, "task-001", "submitted", None, 0);
    row(&d, "task-001")
}

#[test]
fn the_assignee_prompt_spends_no_call_on_heartbeats_and_names_the_backends_tool() {
    let task = assignee_task();
    for (prefix, tool) in [
        ("a2a_", "a2a_heartbeat_task"),
        ("mcp__a2a__", "mcp__a2a__heartbeat_task"),
    ] {
        let style = backend::Style {
            tool_prefix: prefix,
            assignee_note: "",
        };
        let text = nudge_text("assignee", &task, &style, &Default::default());
        assert!(
            text.contains(&format!(
                "Your lease is renewed while this turn runs: do not call {tool}."
            )),
            "{text}"
        );
        assert!(
            text.contains(crate::dispatcher::report::CHAT_RULE),
            "the one-token chat rule stays"
        );
        assert!(
            text.contains("ask only when no safe default exists"),
            "{text}"
        );
    }
}

/// The longest text the Claude pane wake types in one piece (`wake::one_line`).
const PANE_TEXT_MAX_CHARS: usize = 600;

#[test]
fn a_question_wakes_the_requester_to_pop_it_up_for_the_user_at_once() {
    let mut task = assignee_task();
    task.id = "8bf9ed69-1a0d-4d23-978a-7b84b5a150c7".into();
    task.state = "input-required".into();
    let style = backend::Style {
        tool_prefix: "mcp__a2a__",
        assignee_note: "",
    };
    let text = nudge_text("requester", &task, &style, &Default::default());
    for needed in [
        "pop the whole question up for the user now",
        "interactive question tool",
        "free text allowed",
        "in their own words",
        "never need a task id, an option number or a command",
    ] {
        assert!(text.contains(needed), "{text}");
    }
    assert!(
        text.chars().count() <= PANE_TEXT_MAX_CHARS,
        "{} characters: the pane wake would cut it",
        text.chars().count()
    );
}

#[test]
fn only_a_trivial_or_small_task_tells_the_worker_to_skip_the_planning_documents() {
    for size in ["trivial", "small"] {
        let note = size_note(Some(size));
        assert!(note.contains(&format!("SIZE {size}")), "{note}");
        assert!(note.contains("this message is the approved task"), "{note}");
        assert!(note.contains("no plan.md, design.md or tasks.md"), "{note}");
    }
    assert!(size_note(Some("trivial")).contains("Ask nothing"));
    for size in [Some("medium"), Some("large"), Some("unknown"), None] {
        assert_eq!(size_note(size), "", "{size:?}");
    }
}

#[test]
fn a_stale_snapshot_never_overwrites_a_task_that_moved_on() {
    let d = dispatcher(vec![]);
    add_task(&d, "task-001", "working", Some(LIVE), 0);
    let stale = row(&d, "task-001");
    d.conn
        .execute(
            "UPDATE tasks SET state='completed', version=version+1 WHERE id='task-001'",
            [],
        )
        .unwrap();
    d.post_system_message(&stale, "failed", "agent_error: too late")
        .unwrap();
    let t = row(&d, "task-001");
    assert_eq!(
        (t.state.as_str(), t.version),
        ("completed", 4),
        "the assignee's result stands"
    );
    assert_eq!(t.status_message, None);
    // and a task that is already over cannot be failed a second time
    let finished = row(&d, "task-001");
    let mut pretend_open = finished.clone();
    pretend_open.state = "working".into();
    d.post_system_message(&pretend_open, "failed", "again")
        .unwrap();
    assert_eq!(row(&d, "task-001").state, "completed");
}

#[test]
fn a_current_snapshot_still_gets_its_message() {
    let d = dispatcher(vec![]);
    add_task(&d, "task-001", "working", Some(LIVE), 0);
    d.post_system_message(&row(&d, "task-001"), "failed", "agent_error: boom")
        .unwrap();
    let t = row(&d, "task-001");
    assert_eq!((t.state.as_str(), t.version), ("failed", 4));
    assert!(last_message(&t).contains("boom"));
}
