//! Pure rules for a requester delivery that found no session yet. The dispatcher reads the nudge
//! row and looks up requester sessions, asks `next_step`, and applies the answer; nothing here
//! reads a clock, a database or a backend.
//!
//! All instants are epoch milliseconds so the caller picks the unit conversion once.

/// Delay after the first missed attempt.
pub const BACKOFF_BASE_MS: u64 = 15_000;

/// The delay never grows past this.
pub const BACKOFF_CAP_MS: u64 = 300_000;

/// Reopens allowed per folder per hour: the `reopen` events of the folder (its canonical path) in the last hour.
pub const FOLDER_REOPEN_CAP_PER_HOUR: u32 = 9;

/// Reopens a single pending row may trigger; a second miss after it gives up.
pub const ROW_REOPEN_CAP: u32 = 1;

/// Delay before the next try after `attempts` earlier misses: 15 s, 30 s, 60 s, ... capped at 300 s.
pub fn backoff_ms(attempts: u32) -> u64 {
    let doublings = attempts.min(16);
    BACKOFF_BASE_MS
        .saturating_mul(1_u64 << doublings)
        .min(BACKOFF_CAP_MS)
}

/// Where a nudge row stands. Only `Pending` ever gets a step; the others are the exactly-once guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    Pending,
    Delivering,
    Delivered,
    Dead,
}

/// What the dispatcher knows about one pending requester delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub status: RowStatus,
    /// Earlier misses of this row; feeds the backoff.
    pub attempts: u32,
    /// The row is not due before this instant.
    pub next_attempt_at_ms: i64,
    /// Reopens this row already triggered.
    pub reopen_attempts: u32,
}

/// The facts around the row, gathered by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct World {
    /// Sessions running the requester agent in the requester's folder, never the assignee's own.
    pub requester_sessions: usize,
    /// The task's context reached the hop cap.
    pub hop_capped: bool,
    /// Reopens already made in this folder within the last hour.
    pub folder_reopens_last_hour: u32,
}

/// Why a row is held back instead of delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldReason {
    HopCap,
    TwoRequesterSessions,
    ReopenCap,
}

impl HoldReason {
    pub fn reason(self) -> &'static str {
        match self {
            Self::HopCap => "hop cap",
            Self::TwoRequesterSessions => "two requester sessions",
            Self::ReopenCap => "reopen cap",
        }
    }

    /// What the user can do to release the hold, when there is a command for it.
    pub fn suggestion(self) -> Option<&'static str> {
        match self {
            Self::HopCap => Some("oc continue"),
            Self::TwoRequesterSessions | Self::ReopenCap => None,
        }
    }
}

/// Why the dispatcher stops trying; the result stays in the hub and `oc status` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GiveUpReason {
    ReopenProducedNoSession,
}

impl GiveUpReason {
    pub fn reason(self) -> &'static str {
        match self {
            Self::ReopenProducedNoSession => "reopen did not produce a session",
        }
    }
}

/// The one thing to do with a row now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the row is not pending, so a second tick never resends it.
    Idle,
    /// Not due yet.
    Wait {
        until_ms: i64,
    },
    /// Claim the row and send to the single requester session.
    Deliver,
    /// Ask the launcher to open a requester session, once.
    Reopen,
    Hold(HoldReason),
    GiveUp(GiveUpReason),
}

/// Decides the next step. Order matters: the exactly-once guard first, then timing, then the hop
/// cap (a held result adds no hops, even with a session open), then the sessions found.
pub fn next_step(row: &Row, world: &World, now_ms: i64) -> Step {
    if row.status != RowStatus::Pending {
        return Step::Idle;
    }
    if row.next_attempt_at_ms > now_ms {
        return Step::Wait {
            until_ms: row.next_attempt_at_ms,
        };
    }
    if world.hop_capped {
        return Step::Hold(HoldReason::HopCap);
    }
    match world.requester_sessions {
        1 => Step::Deliver,
        0 => step_without_session(row, world),
        _ => Step::Hold(HoldReason::TwoRequesterSessions),
    }
}

/// `row.reopen_attempts` is set to 1 by `pending_flow::spend_reopen` when the one reopen of a row is spent, so a
/// row that still finds no session afterwards gives up.
fn step_without_session(row: &Row, world: &World) -> Step {
    if row.reopen_attempts >= ROW_REOPEN_CAP {
        return Step::GiveUp(GiveUpReason::ReopenProducedNoSession);
    }
    if world.folder_reopens_last_hour >= FOLDER_REOPEN_CAP_PER_HOUR {
        return Step::Hold(HoldReason::ReopenCap);
    }
    Step::Reopen
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/pending_tests.rs"]
mod tests;
