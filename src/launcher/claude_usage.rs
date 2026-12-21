//! Claude Code usage for `oc stats --model`: the transcripts under `<claude dir>/projects/**.jsonl` hold one
//! `assistant` line per content block with the message's `usage`; this turns them into `claude-code` usage events.
//!
//! One event per message id. A message streamed over several lines repeats its id (and usage), so within one read
//! the largest `output_tokens` wins; across runs the first stored row wins (`events.ref` is unique per source).
//! Each file is read from the byte offset where the last run stopped, only up to its last newline, so a line that
//! is still being written is picked up by the next run.
use crate::hub::db::{self, SourcedUsage};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const SOURCE: &str = "claude-code";

/// Anthropic's published prompt-cache multipliers of the base input price: a read costs 0.1x, a 5-minute write 1.25x,
/// a 1-hour write 2x.
const CACHE_READ_X: f64 = 0.1;
const CACHE_WRITE_5M_X: f64 = 1.25;
const CACHE_WRITE_1H_X: f64 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub id: String,
    pub ts: String,
    pub session: String,
    pub model: String,
    /// Non-cached input only (`input_tokens`); cache traffic is kept apart.
    pub input: i64,
    pub output: i64,
    pub cache_write: i64,
    /// The part of `cache_write` that was a 1-hour write; the rest is priced as a 5-minute write.
    pub cache_write_1h: i64,
    pub cache_read: i64,
}

impl Turn {
    /// USD estimate from the published price table and the cache multipliers; None when the model has no price.
    pub fn cost_usd(&self) -> Option<f64> {
        let (pin, pout) = crate::models::price(&price_name(&self.model))?;
        let write_5m = self.cache_write - self.cache_write_1h;
        let input_side = self.input as f64
            + self.cache_read as f64 * CACHE_READ_X
            + write_5m as f64 * CACHE_WRITE_5M_X
            + self.cache_write_1h as f64 * CACHE_WRITE_1H_X;
        Some((input_side * pin + self.output as f64 * pout) / 1e6)
    }
}

/// `claude-sonnet-5-5-20261001` -> `claude-sonnet-5.5`: the price table spells versions with a dot and has no dates.
fn price_name(model: &str) -> String {
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let undated = match model.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && all_digits(date) => head,
        _ => model,
    };
    match undated
        .rsplit_once('-')
        .and_then(|(head, minor)| Some((head.rsplit_once('-')?, minor)))
    {
        Some(((front, major), minor)) if all_digits(major) && all_digits(minor) => {
            format!("{front}-{major}.{minor}")
        }
        _ => undated.to_string(),
    }
}

/// The usage of one transcript line; None for anything that is not an `assistant` message with usage and a real model.
pub fn parse_line(line: &str) -> Option<Turn> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["type"] != "assistant" {
        return None;
    }
    let msg = &v["message"];
    let model = msg["model"]
        .as_str()
        .filter(|m| !m.is_empty() && *m != "<synthetic>")?;
    let id = msg["id"].as_str().or_else(|| v["uuid"].as_str())?;
    let usage = msg["usage"].as_object()?;
    let n = |k: &str| usage.get(k).and_then(Value::as_i64).unwrap_or(0);
    Some(Turn {
        id: id.to_string(),
        ts: v["timestamp"].as_str().unwrap_or_default().to_string(),
        session: v["sessionId"].as_str().unwrap_or_default().to_string(),
        model: model.to_string(),
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        cache_write_1h: msg["usage"]["cache_creation"]["ephemeral_1h_input_tokens"]
            .as_i64()
            .unwrap_or(0)
            .clamp(0, n("cache_creation_input_tokens")),
        cache_read: n("cache_read_input_tokens"),
    })
}

/// The turns of the complete lines in `bytes` (one per message id, largest output wins) and how many bytes were consumed.
pub fn parse_chunk(bytes: &[u8]) -> (Vec<Turn>, usize) {
    let Some(end) = bytes.iter().rposition(|b| *b == b'\n').map(|i| i + 1) else {
        return (Vec::new(), 0);
    };
    let mut turns: Vec<Turn> = Vec::new();
    for line in bytes[..end].split(|b| *b == b'\n') {
        let Some(t) = parse_line(&String::from_utf8_lossy(line)) else {
            continue;
        };
        match turns.iter_mut().find(|k| k.id == t.id) {
            Some(known) if known.output >= t.output => {}
            Some(known) => *known = t,
            None => turns.push(t),
        }
    }
    (turns, end)
}

/// Every `*.jsonl` under `<claude dir>/projects`, subagent transcripts included. Unreadable folders are skipped.
fn transcripts(claude_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![claude_dir.join("projects")];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for path in entries.flatten().map(|e| e.path()) {
            match path.is_dir() {
                true => todo.push(path),
                false if path.extension().is_some_and(|x| x == "jsonl") => found.push(path),
                false => {}
            }
        }
    }
    found.sort();
    found
}

/// The bytes of `path` from `offset`; a file shorter than `offset` was replaced and is read from the start.
fn read_from(path: &Path, offset: u64) -> std::io::Result<(Vec<u8>, u64)> {
    let mut f = std::fs::File::open(path)?;
    let start = if f.metadata()?.len() < offset {
        0
    } else {
        offset
    };
    f.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok((bytes, start))
}

fn stored_offset(conn: &Connection, path: &str) -> u64 {
    let sql = "SELECT byte_offset FROM ingest_offsets WHERE source = ? AND path = ?";
    conn.query_row(sql, [SOURCE, path], |r| r.get::<_, i64>(0))
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
        .max(0) as u64
}

fn ingest_file(conn: &Connection, path: &Path) -> Result<usize, String> {
    let key = path.display().to_string();
    // a file that vanished (or cannot be read) between listing and reading is skipped
    let Ok((bytes, start)) = read_from(path, stored_offset(conn, &key)) else {
        return Ok(0);
    };
    let (turns, used) = parse_chunk(&bytes);
    let added = turns
        .iter()
        .filter(|t| {
            let detail = serde_json::json!({ "model": t.model, "input": t.input, "output": t.output, "cache_write": t.cache_write, "cache_write_1h": t.cache_write_1h, "cache_read": t.cache_read });
            let session = if t.session.is_empty() { path.file_stem().and_then(|s| s.to_str()).unwrap_or_default() } else { &t.session };
            let row = SourcedUsage { source: SOURCE, reference: &t.id, ts: &t.ts, session, tokens_in: t.input, tokens_out: t.output, cache_read: Some(t.cache_read), cache_write: Some(t.cache_write), cost_usd: t.cost_usd(), model: &t.model, detail: &detail.to_string() };
            db::record_usage_from(conn, &row)
        })
        .count();
    conn.execute(
        "INSERT INTO ingest_offsets (source, path, byte_offset, updated_at) VALUES (?,?,?,?)
         ON CONFLICT(source, path) DO UPDATE SET byte_offset = excluded.byte_offset, updated_at = excluded.updated_at",
        rusqlite::params![SOURCE, key, (start + used as u64) as i64, db::now()],
    )
    .map_err(|e| e.to_string())?;
    Ok(added)
}

/// Read the new transcript lines under `claude_dir` into the hub; returns how many usage rows were added.
pub fn ingest(conn: &Connection, claude_dir: &Path) -> Result<usize, String> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let run = || {
        transcripts(claude_dir)
            .iter()
            .try_fold(0, |sum, p| ingest_file(conn, p).map(|n| sum + n))
    };
    match run() {
        Ok(n) => conn
            .execute_batch("COMMIT")
            .map(|_| n)
            .map_err(|e| e.to_string()),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/launcher/claude_usage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/launcher/claude_usage_session_fixture.rs"]
mod session_fixture;
