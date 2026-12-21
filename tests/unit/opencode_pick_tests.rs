//! Which opencode session a tool call comes from: the one running a turn, else the one idle tab of that agent in the
//! folder that was used in the last 10 minutes; never a guess between several, never an unknown agent.
use super::*;
use serde_json::json;

const NOW: i64 = 1_000_000_000_000;
const DIR: &str = "/proj";

fn session(id: &str, agent: Option<&str>, age_secs: i64) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        agent: agent.map(String::from),
        directory: DIR.into(),
        updated: NOW - age_secs * 1000,
        is_child: false,
    }
}

fn pick(running: &[SessionInfo], idle: &[SessionInfo]) -> Pick {
    pick_requester_session(DIR, running, idle, "orchestrator", NOW)
}

#[test]
fn one_idle_orchestrator_tab_used_in_the_last_ten_minutes_is_recorded() {
    let idle = [session("ses_a", Some("orchestrator"), 60)];
    assert_eq!(pick(&[], &idle), Pick::One("ses_a".into()));
    let edge = [session(
        "ses_a",
        Some("orchestrator"),
        IDLE_TAB_MAX_AGE_SECS,
    )];
    assert_eq!(
        pick(&[], &edge),
        Pick::One("ses_a".into()),
        "exactly 10 minutes still counts"
    );
}

#[test]
fn an_idle_tab_older_than_ten_minutes_is_not_recorded() {
    let idle = [session(
        "ses_a",
        Some("orchestrator"),
        IDLE_TAB_MAX_AGE_SECS + 1,
    )];
    assert_eq!(pick(&[], &idle), Pick::None);
}

#[test]
fn two_idle_orchestrator_tabs_are_ambiguous() {
    let idle = [
        session("ses_a", Some("orchestrator"), 10),
        session("ses_b", Some("orchestrator"), 20),
    ];
    assert_eq!(
        pick(&[], &idle),
        Pick::Ambiguous("two idle orchestrator tabs")
    );
}

#[test]
fn a_running_session_still_wins_over_an_idle_one() {
    let running = [session("ses_run", Some("orchestrator"), 0)];
    let idle = [session("ses_idle", Some("orchestrator"), 30)];
    assert_eq!(pick(&running, &idle), Pick::One("ses_run".into()));
}

#[test]
fn two_running_sessions_are_ambiguous_and_do_not_fall_back_to_an_idle_one() {
    let running = [
        session("ses_r1", Some("orchestrator"), 0),
        session("ses_r2", Some("orchestrator"), 0),
    ];
    let idle = [session("ses_idle", Some("orchestrator"), 30)];
    assert_eq!(
        pick(&running, &idle),
        Pick::Ambiguous("two running orchestrator tabs")
    );
}

#[test]
fn another_agents_tab_and_an_unknown_agent_are_never_recorded() {
    let idle = [
        session("ses_b", Some("build"), 10),
        session("ses_n", None, 10),
    ];
    assert_eq!(pick(&[], &idle), Pick::None);
    assert_eq!(pick(&[session("ses_n", None, 0)], &[]), Pick::None);
}

#[test]
fn a_session_of_another_folder_or_with_no_known_time_is_ignored() {
    let mut elsewhere = session("ses_e", Some("orchestrator"), 10);
    elsewhere.directory = "/elsewhere".into();
    let unknown_time = SessionInfo {
        updated: 0,
        ..session("ses_u", Some("orchestrator"), 0)
    };
    assert_eq!(pick(&[], &[elsewhere, unknown_time]), Pick::None);
}

#[test]
fn a_future_update_time_is_not_recent() {
    let future = [SessionInfo {
        updated: NOW + 5_000,
        ..session("ses_f", Some("orchestrator"), 0)
    }];
    assert_eq!(pick(&[], &future), Pick::None);
}

#[test]
fn a_cut_off_session_list_is_reported_and_a_complete_one_is_not() {
    let entry = |n: usize| json!({"id": format!("ses_{n}"), "agent": "build", "location": {"directory": "/p"}, "time": {"updated": 1}});
    let full: Vec<Value> = (0..LIST_LIMIT).map(entry).collect();
    let (sessions, cut) = parse_sessions(&Value::Array(full));
    assert_eq!((sessions.len(), cut), (LIST_LIMIT, true));
    let few: Vec<Value> = (0..3).map(entry).collect();
    assert!(!parse_sessions(&Value::Array(few)).1);
    let mut with_child = vec![
        json!({"id": "ses_c", "parentID": "ses_0", "location": {"directory": "/p"}, "time": {"updated": 1}}),
    ];
    with_child.extend((0..LIST_LIMIT - 1).map(entry));
    let (kept, cut) = parse_sessions(&Value::Array(with_child));
    assert_eq!(
        (kept.len(), cut),
        (LIST_LIMIT - 1, true),
        "children are dropped but the cut-off is still seen"
    );
    let (none, cut) = parse_sessions(&Value::Null);
    assert!(none.is_empty() && !cut);
}

fn ids(list: &[&str]) -> std::collections::HashSet<String> {
    list.iter().map(|id| id.to_string()).collect()
}

#[test]
fn the_prompt_goes_to_the_session_that_already_runs_the_orchestrator() {
    let sessions = [
        session("ses_worker", Some("build"), 1),
        session("ses_orch", Some("orchestrator"), 50),
    ];
    let before = ids(&["ses_worker", "ses_orch"]);
    assert_eq!(
        pick_prompt_target(&sessions, &before, &ids(&[]), "orchestrator"),
        PromptTarget::Running("ses_orch".into())
    );
}

#[test]
fn the_newest_tab_of_another_agent_is_never_taken_over() {
    let sessions = [session("ses_worker", Some("build"), 1)];
    let before = ids(&["ses_worker"]);
    assert_eq!(
        pick_prompt_target(&sessions, &before, &ids(&[]), "orchestrator"),
        PromptTarget::None,
        "it existed before the project was opened and runs build"
    );
}

#[test]
fn a_worker_session_that_was_switched_to_the_orchestrator_is_still_the_workers() {
    let sessions = [session("ses_worker", Some("orchestrator"), 1)];
    assert_eq!(
        pick_prompt_target(
            &sessions,
            &ids(&["ses_worker"]),
            &ids(&["ses_worker"]),
            "orchestrator"
        ),
        PromptTarget::None
    );
}

#[test]
fn only_a_session_that_appeared_after_the_open_becomes_the_orchestrator() {
    let sessions = [
        session("ses_new", None, 0),
        session("ses_old", Some("build"), 30),
    ];
    assert_eq!(
        pick_prompt_target(&sessions, &ids(&["ses_old"]), &ids(&[]), "orchestrator"),
        PromptTarget::Fresh("ses_new".into())
    );
    assert_eq!(
        pick_prompt_target(
            &sessions,
            &ids(&["ses_old"]),
            &ids(&["ses_new"]),
            "orchestrator"
        ),
        PromptTarget::None,
        "a new session the dispatcher opened for a worker is not free"
    );
}

#[test]
fn a_new_session_that_already_runs_another_agent_is_never_switched() {
    let sessions = [session("ses_new_worker", Some("build"), 0)];
    assert_eq!(
        pick_prompt_target(&sessions, &ids(&[]), &ids(&[]), "orchestrator"),
        PromptTarget::None,
        "the dispatcher may have opened it a moment before its row was written"
    );
}

#[test]
fn a_sub_session_is_never_the_prompt_target() {
    let mut child = session("ses_child", Some("orchestrator"), 1);
    child.is_child = true;
    assert_eq!(
        pick_prompt_target(&[child], &ids(&[]), &ids(&[]), "orchestrator"),
        PromptTarget::None
    );
}
