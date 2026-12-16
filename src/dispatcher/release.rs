//! Tasks that wait for other tasks (`blockedBy`): release them when every dependency is completed, fail them when a
//! dependency can never complete. Decisions come from task states and the `task_deps` table only, never from message
//! text, so nothing an agent writes can release or fail a task. Every outcome writes an event.
//!
//! Release is a compare-and-set (`released_at IS NULL`) inside one immediate transaction per task, so two dispatchers
//! racing for the same task have exactly one winner. The nudge that wakes the assignee is not created here: the normal
//! assignee stage runs right after and picks a released task up once (its key is task + status message + kind).
//!
//! A dependency that is dead-lettered has no task state of its own yet; only `failed`, `canceled` and `rejected`
//! dependencies are propagated until the delivery retry unit makes a dead letter fail its task.
use super::lease_sweep::SYSTEM_MARKER;
use super::posting::short_id;
use super::tick_stages::report;
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

/// Tasks handled per pass and kind, oldest first, so a large backlog cannot stretch a tick.
const BATCH_LIMIT: i64 = 100;

const DEPENDENCY_FAILED_MARKER: &str = "dependency-failed";

/// States a dependency never leaves successfully.
const NEVER_COMPLETES: &str = "('failed','canceled','rejected')";

use crate::hub::server_deps::{ORPHANED_SQL, READY_SQL, SELF_DEPENDENT_SQL};

fn immediate(conn: &Connection) -> R<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(e)
}

/// Why an unreleased task with no dependency rows left is released (see `ORPHANED_SQL`).
const NO_DEPS_LEFT: &str = "no dependencies left";

/// Release every waiting task whose dependencies are all completed, and every orphaned one whose dependency rows are
/// gone (at most `BATCH_LIMIT` of each, oldest first). Returns how many this call released. A row that fails is logged
/// and skipped; the others are still released.
pub(super) fn release_ready(conn: &Connection, now: &str) -> R<usize> {
    Ok(release_matching(conn, now, READY_SQL, None)?
        + release_matching(conn, now, ORPHANED_SQL, Some(NO_DEPS_LEFT))?)
}

fn release_matching(conn: &Connection, now: &str, condition: &str, why: Option<&str>) -> R<usize> {
    let sql =
        format!("SELECT id FROM tasks WHERE {condition} ORDER BY created_at LIMIT {BATCH_LIMIT}");
    let ids: Vec<String> = conn
        .prepare(&sql)
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)?;
    let mut released = 0;
    for id in ids {
        #[cfg(test)]
        inject::at_row();
        match release_one(conn, &id, now, condition, why) {
            Ok(true) => released += 1,
            Ok(false) => {}
            Err(err) => report(&format!("release {}", short_id(&id)), &err),
        }
    }
    Ok(released)
}

fn release_one(
    conn: &Connection,
    id: &str,
    now: &str,
    condition: &str,
    why: Option<&str>,
) -> R<bool> {
    let tx = immediate(conn)?;
    #[cfg(test)]
    inject::in_transaction();
    let changed = tx
        .execute(
            &format!("UPDATE tasks SET released_at = ?, version = version + 1 WHERE id = ? AND {condition}"),
            params![now, id],
        )
        .map_err(e)?;
    if changed != 1 {
        return Ok(false);
    }
    let detail = match why {
        Some(why) => why.to_string(),
        None => tx
            .query_row(
                "SELECT COUNT(*) FROM task_deps WHERE task_id = ?",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .map_err(e)?
            .to_string(),
    };
    let context: String = tx
        .query_row("SELECT context_id FROM tasks WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .map_err(e)?;
    db::record_event(
        &tx,
        Some(id),
        Some(&context),
        "dep_released",
        Some("dispatcher"),
        Some(&detail),
    );
    tx.commit().map_err(e)?;
    Ok(true)
}

impl Dispatcher {
    /// The dependency stage of a tick: release what is ready, then fail what can never run. Each part runs even if the
    /// other fails.
    pub(super) fn release_dependents(&mut self) -> R<()> {
        let released = release_ready(&self.conn, &now());
        let invalid = self.fail_self_dependent();
        let failed = self.fail_orphans();
        released.map(|_| ()).and(invalid).and(failed)
    }

    /// Fail waiting tasks that have a dependency in a state it can never leave successfully. A failed dependent is
    /// itself such a dependency for its own dependents, which the next pass fails: a chain unwinds one level per tick.
    fn fail_orphans(&self) -> R<()> {
        let sql = format!(
            "SELECT t.id, MIN(p.id), p.state FROM tasks t
             JOIN task_deps d ON d.task_id = t.id JOIN tasks p ON p.id = d.depends_on
             WHERE t.state = 'submitted' AND t.released_at IS NULL AND t.claimed_by IS NULL AND p.state IN {NEVER_COMPLETES}
               AND d.dependency_type != 'optional'
             GROUP BY t.id ORDER BY t.created_at LIMIT {BATCH_LIMIT}"
        );
        let found: Vec<(String, String, String)> = self
            .conn
            .prepare(&sql)
            .map_err(e)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        for (id, dependency, state) in found {
            let text = format!("dependency {} {state}", short_id(&dependency));
            if let Err(err) = self.fail_dependent(&id, &text, "dep_failed") {
                report(&format!("dependency failure {}", short_id(&id)), &err);
            }
        }
        Ok(())
    }

    /// A task that lists itself as a dependency (only through a corrupted row) can never run: fail it, once, with an
    /// event, instead of leaving it waiting for ever.
    fn fail_self_dependent(&self) -> R<()> {
        let sql = format!(
            "SELECT id FROM tasks WHERE {SELF_DEPENDENT_SQL} ORDER BY created_at LIMIT {BATCH_LIMIT}"
        );
        let ids: Vec<String> = self
            .conn
            .prepare(&sql)
            .map_err(e)?
            .query_map([], |r| r.get(0))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        for id in ids {
            if let Err(err) = self.fail_dependent(&id, "invalid dependency", "dep_invalid") {
                report(&format!("invalid dependency {}", short_id(&id)), &err);
            }
        }
        Ok(())
    }

    /// Fail one waiting task with `text`, only while it is still `submitted`, unreleased and unclaimed and nobody
    /// changed it since it was read.
    fn fail_dependent(&self, id: &str, text: &str, event: &str) -> R<()> {
        let tx = immediate(&self.conn)?;
        let Some(t) = db::task_by_id(&tx, id)? else {
            return Ok(());
        };
        let mut history: Value = serde_json::from_str(&t.history).map_err(e)?;
        let msg = json!({
            "messageId": Uuid::new_v4().to_string(), "role": "agent", "from": "dispatcher",
            SYSTEM_MARKER: DEPENDENCY_FAILED_MARKER,
            "parts": [{ "text": text }], "timestamp": now(), "taskId": t.id,
        });
        history
            .as_array_mut()
            .ok_or_else(|| format!("the history of task {} is not a list", short_id(id)))?
            .push(msg.clone());
        let ts = now();
        let changed = tx
            .execute(
                "UPDATE tasks SET state='failed', status_message=?, history=?, updated_at=?, completed_at=?, version=version+1
                 WHERE id=? AND version=? AND state='submitted' AND released_at IS NULL AND claimed_by IS NULL",
                params![msg.to_string(), history.to_string(), ts, ts, id, t.version],
            )
            .map_err(e)?;
        if changed != 1 {
            return Ok(());
        }
        db::record_event(
            &tx,
            Some(id),
            Some(&t.context_id),
            event,
            Some("dispatcher"),
            Some(text),
        );
        db::record_event(
            &tx,
            Some(id),
            Some(&t.context_id),
            "state_change",
            Some("dispatcher"),
            Some("failed"),
        );
        tx.commit().map_err(e)?;
        log(&format!("task {}: {text}; failed", short_id(id)));
        Ok(())
    }
}

/// Test-only hooks: a start gate before every row (to force two threads to contend) and a panic inside the release
/// transaction.
#[cfg(test)]
pub(super) mod inject {
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Barrier};

    thread_local! {
        pub(in crate::dispatcher::dispatcher) static GATE: RefCell<Option<Arc<Barrier>>> = const { RefCell::new(None) };
        pub(in crate::dispatcher::dispatcher) static GATE_HITS: Cell<usize> = const { Cell::new(0) };
        pub(in crate::dispatcher::dispatcher) static PANIC_IN_RELEASE: Cell<bool> = const { Cell::new(false) };
    }

    /// Before each row: wait at this thread's gate (if any), so two threads attempt every row together.
    pub(super) fn at_row() {
        GATE_HITS.with(|h| h.set(h.get() + 1));
        let gate = GATE.with(|g| g.borrow().clone());
        if let Some(gate) = gate {
            gate.wait();
        }
    }

    /// Right after the release transaction opened.
    pub(super) fn in_transaction() {
        if PANIC_IN_RELEASE.with(|p| p.get()) {
            panic!("injected panic inside the release transaction");
        }
    }
}
