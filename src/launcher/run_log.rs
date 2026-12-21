//! The last readable lines of the headless Claude turn working on a task. The runs folder holds
//! `<session>.pid`, `.task` (written by the dispatcher) and `.log` (stream-json). opencode runs write no
//! log, so their tasks have a state only.
use super::sanitize;
use crate::{paths, sys};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Tool results in the stream are large and not drawn, so the tail is wide enough to still hold `LINES`.
const TAIL_BYTES: u64 = 256 * 1024;
/// As many as a tall sidebar can use; each sidebar draws what fits.
pub const LINES: usize = 50;
const LINE_MAX_CHARS: usize = 160;
const SESSION_ID_LEN: usize = 36;

fn is_session_id(id: &str) -> bool {
    id.len() == SESSION_ID_LEN && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// A regular file only: a link planted in the runs folder is never followed.
fn open_plain(file: &Path) -> Option<std::fs::File> {
    std::fs::symlink_metadata(file)
        .ok()
        .filter(|m| m.is_file())?;
    std::fs::File::open(file).ok()
}

/// The text of the last `TAIL_BYTES`, without the line the cut went through.
fn tail(file: &Path) -> Option<String> {
    let mut f = open_plain(file)?;
    let start = f.metadata().ok()?.len().saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    f.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start == 0 {
        return Some(text);
    }
    text.split_once('\n').map(|(_, rest)| rest.to_string())
}

/// What one stream-json event says, uncut: redaction must see whole values before any width cap.
fn event_text(raw: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    if v["type"] != "assistant" {
        return Vec::new();
    }
    let blocks = v["message"]["content"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    blocks
        .iter()
        .filter_map(|b| match b["type"].as_str()? {
            "text" => b["text"].as_str().map(String::from),
            "tool_use" => Some(format!("> {} {}", b["name"].as_str()?, b["input"])),
            _ => None,
        })
        .collect()
}

fn last_lines(log: &str) -> Vec<String> {
    let mut lines: Vec<String> = log
        .lines()
        .rev()
        .flat_map(|raw| {
            let safe = sanitize::clean(&event_text(raw).join("\n"));
            let own: Vec<String> = safe
                .lines()
                .rev()
                .filter(|l| !l.trim().is_empty())
                .map(|l| sanitize::line(l, LINE_MAX_CHARS))
                .collect();
            own
        })
        .take(LINES)
        .collect();
    lines.reverse();
    lines
}

fn is_alive(pid_file: &Path) -> bool {
    std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        .is_some_and(sys::pid_alive)
}

/// The log file of every live run, by the task id it works on.
pub fn live_runs(runs: &Path) -> HashMap<String, PathBuf> {
    let Ok(entries) = std::fs::read_dir(runs) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let session = name.strip_suffix(".pid").filter(|s| is_session_id(s))?;
            if !is_alive(&e.path()) {
                return None;
            }
            let mut task = String::new();
            open_plain(&runs.join(format!("{session}.{}", paths::RUN_TASK_EXT)))?
                .take(SESSION_ID_LEN as u64)
                .read_to_string(&mut task)
                .ok()?;
            Some((task, runs.join(format!("{session}.log"))))
        })
        .collect()
}

pub fn lines_of(log: &Path) -> Vec<String> {
    tail(log).map(|t| last_lines(&t)).unwrap_or_default()
}

#[cfg(test)]
#[path = "../../tests/unit/launcher/run_log_tests.rs"]
mod tests;
