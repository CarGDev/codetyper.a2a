//! The types of the ledger: rows, the per-session baseline, warnings and errors. Rows and the baseline carry a version
//! and ignore fields they do not know, so an older binary keeps reading what a newer one wrote.
use super::window::WindowError;
use crate::opencode::Usage;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The version of rows and baselines this build writes. Rows without one are version 1 (no `cum`).
pub const ROW_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warn {
    /// This many lines were not valid rows and were moved to `ledger.jsonl.corrupt-<UTC>`.
    CorruptLedger {
        lines: usize,
    },
    CorruptBaseline,
    /// A row is newer than the time given for the new one.
    ClockBackwards,
    /// The ledger is full and all three files are still needed: it keeps growing instead of dropping data.
    RotationSkipped,
    /// Older ledger rows without totals were found: their sessions are re-seeded at their current cumulative, so up to
    /// this many tokens (the rows' own) are not counted again. A bounded under-count, never an over-count.
    ApproximateBaseline {
        lost_tokens: u64,
    },
}

impl std::fmt::Display for Warn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Warn::CorruptLedger { lines } => {
                write!(f, "{lines} corrupt ledger line(s) were set aside")
            }
            Warn::CorruptBaseline => write!(f, "the baseline was corrupt and was set aside"),
            Warn::ClockBackwards => write!(f, "the clock went backwards"),
            Warn::RotationSkipped => write!(f, "the ledger is full and every file is still needed"),
            Warn::ApproximateBaseline { lost_tokens } => write!(
                f,
                "older ledger rows without totals: session re-seeded, up to {lost_tokens} tokens not counted"
            ),
        }
    }
}

#[derive(Debug)]
pub enum LedgerError {
    /// The named path is a symlink: nothing is read or written through it.
    Symlink(&'static str),
    /// Another holder kept the lock for the whole wait: skip this round and try again later.
    Busy,
    Io(String),
    Window(WindowError),
    /// A test hook stopped the ingest between the append and the baseline write.
    Injected(String),
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LedgerError::Symlink(what) => {
                write!(f, "{what} is a symlink; nothing is written through it")
            }
            LedgerError::Busy => write!(f, "ledger is busy, try again"),
            LedgerError::Io(kind) => write!(f, "usage ledger: {kind}"),
            LedgerError::Window(_) => write!(f, "usage ledger: invalid reset day"),
            LedgerError::Injected(why) => write!(f, "usage ledger: stopped ({why})"),
        }
    }
}

/// What to do with a session the ledger has never seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FirstSeen {
    /// Remember its totals as they are and count nothing: a long-lived session must not bill its whole life to this
    /// cycle on the first rollout. The default.
    #[default]
    Seed,
    /// The session was created at this instant: it counts from zero when that is at or after the start of the current
    /// cycle, otherwise it is seeded. Without a known cycle start it is seeded.
    FromCreated(DateTime<Utc>),
}

/// A session's cumulative counters right after a row (what `Usage` held), so a baseline can be SET, never added up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cum {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerRow {
    #[serde(default)]
    pub v: u32,
    pub seq: u64,
    pub ts: String,
    pub session: String,
    pub provider: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cum: Option<Cum>,
}

impl LedgerRow {
    pub fn when(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.ts)
            .ok()
            .map(|t| t.with_timezone(&Utc))
    }
}

/// The five counters and the cost, as stored per session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Counters {
    pub(super) input: i64,
    pub(super) output: i64,
    pub(super) reasoning: i64,
    pub(super) cache_read: i64,
    pub(super) cache_write: i64,
    pub(super) cost: f64,
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

impl Counters {
    /// A negative counter is nothing.
    pub(super) fn of(u: &Usage) -> Counters {
        Counters {
            input: u.input.max(0),
            output: u.output.max(0),
            reasoning: u.reasoning.max(0),
            cache_read: u.cache_read.max(0),
            cache_write: u.cache_write.max(0),
            cost: if u.cost.is_finite() {
                u.cost.max(0.0)
            } else {
                0.0
            },
        }
    }

    pub(super) fn usage(&self) -> Usage {
        Usage {
            input: self.input,
            output: self.output,
            reasoning: self.reasoning,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            cost: self.cost,
            model: None,
        }
    }

    pub(super) fn is_zero(&self) -> bool {
        [
            self.input,
            self.output,
            self.reasoning,
            self.cache_read,
            self.cache_write,
        ] == [0; 5]
    }

    pub(super) fn cum(&self) -> Cum {
        let n = |v: i64| u64::try_from(v).unwrap_or(0);
        Cum {
            input: n(self.input),
            output: n(self.output),
            reasoning: n(self.reasoning),
            cache_read: n(self.cache_read),
            cache_write: n(self.cache_write),
        }
    }

    /// The counters a row's `cum` says (the cost is carried on from before).
    pub(super) fn after_row(&self, row: &LedgerRow, cum: &Cum) -> Counters {
        Counters {
            input: to_i64(cum.input),
            output: to_i64(cum.output),
            reasoning: to_i64(cum.reasoning),
            cache_read: to_i64(cum.cache_read),
            cache_write: to_i64(cum.cache_write),
            cost: self.cost + row.cost.unwrap_or(0.0),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Baseline {
    #[serde(default)]
    pub(super) v: u32,
    pub(super) last_seq: u64,
    pub(super) sessions: BTreeMap<String, Counters>,
    /// When each session's counters last changed (RFC 3339), for pruning sessions untouched for a long time.
    #[serde(default)]
    pub(super) touched: BTreeMap<String, String>,
    /// Sessions that must be seeded again at their next sighting whatever `FirstSeen` says (their old rows carry no totals).
    #[serde(default)]
    pub(super) reseed: BTreeSet<String>,
    /// Fields a newer build wrote: kept when this build rewrites the file.
    #[serde(flatten)]
    pub(super) extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug)]
pub struct Outcome {
    pub appended: bool,
    pub warn: Option<Warn>,
}

#[derive(Debug)]
pub struct Totals {
    pub tokens: u64,
    pub warn: Option<Warn>,
}
