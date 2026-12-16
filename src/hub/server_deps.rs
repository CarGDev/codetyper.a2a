//! The hub side of `blockedBy`: reading the request, checking it in the transaction that creates the task, recording
//! the edges, and describing them read-only. The pure rules (shape, caps, cycles, depth) are `deps::validate`; this
//! file adds what needs the database: the tasks must exist and be visible to the caller.
//!
//! A task is *blocked* while it has dependency rows and no `released_at`; a task without dependencies is never blocked,
//! whatever its `released_at`. The release unit (not wired yet) is the only thing that will set `released_at` later.
use super::deps;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// The one definition of "this task has dependency rows"; every query below is built from it.
macro_rules! has_deps {
    () => {
        "EXISTS (SELECT 1 FROM task_deps d WHERE d.task_id = tasks.id)"
    };
}

/// SQL for "this task waits for its dependencies", for a query over `tasks`.
pub(crate) const BLOCKED_SQL: &str = concat!("(tasks.released_at IS NULL AND ", has_deps!(), ")");

/// A waiting task nobody claimed whose required dependencies are all completed and whose optional ones have all
/// ended, one way or the other (and none is the task itself): ready to release.
pub(crate) const READY_SQL: &str = concat!(
    "state = 'submitted' AND released_at IS NULL AND claimed_by IS NULL AND ",
    has_deps!(),
    " AND NOT EXISTS (SELECT 1 FROM task_deps d WHERE d.task_id = tasks.id AND d.depends_on = d.task_id)
     AND NOT EXISTS (SELECT 1 FROM task_deps d JOIN tasks p ON p.id = d.depends_on
                     WHERE d.task_id = tasks.id AND (
                       (d.dependency_type != 'optional' AND p.state != 'completed')
                       OR (d.dependency_type = 'optional'
                           AND p.state NOT IN ('completed','failed','canceled','rejected'))))"
);

/// An unreleased, unclaimed task whose dependency rows are all gone (every dependency was deleted): `BLOCKED_SQL` no
/// longer holds for it, so the release stage releases it explicitly instead of letting it slip through unrecorded.
pub(crate) const ORPHANED_SQL: &str = concat!(
    "state = 'submitted' AND released_at IS NULL AND claimed_by IS NULL AND NOT ",
    has_deps!()
);

/// An unreleased task that lists itself as a dependency (only possible through a corrupted row): it could never run.
pub(crate) const SELF_DEPENDENT_SQL: &str = "state = 'submitted' AND released_at IS NULL AND claimed_by IS NULL AND EXISTS (SELECT 1 FROM task_deps d
     WHERE d.task_id = tasks.id AND d.depends_on = d.task_id)";

/// One text for a dependency that does not exist and for one the caller may not see, so a task id elsewhere is never
/// confirmed.
const UNAVAILABLE: &str = "blockedBy: a dependency does not exist or is not visible to you";

/// States a dependency can never leave successfully; creating a task that waits for one is refused.
const DEAD_STATES: [&str; 3] = ["failed", "canceled", "rejected"];

/// What a new task's dependencies mean for its release.
pub(super) struct Plan {
    pub ids: Vec<String>,
    /// The ones the task only waits for: it runs when they have ended, even if they failed.
    pub optional: Vec<String>,
    /// At least one dependency is not completed yet: the task is created unreleased.
    pub waiting: bool,
}

/// The ids named in the request: top-level `blockedBy` when it is present and not null (even an empty list is an
/// answer), else `data.blockedBy`. Anything but a list of strings is refused (never coerced).
pub(super) fn requested(args: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    let raw = args.get("blockedBy").filter(|v| !v.is_null()).or_else(|| {
        args.get("data")
            .and_then(|d| d.get("blockedBy"))
            .filter(|v| !v.is_null())
    });
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let list = raw
        .as_array()
        .ok_or("blockedBy must be a list of task ids")?;
    list.iter()
        .map(|v| v.as_str().map(String::from))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| "blockedBy must be a list of task ids".to_string())
}

/// A reply to an existing task cannot add dependencies: refuse instead of silently ignoring the field.
pub(super) fn refuse_on_reply(args: &serde_json::Map<String, Value>) -> Result<(), String> {
    match requested(args)?.is_empty() {
        true => Ok(()),
        false => Err("blockedBy can only be set when a task is created, not on a reply".into()),
    }
}

/// Shown for any database failure; the detail goes to stderr, never to the caller.
const INTERNAL: &str = "blockedBy: internal error; the task was not created";

fn internal(detail: String) -> String {
    eprintln!("a2a hub: blockedBy: {detail}");
    INTERNAL.to_string()
}

fn edges_of(conn: &Connection, task: &str) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare("SELECT depends_on FROM task_deps WHERE task_id = ?")
        .map_err(|e| e.to_string())?;
    st.query_map([task], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

/// Check the request against the rules and the database. Runs inside the creating transaction, so the dependencies
/// cannot change between this check and the insert. Order matters: the cheap shape checks, then existence and
/// visibility of EVERY listed id (one identical error for both), and only then the walk over the stored graph, which
/// treats every task the caller may not see as a leaf, so the shape of a hidden graph is never reported, not even
/// through a visible dependency. A database error is never mistaken for "not visible" and never lets a check pass.
pub(super) fn plan(
    conn: &Connection,
    new_id: &str,
    from: &str,
    context: &str,
    mut ids: Vec<String>,
    optional: Vec<String>,
    in_scope: &dyn Fn(&str) -> bool,
) -> Result<Plan, String> {
    let extra: Vec<String> = optional
        .iter()
        .filter(|id| !ids.contains(id))
        .cloned()
        .collect();
    ids.extend(extra);
    deps::check_shape(new_id, &ids).map_err(|err| format!("blockedBy: {err}"))?;
    let mut waiting = false;
    for id in &ids {
        let Some((owner, task_context, state)) = lookup(conn, id).map_err(internal)? else {
            return Err(UNAVAILABLE.into());
        };
        if (owner != from && task_context != context) || !in_scope(id) {
            return Err(UNAVAILABLE.into());
        }
        let is_optional = optional.contains(id);
        if DEAD_STATES.contains(&state.as_str()) && !is_optional {
            return Err(format!(
                "blockedBy: dependency {id} is {state}; it can never complete"
            ));
        }
        waiting |= match is_optional {
            true => !DEAD_STATES.contains(&state.as_str()) && state != "completed",
            false => state != "completed",
        };
    }
    let failure = std::cell::RefCell::new(None);
    let seen = std::cell::RefCell::new(std::collections::HashMap::<String, bool>::new());
    // A task the caller may not see is a leaf: its edges are never followed, so the walk cannot report the depth, size
    // or cycles of a graph the caller has no right to look at, even through a visible dependency.
    let visible = |id: &str| -> Result<bool, String> {
        if let Some(known) = seen.borrow().get(id) {
            return Ok(*known);
        }
        let ok = lookup(conn, id)?
            .is_some_and(|(owner, task_context, _)| owner == from || task_context == context)
            && in_scope(id);
        seen.borrow_mut().insert(id.to_string(), ok);
        Ok(ok)
    };
    let walked = deps::validate(new_id, &ids, |id| {
        visible(id)
            .and_then(|ok| {
                if ok {
                    edges_of(conn, id)
                } else {
                    Ok(Vec::new())
                }
            })
            .unwrap_or_else(|err| {
                *failure.borrow_mut() = Some(err);
                Vec::new()
            })
    });
    if let Some(err) = failure.into_inner() {
        return Err(internal(err));
    }
    walked.map_err(|err| format!("blockedBy: {err}"))?;
    Ok(Plan {
        ids,
        optional,
        waiting,
    })
}

pub(super) fn insert(conn: &Connection, task: &str, plan: &Plan, ts: &str) -> Result<(), String> {
    for dep in &plan.ids {
        let kind = if plan.optional.contains(dep) {
            "optional"
        } else {
            "required"
        };
        conn.execute(
            "INSERT INTO task_deps (task_id, depends_on, created_at, dependency_type) VALUES (?, ?, ?, ?)",
            params![task, dep, ts, kind],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// True while the task waits for dependencies (see the module comment). Fails closed: a database error counts as
/// blocked, so a guard built on this never lets a task through because a read failed.
pub(crate) fn is_blocked(conn: &Connection, id: &str) -> bool {
    match conn.query_row(
        &format!(
            "SELECT 1 FROM tasks WHERE id = ? AND state NOT IN ('completed','failed','canceled','rejected') AND {BLOCKED_SQL}"
        ),
        [id],
        |_| Ok(()),
    ) {
        Ok(()) => true,
        Err(rusqlite::Error::QueryReturnedNoRows) => false,
        Err(_) => true,
    }
}

/// Adds `blockedBy` and `dependencyState` (`waiting` | `ready` | `none`) to a task's JSON. Read-only, one indexed query,
/// at most `MAX_DEPS` rows (the creation cap), and no caller scoping: like every read in the hub it shows what is
/// stored (see the trust note in `a2a/PROTOCOL.md`).
pub(super) fn annotate(conn: &Connection, task: &mut Value) {
    let Some(id) = task["id"].as_str().map(String::from) else {
        return;
    };
    let rows: Vec<(String, bool)> = conn
        .prepare(
            "SELECT d.depends_on, COALESCE(t.state, '') = 'completed' FROM task_deps d
             LEFT JOIN tasks t ON t.id = d.depends_on WHERE d.task_id = ? ORDER BY d.depends_on LIMIT ?",
        )
        .and_then(|mut st| {
            st.query_map(params![id, deps::MAX_DEPS as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap_or_default();
    let state = match (rows.is_empty(), rows.iter().all(|(_, done)| *done)) {
        (true, _) => "none",
        (false, true) => "ready",
        (false, false) => "waiting",
    };
    task["blockedBy"] = json!(rows.into_iter().map(|(dep, _)| dep).collect::<Vec<_>>());
    task["dependencyState"] = json!(state);
}

/// (owner, context, state) of a task; `Ok(None)` only when it does not exist, a database error is an error.
pub(crate) fn lookup(
    conn: &Connection,
    id: &str,
) -> Result<Option<(String, String, String)>, String> {
    match conn.query_row(
        "SELECT from_agent, context_id, state FROM tasks WHERE id = ?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ) {
        Ok(found) => Ok(Some(found)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

/// The ids named under `optionalBlockedBy`: dependencies the task waits for but does not need to succeed.
pub(super) fn requested_optional(
    args: &serde_json::Map<String, Value>,
) -> Result<Vec<String>, String> {
    let Some(raw) = args.get("optionalBlockedBy").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    raw.as_array()
        .and_then(|list| {
            list.iter()
                .map(|v| v.as_str().map(String::from))
                .collect::<Option<Vec<String>>>()
        })
        .ok_or_else(|| "optionalBlockedBy must be a list of task ids".to_string())
}
