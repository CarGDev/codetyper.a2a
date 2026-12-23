//! The persistence API: the one place that knows how the harness's state is stored. Everything above it (the domain
//! commands and queries, and through them the MCP tools, the CLI and the dispatcher's follow-up stages) asks a
//! repository for what it needs and never writes SQL of its own.
//!
//! A repository is not a table with create/read/update/delete. Each function is an operation the orchestration
//! needs, with its integrity rule built in: an update that must not overwrite a newer one takes the version it read
//! and reports a conflict, an attempt that is no longer current is refused at the fence, a row that must be written
//! once is written once.
//!
//! Layout. The repositories that already existed as modules of `hub` are this layer's `executions`, `questions`,
//! `requirements`, `artifacts`, `messages`, `capabilities` and `agents`; they are named here so callers depend on
//! the persistence API and not on where a file happens to live. `tasks`, `reports`, `notifications`, `events`,
//! `checkpoints` and `contracts` hold what used to be written inline in tool handlers.
//!
//! Not yet behind this API: the tool handlers that predate it (`send_message`, `update_task`, `claim_task`, the
//! session registry) and the dispatcher's delivery stages. `tests::direct_sql_does_not_spread` counts their
//! statements and fails when the number grows, so the remaining migration can only go one way.
use rusqlite::Connection;
use std::time::Duration;

pub mod checkpoints;
pub mod contracts;
pub mod events;
pub mod metrics;
pub mod notifications;
pub mod nudge_checks;
pub mod reports;
pub mod tasks;

pub use crate::hub::agent_registry as agents;
pub use crate::hub::{artifacts, capabilities, executions, messages, questions, requirements};

/// Why a persistence operation did not happen. A caller can tell "somebody else changed it" from "it is not there"
/// from "the database said no" without reading a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    NotFound(String),
    /// The row changed since it was read: the write was not applied.
    Conflict {
        what: String,
        expected: i64,
    },
    /// The caller acts for an execution attempt that is no longer the current one.
    Stale(String),
    Invalid(String),
    Internal(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NotFound(what) => write!(f, "{what} not found"),
            StoreError::Conflict { what, expected } => write!(
                f,
                "{what} changed while it was being updated (it was read at version {expected}); read it again"
            ),
            StoreError::Stale(why) | StoreError::Invalid(why) | StoreError::Internal(why) => {
                f.write_str(why)
            }
        }
    }
}

impl From<StoreError> for String {
    fn from(err: StoreError) -> String {
        err.to_string()
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> StoreError {
        StoreError::Internal(err.to_string())
    }
}

/// Typed identifiers, so a task id cannot be passed where an execution id is meant. They hold the same text the
/// database holds and read as `&str`.
macro_rules! text_id {
    ($name:ident, $what:literal) => {
        #[doc = $what]
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name(pub String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::ops::Deref for $name {
            type Target = str;
            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(text: &str) -> Self {
                $name(text.to_owned())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(TaskId, "The id of a logical task.");
text_id!(ExecutionId, "The id of one attempt at a task.");
text_id!(ContextId, "The id of a context: a group of related tasks.");
text_id!(AgentName, "An agent, by the name it is addressed with.");

/// The id of a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QuestionId(pub i64);

/// How often a transaction that could not start because the database was busy is tried again.
const BUSY_RETRIES: u32 = 3;
const BUSY_WAIT: Duration = Duration::from_millis(120);

fn is_busy(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(code.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// The unit of work: everything `work` writes is committed together or not at all. The write lock is taken at the
/// start (`BEGIN IMMEDIATE`), so two writers queue instead of failing half way; a database that stays busy past the
/// connection's own timeout is tried a bounded number of times and then reported, never retried for ever. Nothing
/// that waits on a model, a person or a network belongs inside `work`.
pub fn transaction<T>(
    conn: &Connection,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let mut attempt = 0;
    loop {
        match conn.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => break,
            Err(err) if is_busy(&err) && attempt < BUSY_RETRIES => {
                attempt += 1;
                std::thread::sleep(BUSY_WAIT * attempt);
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    match work() {
        Ok(value) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/store/tests.rs"]
mod tests;
