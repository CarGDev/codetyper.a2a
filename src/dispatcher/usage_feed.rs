//! The token meter's feed: a tick stage that reads the cumulative usage of the hub's live opencode sessions through the
//! backend (`Backend::usage`, the same local call the dispatcher already makes, on a bounded helper thread) and hands it to the ledger. It never
//! reads credentials or opencode's files, only counts sessions the hub registered, and can never fail or stall a tick:
//! it runs at most every `FEED_EVERY`, stops at `FEED_DEADLINE`, bounds the ledger call itself (a busy ledger is skipped)
//! and logs fixed one-line classes, never an error text or a session id.
//!
//! Every first sighting of a session is SEEDED (`FirstSeen::Seed`): the data fetched here carries no creation time of the
//! session, so the tokens it used before the meter first saw it are not counted, and a session created and used within one
//! feed interval is not counted at all (both documented in the README).
use super::*;
use crate::usage::config::UsageConfig;
use crate::usage::ledger::{FirstSeen, Ledger, LedgerError};
use crate::usage::store;
use chrono::{DateTime, FixedOffset, Utc};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::SystemTime;

/// The feed runs at most this often.
pub(super) const FEED_EVERY: Duration = Duration::from_secs(30);
/// One run never takes longer than this (checked between sessions, and it bounds the ledger call).
pub(super) const FEED_DEADLINE: Duration = Duration::from_millis(1_500);
/// At most one `usage_fed` event per this long.
const EVENT_EVERY: Duration = Duration::from_secs(600);
/// A failing session is named in the log at most this often.
const SESSION_LOG_EVERY: Duration = Duration::from_secs(3_600);
/// A ledger problem is logged at most this often.
const LEDGER_LOG_EVERY: Duration = Duration::from_secs(60);
/// Log lines kept in memory (for tests and diagnostics).
const KEPT_LINES: usize = 64;
const MIN_WAIT: Duration = Duration::from_millis(100);

/// Both clocks, passed in so a test can move time.
pub(super) struct Clock {
    pub(super) at: Instant,
    pub(super) wall: DateTime<Utc>,
}

impl Clock {
    pub(super) fn real() -> Clock {
        Clock {
            at: Instant::now(),
            wall: Utc::now(),
        }
    }
}

/// Where the settings and the ledger live, and the UTC offset (`None` = the system's).
pub(super) struct FeedEnv {
    pub(super) config: PathBuf,
    pub(super) ledger_dir: PathBuf,
    pub(super) tz: Option<FixedOffset>,
}

impl FeedEnv {
    pub(super) fn process() -> FeedEnv {
        FeedEnv {
            config: paths::usage_config_path(),
            ledger_dir: paths::usage_dir(),
            tz: None,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) ran: bool,
    pub(super) fed: usize,
    pub(super) appended: usize,
    pub(super) busy: bool,
    /// The backend or the ledger did not answer in time (or a helper from an earlier run is still running).
    pub(super) slow: bool,
}

type Settings = (Option<(Option<SystemTime>, u64)>, Result<UsageConfig, ()>);

/// What one dispatcher remembers between ticks.
#[derive(Default)]
pub(super) struct State {
    settings: Option<Settings>,
    loads: usize,
    last_run: Option<Instant>,
    cursor: usize,
    session_logged: HashMap<String, Instant>,
    ledger_logged: Option<Instant>,
    event_at: Option<Instant>,
    lines: Vec<String>,
    backend: Option<Arc<dyn Backend>>,
    /// Set while a helper thread is alive, so a hung call is never joined by a second one.
    gate: Arc<AtomicBool>,
}

impl State {
    /// A feed that reads usage from `backend` instead of the process's own opencode (tests).
    pub(super) fn with_backend(backend: Arc<dyn Backend>) -> State {
        State {
            backend: Some(backend),
            ..State::default()
        }
    }

    /// The opencode backend, built on first use (none when the environment excludes it).
    fn opencode(&mut self) -> Option<Arc<dyn Backend>> {
        if self.backend.is_none() {
            self.backend = backend::build(&BTreeSet::from(["opencode"]))
                .into_iter()
                .next()
                .map(Arc::from);
        }
        self.backend.clone()
    }

    pub(super) fn lines(&self) -> &[String] {
        &self.lines
    }

    pub(super) fn loads(&self) -> usize {
        self.loads
    }

    fn say(&mut self, line: &str) {
        log(line);
        if self.lines.len() >= KEPT_LINES {
            self.lines.remove(0);
        }
        self.lines.push(line.to_string());
    }

    /// The settings, parsed again only when the file's modification time or size changed; an invalid file is logged
    /// once per change.
    fn config(&mut self, path: &std::path::Path) -> Option<UsageConfig> {
        let stamp = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        if self
            .settings
            .as_ref()
            .is_none_or(|(known, _)| *known != stamp)
        {
            let loaded = store::load(path);
            self.loads += 1;
            if loaded.is_err() {
                self.say("usage feed: usage.json is invalid; the meter is off until it is fixed");
            }
            self.settings = Some((stamp, loaded.map_err(|_| ())));
        }
        self.settings
            .as_ref()
            .and_then(|(_, cfg)| cfg.as_ref().ok().cloned())
    }

    fn ledger_problem(&mut self, now: Instant, line: &str) {
        if self
            .ledger_logged
            .is_none_or(|at| now.saturating_duration_since(at) >= LEDGER_LOG_EVERY)
        {
            self.ledger_logged = Some(now);
            self.say(line);
        }
    }

    fn session_problem(&mut self, session: &str, now: Instant) {
        let due = self
            .session_logged
            .get(session)
            .is_none_or(|at| now.saturating_duration_since(*at) >= SESSION_LOG_EVERY);
        if due {
            self.session_logged.insert(session.to_string(), now);
            self.say("usage feed: usage read failed for a session");
        }
    }
}

/// How a call on a helper thread ended.
enum Bounded<T> {
    Done(T),
    TimedOut,
    /// The helper panicked (its message is never shown) or could not start.
    Lost,
    /// An earlier helper is still running: nothing new is started.
    Occupied,
}

/// `work` on a helper thread, waited for at most `wait`. The dispatcher must never be held by a hung call (an
/// `opencode` process, or the ledger's own 2 s lock wait), and at most one abandoned helper may live: while `gate` is
/// set no other one starts. A panic inside is caught and becomes `Lost`.
fn bounded<T: Send + 'static>(
    gate: &Arc<AtomicBool>,
    wait: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Bounded<T> {
    if gate.swap(true, Ordering::AcqRel) {
        return Bounded::Occupied;
    }
    let (tx, rx) = channel();
    let release = Arc::clone(gate);
    let spawned = std::thread::Builder::new().spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(work));
        release.store(false, Ordering::Release);
        if let Ok(value) = result {
            let _ = tx.send(value);
        }
    });
    if spawned.is_err() {
        gate.store(false, Ordering::Release);
        return Bounded::Lost;
    }
    match rx.recv_timeout(wait) {
        Ok(value) => Bounded::Done(value),
        Err(RecvTimeoutError::Timeout) => Bounded::TimedOut,
        Err(RecvTimeoutError::Disconnected) => Bounded::Lost,
    }
}

/// A session whose answer names no provider (`provider/model`) is not ingested at all.
fn has_provider(usage: &opencode::Usage) -> bool {
    usage
        .model
        .as_deref()
        .and_then(|m| m.split_once('/'))
        .is_some_and(|(provider, _)| !provider.is_empty())
}

/// One run of the feed with its clock, folders and state given (the stage passes the process's own).
pub(super) fn feed_with(
    d: &mut Dispatcher,
    st: &mut State,
    clock: &Clock,
    env: &FeedEnv,
) -> Report {
    let mut report = Report::default();
    let Some(cfg) = st.config(&env.config).filter(|c| c.enabled) else {
        return report;
    };
    if st
        .last_run
        .is_some_and(|last| clock.at.saturating_duration_since(last) < FEED_EVERY)
    {
        return report;
    }
    st.last_run = Some(clock.at);
    report.ran = true;
    let Ok(mut sessions) = db::sessions(
        &d.conn,
        "WHERE status = 'live' AND (backend IS NULL OR backend = 'opencode') ORDER BY session_id",
        &[],
    ) else {
        return report;
    };
    sessions.dedup_by(|a, b| a.session_id == b.session_id);
    let Some(backend) = st.opencode() else {
        return report;
    };
    let tz = env
        .tz
        .unwrap_or_else(|| crate::usage::cmd::local_offset(clock.wall));
    let Ok(ledger) = Ledger::open(env.ledger_dir.clone(), clock.wall, tz, &cfg) else {
        st.ledger_problem(clock.at, "usage feed: usage ledger unavailable");
        return report;
    };
    let ledger = Arc::new(ledger);
    let (started, total) = (Instant::now(), sessions.len());
    let start = if total == 0 { 0 } else { st.cursor % total };
    let mut tried = 0;
    for offset in 0..total {
        if started.elapsed() >= FEED_DEADLINE {
            break;
        }
        let id = sessions[(start + offset) % total].session_id.clone();
        let wait = FEED_DEADLINE
            .saturating_sub(started.elapsed())
            .max(MIN_WAIT);
        let asked = (Arc::clone(&backend), id.clone());
        let usage = match bounded(&st.gate.clone(), wait, move || asked.0.usage(&asked.1)) {
            Bounded::Done(Some(usage)) => usage,
            Bounded::Done(None) | Bounded::Lost => {
                tried += 1;
                st.session_problem(&id, clock.at);
                continue;
            }
            Bounded::TimedOut => {
                tried += 1;
                report.slow = true;
                st.ledger_problem(
                    clock.at,
                    "usage feed: opencode did not answer in time; skipped this run",
                );
                break;
            }
            Bounded::Occupied => {
                report.slow = true;
                break;
            }
        };
        tried += 1;
        if !has_provider(&usage) {
            continue;
        }
        let wait = FEED_DEADLINE
            .saturating_sub(started.elapsed())
            .max(MIN_WAIT);
        let (ledger, provider, wall, session) =
            (Arc::clone(&ledger), cfg.provider.clone(), clock.wall, id);
        let ingest = bounded(&st.gate.clone(), wait, move || {
            let model = usage.model.clone().unwrap_or_default();
            ledger.ingest(&session, &provider, &model, &usage, wall, FirstSeen::Seed)
        });
        match ingest {
            Bounded::Done(Ok(outcome)) => {
                report.fed += 1;
                report.appended += usize::from(outcome.appended);
            }
            Bounded::TimedOut | Bounded::Occupied | Bounded::Done(Err(LedgerError::Busy)) => {
                report.busy = true;
                st.ledger_problem(clock.at, "usage feed: usage ledger busy; skipped this run");
                break;
            }
            Bounded::Done(Err(_)) | Bounded::Lost => {
                st.ledger_problem(clock.at, "usage feed: usage ledger error; skipped this run");
                break;
            }
        }
    }
    st.cursor = if total == 0 {
        0
    } else {
        (start + tried) % total
    };
    if report.appended > 0
        && st
            .event_at
            .is_none_or(|at| clock.at.saturating_duration_since(at) >= EVENT_EVERY)
    {
        st.event_at = Some(clock.at);
        let detail = format!("sessions={} rows={}", report.fed, report.appended);
        db::record_event(&d.conn, None, None, "usage_fed", None, Some(&detail));
    }
    report
}

/// What the tick stage uses: the feed's memory, where it reads and writes, and its clock. Production takes the
/// process's own; a test builds one over a temp folder.
pub(super) struct Feed {
    pub(super) state: State,
    pub(super) env: FeedEnv,
    pub(super) clock: Box<dyn Fn() -> Clock + Send>,
}

impl Default for Feed {
    fn default() -> Feed {
        Feed {
            state: State::default(),
            env: FeedEnv::process(),
            clock: Box::new(Clock::real),
        }
    }
}

impl Dispatcher {
    /// The tick stage. It always returns `Ok`: nothing the feed meets may fail a tick.
    pub(super) fn feed_usage(&mut self) -> R<()> {
        let mut feed = std::mem::take(&mut self.feed);
        let clock = (feed.clock)();
        feed_with(self, &mut feed.state, &clock, &feed.env);
        self.feed = feed;
        Ok(())
    }
}
