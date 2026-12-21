use super::*;
use std::cell::RefCell;

fn info(agent: Option<&str>) -> Option<opencode::SessionInfo> {
    Some(opencode::SessionInfo {
        id: "s".into(),
        agent: agent.map(String::from),
        directory: "/tmp".into(),
        updated: 1,
        is_child: false,
    })
}

fn sent(agent: Option<&str>, target: &str, registration: Registration) -> (R<bool>, Vec<String>) {
    let posted = RefCell::new(vec![]);
    let result = send_checked(info(agent), "s", target, "hi", registration, |_, text| {
        posted.borrow_mut().push(text.to_owned());
        Ok(())
    });
    (result, posted.into_inner())
}

#[test]
fn a_session_on_the_target_agent_is_delivered_to() {
    let (result, posted) = sent(Some("build"), "build", Registration::Unregistered);
    assert_eq!(result, Ok(true));
    assert_eq!(posted, ["hi"]);
}

#[test]
fn a_session_on_another_agent_is_refused_and_nothing_is_posted() {
    for registration in [Registration::RegisteredForAgent, Registration::Unregistered] {
        let (result, posted) = sent(Some("build"), "orchestrator", registration);
        let err = result.unwrap_err();
        assert!(err.starts_with(SESSION_REFUSED), "{err}");
        assert!(err.contains("running build"), "{err}");
        assert!(posted.is_empty());
    }
}

#[test]
fn a_registered_session_without_a_reported_agent_gets_its_first_prompt() {
    let (result, posted) = sent(None, "build", Registration::RegisteredForAgent);
    assert_eq!(result, Ok(true));
    assert_eq!(posted, ["hi"]);
}

#[test]
fn an_unregistered_session_without_a_reported_agent_is_refused() {
    let (result, posted) = sent(None, "build", Registration::Unregistered);
    assert!(result.unwrap_err().starts_with(SESSION_REFUSED));
    assert!(posted.is_empty());
}

#[test]
fn a_vanished_session_is_an_error_not_a_refusal() {
    let result = send_checked(
        None,
        "s",
        "build",
        "hi",
        Registration::Unregistered,
        |_, _| Ok(()),
    );
    assert!(!result.unwrap_err().starts_with(SESSION_REFUSED));
}
