//! Shared by the ledger test files: a temp folder, fixed instants and small constructors.
use super::ledger::{FirstSeen, Ledger, LedgerRow};
use crate::opencode::Usage;
use chrono::{DateTime, TimeZone, Utc};
use std::path::PathBuf;

pub(super) const PROVIDER: &str = "github-copilot";
pub(super) const MODEL: &str = "github-copilot/gpt-5";

pub(super) fn at(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
}

pub(super) fn day_start(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
}

pub(super) fn usage(input: i64) -> Usage {
    Usage {
        input,
        ..Usage::default()
    }
}

/// A session created inside the cycle that starts on Dec 1.
pub(super) fn fresh() -> FirstSeen {
    FirstSeen::FromCreated(at(5))
}

pub(super) struct Temp(pub(super) PathBuf);

impl Temp {
    pub(super) fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("a2a-ledger2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    pub(super) fn dir(&self) -> PathBuf {
        self.0.join("usage")
    }

    pub(super) fn file(&self, name: &str) -> PathBuf {
        self.dir().join(name)
    }

    /// A ledger whose current cycle started on Dec 1.
    pub(super) fn ledger(&self) -> Ledger {
        Ledger::new(self.dir()).with_cycle_start(Some(day_start(1)))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn put(l: &Ledger, session: &str, total: i64, when: DateTime<Utc>) -> bool {
    l.ingest(session, PROVIDER, MODEL, &usage(total), when, fresh())
        .unwrap()
        .appended
}

pub(super) fn rows(l: &Ledger) -> Vec<LedgerRow> {
    l.rows(at(10)).unwrap().0
}

/// The sum of every row's input tokens, whatever the cycle.
pub(super) fn billed(l: &Ledger) -> u64 {
    rows(l).iter().map(|r| r.input).sum()
}
