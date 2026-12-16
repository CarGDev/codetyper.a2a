//! `get_task` views: one purpose per read, so an agent gets what it needs without the whole history, and nothing
//! that matters operationally (the brief, a requirement, a blocker, a question) is ever cut. Each view is a query
//! of the domain layer; this file only picks one and pages lists.
use super::*;
use crate::domain::queries;
use crate::store::{artifacts, messages, notifications};

pub(super) const VIEWS: [&str; 13] = [
    "summary",
    "execution",
    "requirements",
    "result",
    "questions",
    "history",
    "message",
    "artifacts",
    "dependencies",
    "criteria",
    "tree",
    "trace",
    "full",
];
const DEFAULT_PAGE: usize = 10;
const MAX_PAGE: usize = 50;

fn page_of(items: &[Value], a: &Args) -> Result<Value, String> {
    let start = match s(a, "cursor") {
        None => 0,
        Some(cursor) => cursor
            .parse::<usize>()
            .map_err(|_| "'cursor' is not one this view returned")?,
    };
    let size = num(a, "limit")
        .map_or(DEFAULT_PAGE, |n| n as usize)
        .clamp(1, MAX_PAGE);
    let end = (start + size).min(items.len());
    Ok(json!({
        "items": items.get(start..end).unwrap_or_default(), "total": items.len(), "from": start,
        "nextCursor": (end < items.len()).then(|| end.to_string()),
    }))
}

impl Hub {
    /// One view of a task. `agent` is who the reader says it is: it sets the role the actions are worked out for,
    /// and a requester reading its own task has thereby received the notification.
    pub(super) fn task_view(&self, row: &TaskRow, view: &str, a: &Args) -> Result<Value, String> {
        let conn = &self.conn;
        let caller = s(a, "agent");
        if caller == Some(row.from_agent.as_str()) && !truthy_bool(a, "peek") {
            notifications::acknowledge(conn, &row.id, notifications::Seen::Read, None)?;
        }
        match view {
            "summary" => queries::summary(conn, row, caller),
            "execution" => queries::execution_history(conn, row),
            "requirements" => {
                let mut view = queries::requirements_of(conn, row)?;
                view["id"] = json!(row.id);
                view["capabilityCheck"] = queries::capability_check(conn, row)?;
                Ok(view)
            }
            "result" => Ok(json!({
                "id": row.id, "state": row.state, "report": queries::latest_report(conn, &row.id)?,
                "statusMessage": row.status_message.as_deref().map(parse),
            })),
            "questions" => Ok(
                json!({ "id": row.id, "questions": questions::broker::list(conn, &[("taskId", row.id.as_str())], 100)? }),
            ),
            "history" => {
                // read from the normalized rows: real paging, and every message comes back whole
                let start = match s(a, "cursor") {
                    None => 0,
                    Some(cursor) => cursor
                        .parse::<i64>()
                        .map_err(|_| "'cursor' is not one this view returned")?,
                };
                let size = num(a, "limit")
                    .map_or(DEFAULT_PAGE, |n| n as usize)
                    .clamp(1, MAX_PAGE) as i64;
                let total = messages::count(conn, &row.id)?;
                let items = messages::page(conn, &row.id, start, size)?;
                let next = items
                    .last()
                    .and_then(|m| m["sequence"].as_i64())
                    .map(|last| last + 1)
                    .filter(|next| *next < total);
                Ok(
                    json!({ "id": row.id, "items": items, "total": total, "from": start, "nextCursor": next.map(|n| n.to_string()) }),
                )
            }
            "message" => {
                let wanted = need(a, "messageId")?;
                messages::get(conn, &row.id, wanted)?
                    .ok_or_else(|| format!("task {} has no message {wanted}", row.id))
            }
            "artifacts" => {
                // the versioned view: each artifact once, with how many versions it has; get_artifact reads one
                let mut page = page_of(&artifacts::list(conn, &row.id)?, a)?;
                page["id"] = json!(row.id);
                page["read"] =
                    json!("get_artifact {taskId, name, version?} returns a version whole");
                Ok(page)
            }
            "dependencies" => queries::dependencies(conn, row),
            "criteria" => Ok(
                json!({ "id": row.id, "state": row.state, "criteria": crate::store::contracts::list(conn, &row.id)? }),
            ),
            "tree" => queries::context_tree(conn, &row.context_id),
            "trace" => queries::workflow_trace(conn, &row.id),
            other => Err(format!(
                "unknown view '{other}'; use one of {}",
                VIEWS.join(", ")
            )),
        }
    }
}
