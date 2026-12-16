//! Verification: a task with acceptance criteria is not done because its assignee says so. A completed result puts
//! it in `verifying`; it becomes `completed` only when every criterion was settled by somebody other than the
//! assignee, or by a check the harness ran itself. A failed criterion sends the task back for repair a bounded
//! number of times, then fails it.
use super::{VERIFYING, hub_note};
use crate::hub::db::{self, TaskRow};
use crate::store::{self, contracts, tasks};
use rusqlite::Connection;
use serde_json::{Value, json};

/// `A2A_MAX_REPAIRS`: how often a task whose result failed verification is sent back to its assignee (default 2).
pub const MAX_REPAIRS_VAR: &str = "A2A_MAX_REPAIRS";
const DEFAULT_MAX_REPAIRS: i64 = 2;
const REPAIR_CEILING: i64 = 10;

fn max_repairs() -> i64 {
    std::env::var(MAX_REPAIRS_VAR)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n >= 0)
        .unwrap_or(DEFAULT_MAX_REPAIRS)
        .min(REPAIR_CEILING)
}

/// The state a task goes to when its assignee reports `wanted`: a task with a contract that would complete is
/// verified first.
pub fn state_after_report(
    conn: &Connection,
    task_id: &str,
    wanted: &'static str,
) -> Result<&'static str, String> {
    match wanted == "completed" && contracts::has_contract(conn, task_id)? {
        true => Ok(VERIFYING),
        false => Ok(wanted),
    }
}

/// The criteria of a task as given at creation: a list of texts, or of `{text, kind, check}`.
pub fn parse_criteria(
    value: Option<&Value>,
) -> Result<Vec<(String, String, Option<String>)>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or("acceptanceCriteria must be a list")?;
    if items.len() > 50 {
        return Err("acceptanceCriteria: at most 50".into());
    }
    items
        .iter()
        .map(|item| {
            let text = item
                .as_str()
                .or(item["text"].as_str())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or("acceptanceCriteria: every entry needs text")?;
            let kind = item["kind"].as_str().unwrap_or("acceptance");
            if !contracts::KINDS.contains(&kind) {
                return Err(format!(
                    "acceptanceCriteria: kind '{kind}' is not one of {}",
                    contracts::KINDS.join(", ")
                ));
            }
            let check = item["check"]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(String::from);
            Ok((kind.to_owned(), text.to_owned(), check))
        })
        .collect()
}

/// One verdict on one criterion.
pub struct Verdict<'a> {
    pub criterion_id: &'a str,
    pub status: &'a str,
    pub evidence: Option<&'a str>,
}

/// Record verdicts on a task that waits for verification and move it on if that settles it. `by` is who judged;
/// `how` is `review` for an agent's judgment and `command` for a check the harness ran.
pub fn verify(
    conn: &Connection,
    row: &TaskRow,
    verdicts: &[Verdict],
    by: &str,
    how: &str,
) -> Result<Value, String> {
    if row.state != VERIFYING {
        return Err(format!(
            "task {} is {}, not waiting for verification",
            row.id, row.state
        ));
    }
    if by == row.to_agent {
        return Err(format!(
            "'{by}' is the assignee of task {}: nobody verifies their own work",
            row.id
        ));
    }
    for verdict in verdicts {
        if !["passed", "failed", "waived"].contains(&verdict.status) {
            return Err(format!(
                "a verdict is passed, failed or waived, not '{}'",
                verdict.status
            ));
        }
        if verdict.status == "waived" && how != "review" {
            return Err("only a reviewer may waive a criterion".into());
        }
        if !contracts::settle(
            conn,
            &row.id,
            verdict.criterion_id,
            verdict.status,
            verdict.evidence,
            by,
            how,
        )? {
            return Err(format!(
                "task {} has no criterion {}",
                row.id, verdict.criterion_id
            ));
        }
    }
    store::events::record(
        conn,
        Some(&row.id),
        Some(&row.context_id),
        "task_verified",
        Some(by),
        Some(&json!({ "how": how, "verdicts": verdicts.len() }).to_string()),
    );
    conclude(conn, row)
}

/// Move a verifying task on when its criteria are settled: all passed or waived completes it; a failed one sends
/// it back for repair, or fails it once the repair budget is spent. Pending criteria leave it where it is.
pub fn conclude(conn: &Connection, row: &TaskRow) -> Result<Value, String> {
    let (pending, failed) = contracts::open_counts(conn, &row.id)?;
    let criteria = contracts::list(conn, &row.id)?;
    if failed == 0 && pending > 0 {
        return Ok(
            json!({ "id": row.id, "state": VERIFYING, "pending": pending, "criteria": criteria }),
        );
    }
    if failed == 0 {
        let note = hub_note(
            &row.id,
            "verified",
            "verified: every acceptance criterion passed or was waived. The task is complete.",
        );
        tasks::append(
            conn,
            row,
            &note,
            &tasks::Change {
                state: Some("completed"),
                ..Default::default()
            },
        )?;
        store::events::record(
            conn,
            Some(&row.id),
            Some(&row.context_id),
            "state_change",
            Some("hub"),
            Some("completed"),
        );
        return Ok(json!({ "id": row.id, "state": "completed", "criteria": criteria }));
    }
    let failures: Vec<String> = criteria
        .iter()
        .filter(|c| c["status"] == "failed")
        .map(|c| {
            format!(
                "- {} ({})",
                c["text"].as_str().unwrap_or_default(),
                c["evidence"].as_str().unwrap_or("no evidence given")
            )
        })
        .collect();
    let used = contracts::repairs(conn, &row.id)?;
    if used >= max_repairs() {
        let text = format!(
            "verification_failed: {} acceptance criteria failed and the repair budget ({used}) is spent:\n{}",
            failures.len(),
            failures.join("\n")
        );
        let note = hub_note(&row.id, "verification-failed", &text);
        tasks::append(
            conn,
            row,
            &note,
            &tasks::Change {
                state: Some("failed"),
                ..Default::default()
            },
        )?;
        if let Ok(execution) = store::executions::ensure_current(conn, &row.id) {
            store::executions::set_failure(
                conn,
                &execution.id,
                super::failure::VALIDATION_FAILED,
                "acceptance criteria failed",
            )?;
        }
        store::events::record(
            conn,
            Some(&row.id),
            Some(&row.context_id),
            "state_change",
            Some("hub"),
            Some("failed"),
        );
        return Ok(json!({ "id": row.id, "state": "failed", "criteria": criteria }));
    }
    // Repair: the same assignee, a new attempt, the failed criteria spelled out; everything is to be proved again.
    let attempt = contracts::count_repair(conn, &row.id)?;
    let text = format!(
        "repair_required: the result did not pass verification (repair {attempt} of {}). Fix these, then report again:\n{}",
        max_repairs(),
        failures.join("\n")
    );
    let note = hub_note(&row.id, "repair", &text);
    store::executions::open_next(conn, &row.id, &row.to_agent, "repair")?;
    let fresh = tasks::find(conn, &row.id)?;
    tasks::append(
        conn,
        &fresh,
        &note,
        &tasks::Change {
            state: Some("submitted"),
            reset_delivery_budget: true,
            ..Default::default()
        },
    )?;
    contracts::reset(conn, &row.id)?;
    store::events::record(
        conn,
        Some(&row.id),
        Some(&row.context_id),
        "repair_required",
        Some("hub"),
        Some(&attempt.to_string()),
    );
    Ok(json!({ "id": row.id, "state": "submitted", "repair": attempt, "failed": failures.len() }))
}

/// Runs one check command in a folder and answers `(passed, evidence)`.
pub type Check<'a> = &'a dyn Fn(&str, Option<&str>) -> (bool, String);

/// Run the pending check commands of tasks that wait for verification and record what they returned. `run` runs
/// one command in a folder and answers `(passed, evidence)`; the caller owns the timeout and the isolation.
pub fn run_checks(conn: &Connection, run: Check) -> Result<usize, String> {
    let mut ran = 0;
    for (task_id, criterion, command, directory) in contracts::pending_commands(conn)? {
        // outside any transaction: a command may take minutes
        let (passed, evidence) = run(&command, directory.as_deref());
        ran += 1;
        store::transaction(conn, || {
            let Some(row) = db::task_by_id(conn, &task_id)?.filter(|t| t.state == VERIFYING) else {
                return Ok(());
            };
            let verdict = Verdict {
                criterion_id: &criterion,
                status: if passed { "passed" } else { "failed" },
                evidence: Some(&evidence),
            };
            verify(conn, &row, &[verdict], "harness", "command").map(|_| ())
        })?;
    }
    Ok(ran)
}
