//! `codetypera2a questions`: what the harness is waiting on, read straight from the hub's tables and never from a
//! terminal. Read-only: the database is opened without write access, and answering stays with the requester
//! (`oc answer`, or the orchestrator's `answer_question`), so this view can never decide anything.
use super::migrations::SCHEMA_VERSION;
use super::{executions, questions::broker};
use crate::launcher::sanitize;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::path::Path;

pub const USAGE: &str = "usage: codetypera2a questions [--all] [--task <id>] [--json]
  (no option)   open questions: who asked, on which task, who may decide, and the whole question
  --all         answered and closed questions too
  --task <id>   one task: its questions and every execution attempt (agent, state, why it ended)
  --json        the same as JSON";

const LIST_LIMIT: i64 = 100;

struct Options {
    all: bool,
    task: Option<String>,
    json: bool,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut opts = Options {
        all: false,
        task: None,
        json: false,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--all" => opts.all = true,
            "--json" => opts.json = true,
            "--task" => opts.task = Some(rest.next().ok_or("--task takes a task id")?.clone()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(opts)
}

fn open_read_only(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "the hub database cannot be opened read-only".to_string())?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|_| "the hub database cannot be read".to_string())?;
    match version == SCHEMA_VERSION {
        true => Ok(conn),
        false => Err(format!(
            "the hub database is schema v{version}, this build reads v{SCHEMA_VERSION} (any hub start migrates it)"
        )),
    }
}

/// What the view shows, as JSON: the questions, and for one task its attempts.
pub fn collect(conn: &Connection, all: bool, task: Option<&str>) -> Result<Value, String> {
    let mut filters = Vec::new();
    if let Some(id) = task {
        filters.push(("taskId", id));
    } else if !all {
        filters.push(("state", "open"));
    }
    let questions = broker::list(conn, &filters, LIST_LIMIT)?;
    let attempts = match task {
        Some(id) => executions::history(conn, id)?,
        None => Vec::new(),
    };
    Ok(json!({ "questions": questions, "executions": attempts }))
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The view as text. Everything an agent wrote goes through `sanitize`, so a question cannot draw escape
/// sequences on the operator's terminal or show a credential.
pub fn render(view: &Value) -> String {
    let mut out = String::new();
    let questions = view["questions"].as_array().cloned().unwrap_or_default();
    match questions.is_empty() {
        true => out.push_str("no questions\n"),
        false => out.push_str(&format!("QUESTIONS ({})\n", questions.len())),
    }
    for q in &questions {
        let text = |key: &str| q[key].as_str().unwrap_or_default().to_owned();
        out.push_str(&format!(
            "\n[{}] {} asked on task {}  state {}  decides: {}  via {}\n",
            q["id"],
            text("askedBy"),
            short(&text("taskId")),
            text("state"),
            text("authority"),
            text("mechanism"),
        ));
        for line in sanitize::clean(&text("question")).lines() {
            out.push_str(&format!("    {line}\n"));
        }
        for option in q["options"].as_array().into_iter().flatten() {
            let id = option["id"].as_str().unwrap_or_default();
            let mark = if q["recommendedOptionId"] == json!(id) {
                " (recommended)"
            } else {
                ""
            };
            out.push_str(&format!(
                "    - [{id}] {}{mark}\n",
                sanitize::line(option["label"].as_str().unwrap_or_default(), 200)
            ));
        }
        if let Some(answer) = q["answer"].as_str() {
            out.push_str(&format!("    answer: {}\n", sanitize::line(answer, 400)));
        }
    }
    let attempts = view["executions"].as_array().cloned().unwrap_or_default();
    if !attempts.is_empty() {
        out.push_str("\nEXECUTIONS\n");
    }
    for e in &attempts {
        let text = |key: &str| e[key].as_str().unwrap_or("-").to_owned();
        out.push_str(&format!(
            "  attempt {}  {:<20} {:<18} opened as {:<9} failure: {}\n",
            e["attempt"],
            text("agent"),
            text("state"),
            text("reason"),
            text("failureCode"),
        ));
    }
    out
}

/// `codetypera2a metrics [--hours N] [--json]`: what the harness recorded over the last N hours (default 24).
pub fn run_metrics(args: &[String]) -> i32 {
    let mut hours: i64 = 24;
    let mut as_json = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => as_json = true,
            "--hours" => match rest
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .filter(|n| (1..=24 * 365).contains(n))
            {
                Some(n) => hours = n,
                None => {
                    eprintln!("metrics: --hours takes a number from 1 to 8760");
                    return 2;
                }
            },
            other => {
                eprintln!(
                    "metrics: unknown option {other}\nusage: codetypera2a metrics [--hours N] [--json]"
                );
                return 2;
            }
        }
    }
    let db = crate::paths::db_path();
    if !db.is_file() {
        println!("metrics: no hub database yet");
        return 0;
    }
    let since = crate::hub::db::iso_ago_ms(hours * 3_600_000);
    let collected =
        open_read_only(&db).and_then(|conn| Ok(crate::store::metrics::collect(&conn, &since)?));
    match collected {
        Ok(metrics) if as_json => println!("{metrics}"),
        Ok(metrics) => print!("{}", render_metrics(&metrics, hours)),
        Err(err) => {
            eprintln!("metrics: {err}");
            return 1;
        }
    }
    0
}

/// The metrics as indented text: sections, then `name: value` lines; an object is one line of `key value` pairs.
pub fn render_metrics(metrics: &Value, hours: i64) -> String {
    let mut out = format!("METRICS, last {hours} h\n");
    let line = |value: &Value| match value {
        Value::Null => "unavailable".to_string(),
        Value::Object(map) if map.is_empty() => "none".to_string(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    };
    for (section, body) in metrics.as_object().into_iter().flatten() {
        match body {
            Value::Object(fields) => {
                out.push_str(&format!("\n{}\n", section.to_uppercase()));
                for (name, value) in fields {
                    out.push_str(&format!(
                        "  {name}: {}\n",
                        sanitize::line(&line(value), 300)
                    ));
                }
            }
            Value::Array(rows) if section == "agents" => {
                out.push_str("\nAGENTS\n");
                for row in rows {
                    out.push_str(&format!("  {}\n", sanitize::line(&line(row), 300)));
                }
            }
            _ => {}
        }
    }
    out
}

pub fn run(args: &[String]) -> i32 {
    let opts = match parse(args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("questions: {err}\n{USAGE}");
            return 2;
        }
    };
    let db = crate::paths::db_path();
    if !db.is_file() {
        println!(
            "{}",
            if opts.json {
                "{\"questions\":[],\"executions\":[]}"
            } else {
                "questions: no hub database yet"
            }
        );
        return 0;
    }
    let view = open_read_only(&db).and_then(|conn| collect(&conn, opts.all, opts.task.as_deref()));
    match view {
        Ok(view) if opts.json => println!("{view}"),
        Ok(view) => print!("{}", render(&view)),
        Err(err) => {
            eprintln!("questions: {err}");
            return 1;
        }
    }
    0
}

#[cfg(test)]
#[path = "../../tests/unit/hub/operator_view_tests.rs"]
mod tests;
