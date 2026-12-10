//! A result may only wake a session that really runs the requester agent, never another agent's tab.
use super::*;
use crate::opencode::SessionInfo;
use std::sync::{Arc, Mutex};

const DIR: &str = "/tmp";

/// What each fake backend sent, as `backend:session`, in order.
pub(super) type SentLog = Arc<Mutex<Vec<String>>>;

/// Stands in for a runtime backend: knows which agent each session id is running and records every send.
struct Fake {
    name: &'static str,
    sessions: Vec<(&'static str, &'static str)>,
    created: &'static str,
    /// Makes every send fail with this error, as a refusal or a transport error would.
    refuse_with: Option<&'static str>,
    sent: SentLog,
}

impl Backend for Fake {
    fn name(&self) -> &'static str {
        self.name
    }
    fn style(&self) -> backend::Style {
        backend::Style {
            tool_prefix: "a2a_",
            assignee_note: "",
        }
    }
    fn session_state(&self, _id: &str, _dir: &str) -> backend::SessionState {
        backend::SessionState::Usable
    }
    fn create_session(&self, _agent: &str, _dir: &str) -> backend::R<String> {
        Ok(self.created.to_owned())
    }
    fn active_ids(&self) -> backend::R<HashSet<String>> {
        Ok(HashSet::new())
    }
    fn send(
        &self,
        session: &str,
        _a: &str,
        _d: Option<&str>,
        _t: &str,
        _registration: backend::Registration,
    ) -> backend::R<bool> {
        self.sent
            .lock()
            .unwrap()
            .push(format!("{}:{session}", self.name));
        match self.refuse_with {
            Some(why) => Err(why.to_owned()),
            None => Ok(true),
        }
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
    fn interrupt(&self, _session: &str) -> backend::R<()> {
        Ok(())
    }
    fn sent_from(&self, session: &str) -> Option<String> {
        Some(session.to_owned())
    }
    fn session_matches(&self, session: &str, _dir: Option<&str>, agent: &str) -> bool {
        self.sessions.contains(&(session, agent))
    }
}

/// A fresh, empty folder for one test's hub database.
pub(super) fn fresh_dir() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("a2a-requester-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn dispatcher(sessions: Vec<(&'static str, &'static str)>) -> Dispatcher {
    let sent = SentLog::default();
    dispatcher_with_backends(&fresh_dir(), vec![fake("opencode", sessions, &sent)])
}

/// A dispatcher over the hub database in `dir` (created if missing); several can share one folder.
pub(super) fn dispatcher_in(
    dir: &std::path::Path,
    sessions: Vec<(&'static str, &'static str)>,
) -> Dispatcher {
    let sent = SentLog::default();
    dispatcher_with_backends(dir, vec![fake("opencode", sessions, &sent)])
}

/// One fake backend named `name` that knows `sessions` and records its sends into `sent`.
pub(super) fn fake(
    name: &'static str,
    sessions: Vec<(&'static str, &'static str)>,
    sent: &SentLog,
) -> Box<dyn Backend> {
    Box::new(Fake {
        name,
        sessions,
        created: "new-build",
        refuse_with: None,
        sent: Arc::clone(sent),
    })
}

/// The task's default backend (opencode) and a Claude Code backend, each recording its own sends.
pub(super) struct TwoBackends {
    pub(super) opencode: SentLog,
    pub(super) claude: SentLog,
}

pub(super) fn dispatcher_with_claude() -> (Dispatcher, TwoBackends) {
    let logs = TwoBackends {
        opencode: SentLog::default(),
        claude: SentLog::default(),
    };
    let backends = vec![
        fake("opencode", vec![], &logs.opencode),
        fake("claude", vec![], &logs.claude),
    ];
    (dispatcher_with_backends(&fresh_dir(), backends), logs)
}

fn dispatcher_with_backends(dir: &std::path::Path, backends: Vec<Box<dyn Backend>>) -> Dispatcher {
    let conn = db::open(&dir.join("hub.db")).unwrap();
    for agent in ["orchestrator", "build"] {
        db::ensure_agent(&conn, agent).unwrap();
    }
    // tests never open a session: a test that wants to see a reopen turns it on and injects a recording opener
    let mut cfg = Cfg::from_env();
    cfg.reopen = false;
    Dispatcher {
        conn,
        cfg,
        reopener: Box::new(reopen::NoReopener),
        feed: Default::default(),
        active: (None, HashSet::new()),
        backends,
    }
}

pub(super) fn register(d: &Dispatcher, agent: &str, session: &str) {
    d.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, backend, created_at) VALUES (?,?,?,NULL,'t')",
            rusqlite::params![agent, DIR, session],
        )
        .unwrap();
}

/// Like `register`, but the row is tagged with `backend` (`claude`) instead of the opencode default.
pub(super) fn register_backend(d: &Dispatcher, agent: &str, session: &str, backend: &str) {
    d.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, backend, created_at) VALUES (?,?,?,?,'t')",
            rusqlite::params![agent, DIR, session, backend],
        )
        .unwrap();
}

fn task(from_session: Option<&str>) -> TaskRow {
    TaskRow {
        id: "00000000-task".into(),
        context_id: "c".into(),
        from_agent: "orchestrator".into(),
        to_agent: "build".into(),
        state: "completed".into(),
        status_message: None,
        history: "[]".into(),
        artifacts: "[]".into(),
        created_at: "t".into(),
        updated_at: "t".into(),
        requester_seen_at: None,
        directory: Some(DIR.into()),
        from_directory: Some(DIR.into()),
        from_session: from_session.map(String::from),
        version: 1,
        claimed_by: Some("build".into()),
        priority: 0,
        lease_expires_at: None,
        explicit_dir: true,
    }
}

fn info(agent: Option<&str>) -> SessionInfo {
    SessionInfo {
        id: "s".into(),
        agent: agent.map(String::from),
        directory: DIR.into(),
        updated: 1,
        is_child: false,
    }
}

#[test]
fn a_lone_build_session_is_not_taken_for_the_orchestrator() {
    let running = [info(Some("build"))];
    assert_eq!(opencode::pick_running(&running, "orchestrator"), None);
    assert_eq!(opencode::pick_running(&running, "build"), Some("s".into()));
    assert_eq!(opencode::pick_running(&[info(None)], "orchestrator"), None);
}

#[test]
fn a_session_must_run_the_requester_agent_to_match() {
    assert!(backend::session_fits(
        DIR,
        Some("orchestrator"),
        DIR,
        "orchestrator"
    ));
    assert!(!backend::session_fits(
        DIR,
        Some("build"),
        DIR,
        "orchestrator"
    ));
    assert!(!backend::session_fits(DIR, None, DIR, "orchestrator"));
    assert!(!backend::session_fits(
        "/elsewhere",
        Some("orchestrator"),
        DIR,
        "orchestrator"
    ));
}

#[test]
fn a_dead_from_session_never_falls_back_to_another_agents_tab() {
    let d = dispatcher(vec![("tab-build", "build")]);
    let got = d
        .requester_session(&task(Some("tab-build")), Some(DIR))
        .unwrap();
    assert_eq!(got, None);
}

#[test]
fn the_requesters_own_session_still_gets_the_result() {
    let d = dispatcher(vec![("tab-orch", "orchestrator")]);
    let got = d
        .requester_session(&task(Some("tab-orch")), Some(DIR))
        .unwrap();
    assert_eq!(got.as_deref(), Some("tab-orch"));
    register(&d, "orchestrator", "tab-reg");
    let got = d.requester_session(&task(None), Some(DIR)).unwrap();
    assert_eq!(got.as_deref(), Some("tab-reg"));
}

#[test]
fn the_assignees_session_is_never_the_requester() {
    let d = dispatcher(vec![("same", "orchestrator")]);
    register(&d, "build", "same");
    let got = d.requester_session(&task(Some("same")), Some(DIR)).unwrap();
    assert_eq!(got, None);
}

#[test]
fn without_a_valid_requester_the_result_stays_in_the_hub() {
    let d = dispatcher(vec![]);
    assert_eq!(d.requester_session(&task(None), Some(DIR)).unwrap(), None);
    assert_eq!(d.requester_session(&task(None), None).unwrap(), None);
}

#[test]
fn a_live_session_under_a_different_backend_still_receives_a_completed_result() {
    let d = dispatcher(vec![]);
    register_backend(&d, "orchestrator", "ses-claude", "claude");
    let got = d.requester_session(&task(None), Some(DIR)).unwrap();
    assert_eq!(got.as_deref(), Some("ses-claude"));
}

#[test]
fn a_session_of_another_backend_does_not_make_the_result_ambiguous() {
    let d = dispatcher(vec![]);
    register(&d, "orchestrator", "ses-opencode");
    register_backend(&d, "orchestrator", "ses-claude", "claude");
    assert_eq!(
        d.requester_session_count(&task(None), Some(DIR)).unwrap(),
        1
    );
    assert_eq!(
        d.requester_session(&task(None), Some(DIR))
            .unwrap()
            .as_deref(),
        Some("ses-opencode")
    );
}

#[test]
fn two_sessions_of_the_task_backend_stay_ambiguous_beside_another_backend() {
    let d = dispatcher(vec![]);
    register(&d, "orchestrator", "ses-opencode-a");
    register(&d, "orchestrator", "ses-opencode-b");
    register_backend(&d, "orchestrator", "ses-claude", "claude");
    assert_eq!(
        d.requester_session_count(&task(None), Some(DIR)).unwrap(),
        2
    );
    assert_eq!(d.requester_session(&task(None), Some(DIR)).unwrap(), None);
}

#[test]
fn a_single_tab_requester_is_left_alone_and_the_assignee_gets_its_own_session() {
    let mut d = dispatcher(vec![("tab-orch", "orchestrator")]);
    register(&d, "orchestrator", "tab-orch");
    let t = task(None);
    let assignee = d.assignee_session(&t, "build", DIR).unwrap();
    assert_eq!(assignee, "new-build");
    assert_ne!(assignee, "tab-orch");
    // the requester tab still gets the result, and is never told to become `build`
    let got = d.requester_session(&t, Some(DIR)).unwrap();
    assert_eq!(got.as_deref(), Some("tab-orch"));
    assert!(
        backend::check_runs_agent(
            Some("orchestrator"),
            "build",
            backend::Registration::RegisteredForAgent
        )
        .is_err()
    );
}

#[test]
fn a_refused_session_is_retired_so_the_target_agents_own_session_is_used_next() {
    let mut d = dispatcher(vec![]);
    register(&d, "build", "tab-orch");
    let t = task(None);
    let refusal = format!(
        "{} it is running orchestrator, not build",
        backend::SESSION_REFUSED
    );
    d.delivery_failed(&t, "assignee", "build", "tab-orch", "k", &refusal)
        .unwrap();
    let live = db::sessions(
        &d.conn,
        "WHERE session_id = ? AND status = 'live'",
        &["tab-orch"],
    )
    .unwrap();
    assert!(live.is_empty(), "the refused session must be retired");
    assert_eq!(d.assignee_session(&t, "build", DIR).unwrap(), "new-build");
}

#[test]
fn a_transport_error_does_not_retire_the_session() {
    let d = dispatcher(vec![]);
    register(&d, "build", "tab-build");
    d.delivery_failed(
        &task(None),
        "assignee",
        "build",
        "tab-build",
        "k",
        "timeout",
    )
    .unwrap();
    let live = db::sessions(
        &d.conn,
        "WHERE session_id = ? AND status = 'live'",
        &["tab-build"],
    )
    .unwrap();
    assert_eq!(live.len(), 1);
}

#[test]
fn only_a_session_registered_for_the_agent_counts_as_registered() {
    let d = dispatcher(vec![]);
    register(&d, "build", "tab-build");
    assert_eq!(
        d.registration_of("tab-build", "build").unwrap(),
        backend::Registration::RegisteredForAgent
    );
    assert_eq!(
        d.registration_of("tab-build", "orchestrator").unwrap(),
        backend::Registration::Unregistered
    );
}

#[test]
fn retiring_a_refused_session_leaves_another_agents_row_with_the_same_id_live() {
    let d = dispatcher(vec![]);
    register(&d, "build", "shared-id");
    register(&d, "orchestrator", "shared-id");
    let refusal = format!("{} it is running x, not build", backend::SESSION_REFUSED);
    d.delivery_failed(&task(None), "assignee", "build", "shared-id", "k", &refusal)
        .unwrap();
    let live = db::sessions(
        &d.conn,
        "WHERE session_id = ? AND status = 'live'",
        &["shared-id"],
    )
    .unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].agent, "orchestrator");
}

#[test]
fn a_missing_backend_fails_closed_instead_of_using_another_runtime() {
    let mut d = dispatcher(vec![]);
    let err = d
        .deliver_named("claude", "s", "build", Some(DIR), "hi")
        .unwrap_err();
    assert!(err.contains("claude"), "{err}");
}

#[test]
fn session_creates_per_task_are_capped() {
    let mut d = dispatcher(vec![]);
    let t = task(None);
    for _ in 0..MAX_SESSIONS_PER_TASK {
        assert!(d.assignee_session(&t, "build", DIR).is_ok());
        d.conn
            .execute("DELETE FROM sessions WHERE agent='build'", [])
            .unwrap();
    }
    let err = d.assignee_session(&t, "build", DIR).unwrap_err();
    assert!(err.contains("already opened"), "{err}");
}

#[test]
fn the_real_send_seam_honours_the_dispatchers_registration() {
    let d = dispatcher(vec![]);
    register(&d, "build", "fresh");
    let post = |_: &str, _: &str| Ok(());
    let registered = d.registration_of("fresh", "build").unwrap();
    let delivered =
        backend::send_checked(Some(info(None)), "fresh", "build", "hi", registered, post);
    assert_eq!(delivered, Ok(true));
    let stranger = d.registration_of("other", "build").unwrap();
    let refused = backend::send_checked(Some(info(None)), "other", "build", "hi", stranger, post);
    assert!(refused.unwrap_err().starts_with(backend::SESSION_REFUSED));
}
