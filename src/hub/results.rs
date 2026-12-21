//! The typed task result (`report_task_result`): what an assignee says about the work, checked field by field so the
//! hub can act on it without reading prose. Pure: validation and rendering only, no database.
//!
//! Everything in a report is the agent's claim. Evidence is stored as reported and marked unverified; a blocker's
//! `recoverable` can only stop a recovery, and nothing in a report can grant a permission or change the task's scope.
use super::failure;
use crate::launcher::sanitize::clean;
use serde_json::{Map, Value, json};

pub const OUTCOMES: [&str; 5] = [
    "completed",
    "failed",
    "blocked",
    "input_required",
    "canceled",
];
const OPERATIONS: [&str; 4] = ["created", "modified", "deleted", "reviewed"];
/// A report is a summary, not a transcript: lists longer than this are refused, never cut.
const MAX_ITEMS: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub outcome: &'static str,
    /// The task state the outcome maps to.
    pub state: &'static str,
    pub summary: String,
    /// The code of the first blocker, when there is one.
    pub failure_code: Option<&'static str>,
    pub recoverable: bool,
    /// `none`, `occurred` or `unknown`.
    pub side_effects: &'static str,
    pub missing_capabilities: Vec<String>,
    /// The question to put to the requester when the outcome waits for a decision.
    pub question: Option<String>,
    /// The whole report as stored, with every text redacted.
    pub payload: Value,
}

type Args = Map<String, Value>;

fn text(item: &Value, key: &str) -> Option<String> {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(clean)
}

fn list<'a>(a: &'a Args, key: &str) -> Result<&'a [Value], String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) if items.len() <= MAX_ITEMS => Ok(items),
        Some(Value::Array(items)) => Err(format!(
            "'{key}' has {} entries (limit {MAX_ITEMS}): summarize, and put the detail in an artifact",
            items.len()
        )),
        Some(_) => Err(format!("'{key}' must be a list")),
    }
}

fn flag(item: &Value, key: &str) -> bool {
    item.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A path an agent names in a report is a reference, never opened by the hub; it still must not carry controls or
/// climb out of where it claims to be.
fn checked_path(path: &str) -> Result<(), String> {
    if path.chars().any(char::is_control) || path.split(['/', '\\']).any(|part| part == "..") {
        return Err(format!(
            "files: '{path}' is not an acceptable path (no '..', no control characters)"
        ));
    }
    Ok(())
}

fn files(a: &Args) -> Result<Vec<Value>, String> {
    list(a, "files")?
        .iter()
        .map(|f| {
            let path = text(f, "path").ok_or("files: every entry needs a 'path'")?;
            checked_path(&path)?;
            let operation = f
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or("modified");
            if !OPERATIONS.contains(&operation) {
                return Err(format!(
                    "files: operation '{operation}' is not one of {}",
                    OPERATIONS.join(", ")
                ));
            }
            Ok(json!({
                "path": path, "operation": operation,
                "lineStart": f.get("lineStart").and_then(Value::as_i64),
                "lineEnd": f.get("lineEnd").and_then(Value::as_i64),
            }))
        })
        .collect()
}

fn evidence(a: &Args) -> Result<Vec<Value>, String> {
    list(a, "evidence")?
        .iter()
        .map(|e| {
            let description =
                text(e, "description").ok_or("evidence: every entry needs a 'description'")?;
            Ok(json!({
                "type": text(e, "type").unwrap_or_else(|| "note".into()),
                "description": description,
                "passed": e.get("passed").and_then(Value::as_bool),
                "reference": text(e, "reference"),
                // the hub ran none of this itself
                "verified": false,
            }))
        })
        .collect()
}

fn blockers(a: &Args) -> Result<Vec<Value>, String> {
    list(a, "blockers")?
        .iter()
        .map(|b| {
            let given = b.get("code").and_then(Value::as_str).unwrap_or("");
            let code = failure::known(given).ok_or_else(|| {
                format!(
                    "blockers: code '{given}' is not known; use one of {}",
                    failure::TAXONOMY.map(|(code, _)| code).join(", ")
                )
            })?;
            let description =
                text(b, "description").ok_or("blockers: every entry needs a 'description'")?;
            let missing: Vec<String> = b
                .get("missingCapabilities")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(|c| c.trim().to_owned()))
                .filter(|c| !c.is_empty())
                .collect();
            Ok(json!({
                "code": code,
                "category": text(b, "category").unwrap_or_else(|| "unspecified".into()),
                "description": description,
                "recoverable": flag(b, "recoverable"),
                "requiresUserDecision": flag(b, "requiresUserDecision"),
                "missingCapabilities": missing,
            }))
        })
        .collect()
}

fn artifacts(a: &Args) -> Result<Vec<Value>, String> {
    list(a, "artifacts")?
        .iter()
        .map(|item| {
            let name = text(item, "name").ok_or("artifacts: every entry needs a 'name'")?;
            let uri = text(item, "uri");
            if let Some(uri) = uri.as_deref() {
                checked_path(uri)?;
            }
            Ok(json!({
                "id": text(item, "id"), "name": name,
                "description": text(item, "description"), "uri": uri,
            }))
        })
        .collect()
}

fn side_effects(a: &Args) -> (&'static str, Value) {
    let given = a.get("sideEffects").cloned().unwrap_or(Value::Null);
    let label = match given.get("occurred") {
        Some(Value::Bool(false)) => "none",
        Some(Value::Bool(true)) => "occurred",
        _ => "unknown",
    };
    let detail = json!({
        "occurred": label,
        "description": text(&given, "description"),
        "cleanupRequired": given.get("cleanupRequired").and_then(Value::as_bool),
    });
    (label, detail)
}

/// Check a report and bring it to its stored form. Every refusal names the field and what to send instead.
pub fn validate(a: &Args) -> Result<Report, String> {
    let given = a.get("outcome").and_then(Value::as_str).unwrap_or("");
    let outcome = *OUTCOMES
        .iter()
        .find(|o| **o == given)
        .ok_or_else(|| format!("'outcome' must be one of {}", OUTCOMES.join(", ")))?;
    let summary = a
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean)
        .ok_or("'summary' is required: say what was done or why it could not be")?;
    let (files, evidence, blockers, artifacts) =
        (files(a)?, evidence(a)?, blockers(a)?, artifacts(a)?);
    let question = a
        .get("question")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(clean);
    let needs_decision = blockers.iter().any(|b| b["requiresUserDecision"] == true);
    match outcome {
        "completed" if !blockers.is_empty() => {
            return Err(
                "a completed result has no blockers: report 'blocked' or 'failed', or drop them"
                    .into(),
            );
        }
        "failed" | "blocked" if blockers.is_empty() => {
            return Err(format!(
                "a {outcome} result needs at least one blocker with a 'code' (the hub decides the recovery from it)"
            ));
        }
        "input_required" if question.is_none() && !needs_decision => {
            return Err("an input_required result needs a 'question' (or a blocker with requiresUserDecision)".into());
        }
        _ => {}
    }
    let (side_label, side_detail) = side_effects(a);
    let first = blockers.first();
    let failure_code = first
        .and_then(|b| b["code"].as_str())
        .and_then(failure::known);
    let missing_capabilities = blockers
        .iter()
        .flat_map(|b| {
            b["missingCapabilities"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|c| c.as_str().map(String::from))
        .collect();
    let waits = outcome == "input_required" || (outcome == "blocked" && needs_decision);
    let state = match outcome {
        "completed" => "completed",
        "canceled" => "canceled",
        _ if waits => "input-required",
        _ => "failed",
    };
    let question = waits.then(|| {
        question.unwrap_or_else(|| {
            blockers
                .iter()
                .filter_map(|b| b["description"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
    });
    let payload = json!({
        "outcome": outcome, "summary": summary, "files": files, "evidence": evidence,
        "blockers": blockers, "artifacts": artifacts, "sideEffects": side_detail,
    });
    Ok(Report {
        outcome,
        state,
        summary,
        failure_code,
        recoverable: first.is_some_and(|b| b["recoverable"] == true),
        side_effects: side_label,
        missing_capabilities,
        question,
        payload,
    })
}

/// The report as the text older readers expect in a status message (STATUS, SUMMARY, FILES, EVIDENCE, BLOCKERS).
pub fn render(report: &Report) -> String {
    let payload = &report.payload;
    let mut out = format!("STATUS: {}\nSUMMARY: {}", report.outcome, report.summary);
    let mut section = |title: &str, key: &str, line: &dyn Fn(&Value) -> String| {
        let items = payload[key].as_array().cloned().unwrap_or_default();
        if !items.is_empty() {
            out.push_str(&format!("\n{title}:"));
            for item in &items {
                out.push_str(&format!("\n- {}", line(item)));
            }
        }
    };
    section("FILES", "files", &|f| {
        let lines = match (f["lineStart"].as_i64(), f["lineEnd"].as_i64()) {
            (Some(start), Some(end)) => format!(":{start}-{end}"),
            (Some(start), None) => format!(":{start}"),
            _ => String::new(),
        };
        format!(
            "{}{lines} ({})",
            f["path"].as_str().unwrap_or(""),
            f["operation"].as_str().unwrap_or("")
        )
    });
    section(
        "EVIDENCE (reported by the agent, not verified by the hub)",
        "evidence",
        &|e| {
            let verdict = match e["passed"].as_bool() {
                Some(true) => " [passed]",
                Some(false) => " [failed]",
                None => "",
            };
            format!(
                "{}: {}{verdict}",
                e["type"].as_str().unwrap_or(""),
                e["description"].as_str().unwrap_or("")
            )
        },
    );
    section("BLOCKERS", "blockers", &|b| {
        format!(
            "{}: {}",
            b["code"].as_str().unwrap_or(""),
            b["description"].as_str().unwrap_or("")
        )
    });
    section("ARTIFACTS", "artifacts", &|item| {
        item["name"].as_str().unwrap_or("").to_owned()
    });
    if report.side_effects != "none" {
        out.push_str(&format!("\nSIDE EFFECTS: {}", report.side_effects));
    }
    out
}

#[cfg(test)]
#[path = "../../tests/unit/hub/results_tests.rs"]
mod tests;
