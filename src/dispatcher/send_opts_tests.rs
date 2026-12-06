//! Per-task options of a send: the default changes nothing, and what is given reaches the runtime.
use super::*;
use std::sync::Mutex;

/// Records what `send` was asked to do.
/// (session, agent, folder, text) of one `send`.
type Call = (String, String, Option<String>, String);

struct Recording {
    calls: Mutex<Vec<Call>>,
}

impl Backend for Recording {
    fn name(&self) -> &'static str {
        "opencode"
    }
    fn style(&self) -> Style {
        Style {
            tool_prefix: "a2a_",
            assignee_note: "",
        }
    }
    fn session_state(&self, _id: &str, _dir: &str) -> SessionState {
        SessionState::Usable
    }
    fn create_session(&self, _agent: &str, _dir: &str) -> R<String> {
        Ok("s".to_string())
    }
    fn active_ids(&self) -> R<HashSet<String>> {
        Ok(HashSet::new())
    }
    fn send(
        &self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
        _registration: Registration,
    ) -> R<bool> {
        self.calls.lock().unwrap().push((
            session.to_string(),
            agent.to_string(),
            dir.map(String::from),
            text.to_string(),
        ));
        Ok(true)
    }
    fn usage(&self, _session: &str) -> Option<crate::opencode::Usage> {
        None
    }
    fn failure_since(&self, _session: &str, _since_ms: i64) -> Option<String> {
        None
    }
    fn agent_known(&self, _name: &str, _dir: Option<&str>) -> bool {
        true
    }
    fn interrupt(&self, _session: &str) -> R<()> {
        Ok(())
    }
}

#[test]
fn the_default_options_carry_nothing() {
    let opts = SendOpts::default();
    assert_eq!((opts.task_id, opts.max_turns), (None, None));
}

#[test]
fn a_backend_that_ignores_the_options_sends_exactly_as_before() {
    let backend = Recording {
        calls: Mutex::new(Vec::new()),
    };
    let opts = SendOpts {
        task_id: Some("t-1".into()),
        max_turns: Some(7),
    };
    let plain = backend.send("s", "build", Some("/p"), "hi", Registration::Unregistered);
    let with = backend.send_for_task(
        "s",
        "build",
        Some("/p"),
        "hi",
        Registration::Unregistered,
        &opts,
    );
    assert_eq!(plain, with);
    let calls = backend.calls.lock().unwrap();
    assert_eq!(
        calls.len(),
        2,
        "one send each, never a second one for the options"
    );
    assert_eq!(calls[0], calls[1], "the arguments are untouched");
}

#[test]
fn the_default_turn_limit_path_is_byte_identical_and_a_task_limit_wins() {
    use super::super::claude_flags::{effective_max_turns, max_turns_from, turn_flags};
    for env in [None, Some("20"), Some("0"), Some("junk"), Some(" 5 ")] {
        assert_eq!(
            turn_flags(effective_max_turns(None, env)),
            turn_flags(max_turns_from(env)),
            "no option: exactly the environment's answer ({env:?})"
        );
    }
    assert_eq!(effective_max_turns(Some(7), None), 7);
    assert_eq!(
        effective_max_turns(Some(7), Some("20")),
        7,
        "the task's value wins"
    );
    assert_eq!(
        turn_flags(effective_max_turns(Some(0), Some("20"))),
        Vec::<String>::new(),
        "0 still means no flag"
    );
    assert_eq!(turn_flags(7), ["--max-turns", "7"]);
}

#[test]
fn the_task_named_by_the_option_wins_over_the_one_found_in_the_prompt() {
    let id = "11111111-aaaa-4bbb-8ccc-000000000001";
    let other = "22222222-aaaa-4bbb-8ccc-000000000002";
    let prompt = format!("A2A: you are agent \"build\". Task {id} is waiting for you (project /p)");
    assert_eq!(
        super::super::claude_task_session::task_for_turn(None, &prompt, "build").as_deref(),
        Some(id)
    );
    assert_eq!(
        super::super::claude_task_session::task_for_turn(Some(other), &prompt, "build").as_deref(),
        Some(other)
    );
    assert_eq!(
        super::super::claude_task_session::task_for_turn(None, "hello", "build"),
        None
    );
}
