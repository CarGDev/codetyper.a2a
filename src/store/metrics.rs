//! Operational metrics, computed from what the harness recorded: no counters are kept anywhere else, so a number
//! here can always be traced to rows. A figure a backend never reported is `null`, not zero.
use super::StoreError;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

/// `{label: count}` for a two-column query.
fn counts(conn: &Connection, sql: &str, since: &str) -> Result<Value, StoreError> {
    let mut st = conn.prepare(sql)?;
    let rows: Vec<(Option<String>, i64)> = st
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let map: Map<String, Value> = rows
        .into_iter()
        .map(|(label, n)| (label.unwrap_or_else(|| "unknown".into()), json!(n)))
        .collect();
    Ok(Value::Object(map))
}

fn number(conn: &Connection, sql: &str, since: &str) -> Result<Value, StoreError> {
    Ok(conn
        .query_row(sql, [since], |r| r.get::<_, Option<f64>>(0))?
        .map_or(Value::Null, |n| json!((n * 10.0).round() / 10.0)))
}

const SECONDS: &str = "(julianday({later}) - julianday({earlier})) * 86400.0";

fn seconds(later: &str, earlier: &str) -> String {
    SECONDS
        .replace("{later}", later)
        .replace("{earlier}", earlier)
}

/// Everything recorded since `since` (an ISO-8601 time), grouped by what an operator asks about.
pub fn collect(conn: &Connection, since: &str) -> Result<Value, StoreError> {
    let delivery = seconds("n.delivered_at", "n.created_at");
    let acknowledgment = seconds("n.acknowledged_at", "n.delivered_at");
    let answer = seconds("q.answered_at", "q.asked_at");
    let duration = seconds("e.completed_at", "e.started_at");
    let usage: (i64, Option<i64>, Option<i64>, Option<i64>, Option<i64>, i64) = conn.query_row(
        "SELECT COUNT(*), SUM(tokens_in), SUM(tokens_out), SUM(estimated_cost_microusd), SUM(actual_cost_microusd),
                COALESCE(SUM(estimated_cost_microusd IS NULL AND actual_cost_microusd IS NULL), 0)
         FROM model_usage WHERE created_at >= ?",
        [since],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    Ok(json!({
        "since": since,
        "tasks": { "byState": counts(conn, "SELECT state, COUNT(*) FROM tasks WHERE updated_at >= ? GROUP BY state", since)? },
        "executions": {
            "byState": counts(conn, "SELECT state, COUNT(*) FROM task_executions WHERE created_at >= ? GROUP BY state", since)?,
            "openedAs": counts(conn, "SELECT reason, COUNT(*) FROM task_executions WHERE created_at >= ? GROUP BY reason", since)?,
            "failuresByCode": counts(conn, "SELECT failure_code, COUNT(*) FROM task_executions WHERE created_at >= ? AND failure_code IS NOT NULL GROUP BY failure_code", since)?,
            "averageRunSeconds": number(conn, &format!("SELECT AVG({duration}) FROM task_executions e WHERE e.created_at >= ? AND e.started_at IS NOT NULL AND e.completed_at IS NOT NULL"), since)?,
        },
        "recovery": {
            "decisions": counts(conn, "SELECT CASE WHEN json_valid(detail) THEN json_extract(detail, '$.action') END, COUNT(*) FROM events WHERE kind = 'recovery_decision' AND ts >= ? GROUP BY 1", since)?,
            "silentTurns": counts(conn, "SELECT kind, COUNT(*) FROM events WHERE kind IN ('lease_retry','lease_failed','turn_inspected','question_detected') AND ts >= ? GROUP BY kind", since)?,
        },
        "notifications": {
            "byStatus": counts(conn, "SELECT status, COUNT(*) FROM nudges WHERE created_at >= ? AND kind = 'requester' GROUP BY status", since)?,
            "deliveredNotAcknowledged": number(conn, "SELECT COUNT(*) FROM nudges WHERE created_at >= ? AND kind = 'requester' AND status = 'delivered' AND acknowledged_at IS NULL", since)?,
            "reminders": number(conn, "SELECT COALESCE(SUM(reminders), 0) FROM nudges WHERE created_at >= ?", since)?,
            "averageDeliverySeconds": number(conn, &format!("SELECT AVG({delivery}) FROM nudges n WHERE n.created_at >= ? AND n.delivered_at IS NOT NULL AND n.kind = 'requester'"), since)?,
            "averageAcknowledgmentSeconds": number(conn, &format!("SELECT AVG({acknowledgment}) FROM nudges n WHERE n.created_at >= ? AND n.acknowledged_at IS NOT NULL AND n.delivered_at IS NOT NULL"), since)?,
        },
        "questions": {
            "byState": counts(conn, "SELECT state, COUNT(*) FROM task_questions WHERE asked_at >= ? GROUP BY state", since)?,
            "byMechanism": counts(conn, "SELECT mechanism, COUNT(*) FROM task_questions WHERE asked_at >= ? GROUP BY mechanism", since)?,
            "closedAs": counts(conn, "SELECT resolution, COUNT(*) FROM task_questions WHERE asked_at >= ? AND resolution IS NOT NULL GROUP BY resolution", since)?,
            "escalated": number(conn, "SELECT COUNT(*) FROM task_questions WHERE asked_at >= ? AND escalated_at IS NOT NULL", since)?,
            "averageAnswerSeconds": number(conn, &format!("SELECT AVG({answer}) FROM task_questions q WHERE q.asked_at >= ? AND q.answer IS NOT NULL AND q.answered_at IS NOT NULL"), since)?,
        },
        "verification": {
            "criteriaByStatus": counts(conn, "SELECT status, COUNT(*) FROM task_criteria WHERE created_at >= ? GROUP BY status", since)?,
            "settledBy": counts(conn, "SELECT verified_how, COUNT(*) FROM task_criteria WHERE created_at >= ? AND verified_how IS NOT NULL GROUP BY verified_how", since)?,
            "repairs": number(conn, "SELECT COALESCE(SUM(repairs), 0) FROM tasks WHERE updated_at >= ?", since)?,
        },
        "toolCalls": {
            "byTool": counts(conn, "SELECT tool_name, COUNT(*) FROM tool_executions WHERE started_at >= ? GROUP BY tool_name", since)?,
            "failedByTool": counts(conn, "SELECT tool_name, COUNT(*) FROM tool_executions WHERE started_at >= ? AND state = 'failed' GROUP BY tool_name", since)?,
        },
        "usage": {
            "rows": usage.0, "tokensIn": usage.1, "tokensOut": usage.2,
            "estimatedCostMicroUsd": usage.3, "actualCostMicroUsd": usage.4, "rowsWithoutAnyCost": usage.5,
            "note": "estimated and billed costs are kept apart; a backend that reports no cost leaves both null",
        },
        "agents": agents(conn, since)?,
    }))
}

/// Per agent: how its attempts ended. Only like is compared with like by whoever reads this: the tasks behind two
/// agents' numbers are not the same tasks.
fn agents(conn: &Connection, since: &str) -> Result<Value, StoreError> {
    let duration = seconds("e.completed_at", "e.started_at");
    let mut st = conn.prepare(&format!(
        "SELECT e.agent, COUNT(*), COALESCE(SUM(e.state = 'completed'), 0), COALESCE(SUM(e.state = 'failed'), 0),
                COALESCE(SUM(e.state = 'completed' AND e.attempt = 1), 0), COALESCE(SUM(e.attempt = 1), 0),
                AVG(CASE WHEN e.started_at IS NOT NULL AND e.completed_at IS NOT NULL THEN {duration} END),
                (SELECT COUNT(*) FROM task_questions q WHERE q.asked_by = e.agent AND q.asked_at >= ?1),
                (SELECT COUNT(*) FROM task_criteria c JOIN tasks t ON t.id = c.task_id WHERE t.to_agent = e.agent AND c.status = 'passed' AND c.created_at >= ?1)
         FROM task_executions e WHERE e.created_at >= ?1 GROUP BY e.agent ORDER BY COUNT(*) DESC LIMIT 100"
    ))?;
    let rows: Vec<Value> = st
        .query_map(params![since], |r| {
            let (first_done, firsts): (i64, i64) = (r.get(4)?, r.get(5)?);
            Ok(json!({
                "agent": r.get::<_, String>(0)?, "attempts": r.get::<_, i64>(1)?, "completed": r.get::<_, i64>(2)?,
                "failed": r.get::<_, i64>(3)?,
                "firstAttemptSuccessRate": (firsts > 0).then(|| ((first_done as f64 / firsts as f64) * 100.0).round() / 100.0),
                "averageRunSeconds": r.get::<_, Option<f64>>(6)?.map(|s| (s * 10.0).round() / 10.0),
                "questionsAsked": r.get::<_, i64>(7)?, "criteriaPassed": r.get::<_, i64>(8)?,
            }))
        })?
        .collect::<Result<_, _>>()?;
    Ok(json!(rows))
}
