//! Reading a headless Claude turn's stream-json output and following it in a window: the `result` event, one readable
//! line per event, and `oc follow`. Pure helpers plus one file-following loop; no backend state.
use super::dispatcher::first_line;
use crate::sys;
use serde_json::Value;
use std::path::Path;

/// What a headless turn printed (`--output-format stream-json`, one event per line).
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub is_error: bool,
    pub text: String,
    pub session_id: Option<String>,
}

fn outcome_of(v: &Value) -> Option<Outcome> {
    (v["type"] == "result").then(|| Outcome {
        is_error: v["is_error"].as_bool().unwrap_or(false),
        text: v["result"].as_str().unwrap_or("").to_string(),
        session_id: v["session_id"].as_str().map(String::from),
    })
}

/// The `result` message of a turn: the whole output as one object or an event list, else the last
/// line that is one (a CLI may print notices around it).
pub fn parse_result(stdout: &str) -> Option<Outcome> {
    let whole = serde_json::from_str::<Value>(stdout.trim()).ok();
    let events = whole
        .as_ref()
        .and_then(Value::as_array)
        .map(|a| a.iter().rev().find_map(outcome_of));
    events
        .flatten()
        .or_else(|| whole.as_ref().and_then(outcome_of))
        .or_else(|| {
            stdout
                .lines()
                .rev()
                .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
                .find_map(|v| outcome_of(&v))
        })
}

/// What the agent's tmux window runs. Through the `oc` symlink the subcommand word is dropped (see
/// `ensure_status_window`).
pub fn follow_command(exe: &Path, log: &Path) -> String {
    let word = if exe.file_name().is_some_and(|n| n == "oc") {
        "follow"
    } else {
        "oc follow"
    };
    format!(
        "A2A_STATUS_WINDOW=1 A2A_NO_DISPATCHER=1 {} {word} {}",
        sys::sh(&exe.display().to_string()),
        sys::sh(&log.display().to_string())
    )
}

/// One stream-json event as readable lines; events that carry nothing to read give none.
pub fn render_event(line: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let blocks = v["message"]["content"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let block = |b: &Value| match b["type"].as_str() {
        Some("text") => b["text"]
            .as_str()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty()),
        Some("tool_use") => Some(format!(
            "> {} {}",
            b["name"].as_str().unwrap_or("tool"),
            first_line(&b["input"].to_string())
                .chars()
                .take(100)
                .collect::<String>()
        )),
        _ => None,
    };
    match v["type"].as_str() {
        Some("assistant") => blocks.iter().filter_map(block).collect(),
        Some("result") => vec![format!(
            "-- turn {} --",
            if v["is_error"].as_bool().unwrap_or(false) {
                "failed"
            } else {
                "done"
            }
        )],
        Some("system") if v["subtype"] == "init" => vec![format!(
            "-- turn started ({}) --",
            v["model"].as_str().unwrap_or("claude")
        )],
        _ => Vec::new(),
    }
}

/// `oc follow <log>`: print the turn's events as they arrive, across turns (a new turn truncates the
/// file), until the window is closed.
pub fn follow(log_file: &Path) -> i32 {
    use std::io::{Read, Seek, SeekFrom, Write};
    println!("following {}", log_file.display());
    let (mut pos, mut pending) = (0_u64, String::new());
    loop {
        if let Ok(mut f) = std::fs::File::open(log_file) {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len < pos {
                (pos, pending) = (0, String::new());
            }
            let _ = f.seek(SeekFrom::Start(pos));
            let mut chunk = Vec::new();
            let _ = f.read_to_end(&mut chunk);
            pos += chunk.len() as u64;
            pending.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(i) = pending.find('\n') {
                let line: String = pending.drain(..=i).collect();
                render_event(&line).iter().for_each(|l| println!("{l}"));
            }
            let _ = std::io::stdout().flush();
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

/// The text a finished turn ended with, read from its log, when the log was written after `since_ms` and the turn
/// did not end in an error. The log is the turn's own stream-json output, so this survives a dispatcher restart.
pub fn reply_in_log(log: &Path, since_ms: i64) -> Option<String> {
    let written = std::fs::metadata(log).ok()?.modified().ok()?;
    let written_ms = written
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    if written_ms <= since_ms {
        return None;
    }
    let stdout = std::fs::read(log).ok()?;
    parse_result(&String::from_utf8_lossy(&stdout))
        .filter(|outcome| !outcome.is_error && !outcome.text.trim().is_empty())
        .map(|outcome| outcome.text)
}
