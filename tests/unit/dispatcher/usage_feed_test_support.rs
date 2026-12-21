//! The rig of the usage-feed tests: a scripted opencode and temp folders. The backend panics on anything but `usage`.
use super::usage_feed::{Clock, FeedEnv, State};
use super::*;
use crate::opencode::Usage;
use crate::usage::ledger::Ledger;
use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub(super) const COPILOT: &str = "github-copilot/gpt-5";

/// What the fake opencode reports and what the feed asked it.
#[derive(Clone, Default)]
pub(super) struct Script {
    pub(super) totals: Arc<Mutex<HashMap<String, Usage>>>,
    pub(super) failing: Arc<Mutex<HashSet<String>>>,
    pub(super) asked: Arc<Mutex<Vec<String>>>,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) delay_ms: u64,
    pub(super) panics: Arc<std::sync::atomic::AtomicBool>,
}

impl Script {
    pub(super) fn set(&self, session: &str, input: i64, model: Option<&str>) {
        let usage = Usage {
            input,
            model: model.map(String::from),
            ..Usage::default()
        };
        self.totals
            .lock()
            .unwrap()
            .insert(session.to_string(), usage);
    }
}

pub(super) struct Opencode(Script);

impl Backend for Opencode {
    fn name(&self) -> &'static str {
        "opencode"
    }
    fn style(&self) -> backend::Style {
        panic!("the usage feed must only read usage")
    }
    fn session_state(&self, _: &str, _: &str) -> backend::SessionState {
        panic!("the usage feed must only read usage")
    }
    fn create_session(&self, _: &str, _: &str) -> backend::R<String> {
        panic!("the usage feed must only read usage")
    }
    fn active_ids(&self) -> backend::R<HashSet<String>> {
        panic!("the usage feed must only read usage")
    }
    fn send(
        &self,
        _: &str,
        _: &str,
        _: Option<&str>,
        _: &str,
        _: backend::Registration,
    ) -> backend::R<bool> {
        panic!("the usage feed must only read usage")
    }
    fn usage(&self, session: &str) -> Option<Usage> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        self.0.asked.lock().unwrap().push(session.to_string());
        if self.0.panics.load(Ordering::SeqCst) {
            panic!("scripted backend failure at /secret/path");
        }
        if self.0.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.0.delay_ms));
        }
        if self.0.failing.lock().unwrap().contains(session) {
            return None;
        }
        self.0.totals.lock().unwrap().get(session).cloned()
    }
    fn failure_since(&self, _: &str, _: i64) -> Option<String> {
        panic!("the usage feed must only read usage")
    }
    fn agent_known(&self, _: &str, _: Option<&str>) -> bool {
        panic!("the usage feed must only read usage")
    }
    fn interrupt(&self, _: &str) -> backend::R<()> {
        panic!("the usage feed must only read usage")
    }
    fn sent_from(&self, _: &str) -> Option<String> {
        panic!("the usage feed must only read usage")
    }
    fn session_matches(&self, _: &str, _: Option<&str>, _: &str) -> bool {
        panic!("the usage feed must only read usage")
    }
}

pub(super) struct Rig {
    pub(super) dir: PathBuf,
    pub(super) script: Script,
}

impl Rig {
    pub(super) fn new(name: &str, delay_ms: u64) -> Rig {
        let dir = std::env::temp_dir().join(format!("a2a-feed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Rig {
            dir,
            script: Script {
                delay_ms,
                ..Script::default()
            },
        }
    }

    pub(super) fn env(&self) -> FeedEnv {
        FeedEnv {
            config: self.dir.join("usage.json"),
            ledger_dir: self.dir.join("usage"),
            tz: Some(FixedOffset::east_opt(0).unwrap()),
        }
    }

    /// A dispatcher over this folder's hub (several can share it, as a restart or a second process would).
    pub(super) fn dispatcher(&self) -> Dispatcher {
        let conn = db::open(&self.dir.join("hub.db")).unwrap();
        for agent in ["orchestrator", "build"] {
            db::ensure_agent(&conn, agent).unwrap();
        }
        let mut cfg = Cfg::from_env();
        cfg.reopen = false;
        Dispatcher {
            conn,
            cfg,
            reopener: Box::new(reopen::NoReopener),
            active: (None, HashSet::new()),
            backends: Vec::new(),
            feed: Default::default(),
        }
    }

    /// The feed's memory, reading usage from this rig's scripted opencode.
    pub(super) fn state(&self) -> State {
        State::with_backend(Arc::new(Opencode(self.script.clone())))
    }

    pub(super) fn enable(&self, extra: &str) {
        std::fs::write(
            self.dir.join("usage.json"),
            format!("{{\"enabled\":true{extra}}}"),
        )
        .unwrap();
    }

    pub(super) fn ledger(&self) -> Ledger {
        let cfg = crate::usage::config::UsageConfig {
            enabled: true,
            ..Default::default()
        };
        Ledger::open(
            self.dir.join("usage"),
            wall(0),
            FixedOffset::east_opt(0).unwrap(),
            &cfg,
        )
        .unwrap()
    }

    pub(super) fn billed(&self) -> u64 {
        self.ledger()
            .rows(wall(0))
            .unwrap()
            .0
            .iter()
            .map(|r| r.input)
            .sum()
    }

    pub(super) fn row_count(&self) -> usize {
        self.ledger().rows(wall(0)).unwrap().0.len()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn wall(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap() + chrono::Duration::seconds(secs)
}

pub(super) fn clock(base: Instant, secs: u64) -> Clock {
    Clock {
        at: base + Duration::from_secs(secs),
        wall: wall(secs as i64),
    }
}
