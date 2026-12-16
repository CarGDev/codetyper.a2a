//! One dispatcher tick, run as independent stages. An error in one row or stage is logged (once per
//! distinct message per minute) and the rest still runs, so a single poisoned row can never keep the
//! lease sweep from running: "never wait forever" must not depend on every other row being healthy.
use super::*;
use std::sync::Mutex;

/// The same error text is logged at most once per this long.
const ERROR_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// Distinct messages remembered; the oldest are dropped so a stream of unique errors cannot grow memory.
const ERROR_LOG_CAPACITY: usize = 256;

/// Decides whether an error line is printed: first sight of a message, or its last print is over a minute old.
#[derive(Default)]
pub(super) struct ErrorLog {
    last_printed: HashMap<String, Instant>,
}

impl ErrorLog {
    pub(super) fn admit(&mut self, message: &str, at: Instant) -> bool {
        let due = self
            .last_printed
            .get(message)
            .is_none_or(|last| at.saturating_duration_since(*last) >= ERROR_LOG_INTERVAL);
        if !due {
            return false;
        }
        if self.last_printed.len() >= ERROR_LOG_CAPACITY {
            self.last_printed
                .retain(|_, last| at.saturating_duration_since(*last) < ERROR_LOG_INTERVAL);
        }
        if self.last_printed.len() >= ERROR_LOG_CAPACITY {
            self.last_printed.clear();
        }
        self.last_printed.insert(message.to_owned(), at);
        true
    }
}

/// One named stage of a tick.
type Stage = (&'static str, fn(&mut Dispatcher) -> R<()>);

static ERROR_LOG: Mutex<Option<ErrorLog>> = Mutex::new(None);

/// Logs one bounded line for `err` found in `stage`, unless the same line was printed in the last minute.
pub(super) fn report(stage: &str, err: &str) {
    let line = format!("tick {stage} error: {}", first_line(err));
    let mut guard = ERROR_LOG.lock().unwrap_or_else(|p| p.into_inner());
    if guard
        .get_or_insert_with(ErrorLog::default)
        .admit(&line, Instant::now())
    {
        log(&line);
    }
}

/// Task ids already named in the log (bounded: when full the memory restarts, which only repeats a line).
/// Keys are `<database path>|<task id>`, so two dispatchers (or two tests) on different databases never share a sighting.
static BLOCKED_LOGGED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
const BLOCKED_LOGGED_CAPACITY: usize = 1024;

fn first_sighting(id: &str) -> bool {
    let mut guard = BLOCKED_LOGGED.lock().unwrap_or_else(|p| p.into_inner());
    let seen = guard.get_or_insert_with(HashSet::new);
    if seen.len() >= BLOCKED_LOGGED_CAPACITY {
        seen.clear();
    }
    seen.insert(id.to_owned())
}

/// The message of a panic, bounded to one short line.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string());
    first_line(&text).chars().take(200).collect()
}

fn has_explicit_dir(t: &TaskRow) -> bool {
    t.directory.as_deref().is_some_and(|d| !d.is_empty())
        || t.from_directory.as_deref().is_some_and(|d| !d.is_empty())
}

impl Dispatcher {
    /// Runs every stage; only a stage's own failure is logged, never propagated.
    pub(super) fn tick(&mut self) -> R<()> {
        clear_project_cache();
        let stages: [Stage; 12] = [
            ("continue", |d| d.check_continue()),
            ("dependencies", |d| d.release_dependents()),
            ("assignee nudges", |d| d.nudge_assignees()),
            ("recovery", |d| d.recover_failures()),
            ("verification", |d| d.verify_results()),
            ("questions", |d| d.follow_up_questions()),
            ("unacknowledged results", |d| d.remind_unacknowledged()),
            ("pending requesters", |d| d.scan_pending_requesters()),
            ("requester nudges", |d| d.nudge_requesters()),
            ("failed turns", |d| d.check_failed_turns()),
            ("lease sweep", |d| {
                d.lease_sweep(chrono::Utc::now().timestamp_millis())
            }),
            ("usage feed", |d| d.feed_usage()),
        ];
        for (name, stage) in stages {
            let outcome = self.guarded(name, |d| {
                #[cfg(test)]
                inject::before(name, d)?;
                stage(d)
            });
            if let Err(err) = outcome {
                report(name, &err);
            }
        }
        Ok(())
    }

    /// Runs `work`, turning a panic into an error: a bug in one stage or row must not unwind the tick (and with it the
    /// dispatcher thread). A transaction a panicking stage left open is rolled back so the next stage starts clean.
    fn guarded<T>(&mut self, what: &str, work: impl FnOnce(&mut Dispatcher) -> R<T>) -> R<T> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(self))) {
            Ok(result) => result,
            Err(payload) => {
                self.recover_connection(what);
                Err(format!("{what} panicked: {}", panic_text(payload.as_ref())))
            }
        }
    }

    /// After a panic: a transaction the stage left open is rolled back. If the rollback itself fails the connection
    /// would stay inside that transaction and fail every later stage, so it is reported and replaced by a fresh one
    /// (dropping the old one ends the transaction and releases its locks).
    fn recover_connection(&mut self, what: &str) {
        if self.conn.is_autocommit() {
            return;
        }
        let rolled_back = self.rollback();
        if rolled_back.is_ok() && self.conn.is_autocommit() {
            return;
        }
        let why = rolled_back
            .err()
            .unwrap_or_else(|| "still inside a transaction".into());
        report(
            what,
            &format!("rollback failed ({why}); reopening the database connection"),
        );
        let Some(path) = self
            .conn
            .path()
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
        else {
            report(what, "the connection has no file to reopen");
            return;
        };
        match db::open(&path) {
            Ok(fresh) => self.conn = fresh,
            Err(err) => report(what, &format!("could not reopen the database: {err}")),
        }
    }

    fn rollback(&self) -> R<()> {
        #[cfg(test)]
        if inject::FAIL_ROLLBACK.with(|f| f.get()) {
            return Err("injected rollback failure".into());
        }
        self.conn.execute_batch("ROLLBACK").map_err(e)
    }

    fn nudge_assignees(&mut self) -> R<()> {
        self.note_blocked();
        let submitted = db::tasks(
            &self.conn,
            &format!(
                "WHERE state = 'submitted' AND to_agent != 'any' AND to_agent != from_agent AND NOT {}
                   AND (not_before IS NULL OR not_before <= ?) ORDER BY created_at",
                crate::hub::server_deps::BLOCKED_SQL
            ),
            &[&now()],
        )?;
        for t in submitted {
            let target = t.to_agent.clone();
            self.nudge_row(t, "assignee", &target);
        }
        Ok(())
    }

    /// Tasks waiting for dependencies get no assignee nudge; each is named once in the log.
    fn note_blocked(&self) {
        let sql = format!(
            "WHERE state = 'submitted' AND {} ORDER BY created_at LIMIT 50",
            crate::hub::server_deps::BLOCKED_SQL
        );
        let blocked = db::tasks(&self.conn, &sql, &[]).unwrap_or_else(|err| {
            report("blocked tasks lookup", &err);
            Vec::new()
        });
        let database = self.conn.path().unwrap_or("").to_string();
        for t in blocked {
            if first_sighting(&format!("{database}|{}", t.id)) {
                log(&format!(
                    "task {} waits for its dependencies; not delivered yet",
                    t.id.get(..8).unwrap_or(&t.id)
                ));
            }
        }
    }

    fn nudge_requesters(&mut self) -> R<()> {
        let since = iso_ago_ms(86_400_000);
        let mut params: Vec<&str> = WAKE_REQUESTER.to_vec();
        params.push(&since);
        let finished = db::tasks(
            &self.conn,
            "WHERE state IN (?,?,?,?,?,?) AND updated_at > ? ORDER BY updated_at",
            &params,
        )?;
        for t in finished {
            if t.from_agent == t.to_agent {
                continue;
            }
            let target = t.from_agent.clone();
            self.nudge_row(t, "requester", &target);
        }
        Ok(())
    }

    /// One row's nudge; its failure is logged and the next row still gets its turn.
    fn nudge_row(&mut self, mut t: TaskRow, kind: &str, target: &str) {
        t.explicit_dir = has_explicit_dir(&t);
        let id = t.id.clone();
        let outcome = self.guarded("nudge", |d| {
            #[cfg(test)]
            if t.id.starts_with("panic-row") {
                panic!("injected panic in a nudge row");
            }
            let dir = d.effective_directory(&t)?;
            t.directory = dir.clone();
            d.nudge(&t, kind, target, dir.as_deref())
        });
        if let Err(err) = outcome {
            report(
                &format!("{kind} nudge {}", id.get(..8).unwrap_or(&id)),
                &err,
            );
        }
    }
}

/// Test-only fault injection: makes one named stage fail or panic, and records which stages were attempted.
#[cfg(test)]
pub(super) mod inject {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone, Copy)]
    pub(in crate::dispatcher::dispatcher) enum Fault {
        Error,
        Panic,
        PanicInTransaction,
    }

    thread_local! {
        pub(in crate::dispatcher::dispatcher) static FAULT: RefCell<Option<(&'static str, Fault)>> = const { RefCell::new(None) };
        pub(in crate::dispatcher::dispatcher) static RAN: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    thread_local! {
        pub(in crate::dispatcher::dispatcher) static FAIL_ROLLBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn before(name: &'static str, d: &Dispatcher) -> R<()> {
        RAN.with(|r| r.borrow_mut().push(name));
        let fault = FAULT.with(|f| *f.borrow());
        match fault {
            Some((stage, Fault::Error)) if stage == name => Err("injected failure".into()),
            Some((stage, Fault::Panic)) if stage == name => panic!("injected panic"),
            Some((stage, Fault::PanicInTransaction)) if stage == name => {
                let _ = d.conn.execute_batch("BEGIN IMMEDIATE");
                panic!("injected panic inside a transaction")
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "release_tests.rs"]
mod release_tests;

#[cfg(test)]
#[path = "blocked_tests.rs"]
mod blocked_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_error_is_printed_once_per_minute() {
        let (mut log, start) = (ErrorLog::default(), Instant::now());
        assert!(log.admit("boom", start));
        assert!(!log.admit("boom", start + Duration::from_secs(1)));
        assert!(!log.admit("boom", start + Duration::from_secs(59)));
        assert!(log.admit("boom", start + Duration::from_secs(60)));
    }

    #[test]
    fn distinct_errors_are_each_printed() {
        let (mut log, start) = (ErrorLog::default(), Instant::now());
        assert!(log.admit("one", start));
        assert!(log.admit("two", start));
        assert!(!log.admit("one", start));
    }

    #[test]
    fn the_memory_of_printed_errors_is_bounded() {
        let (mut log, start) = (ErrorLog::default(), Instant::now());
        for n in 0..(ERROR_LOG_CAPACITY * 3) {
            assert!(log.admit(&format!("error {n}"), start));
        }
        assert!(log.last_printed.len() <= ERROR_LOG_CAPACITY);
    }
}
