//! The token ledger: one append-only JSONL row per delta of tokens opencode reported for the configured provider, and a
//! baseline of the last cumulative totals per session, so a total is the sum of rows and never counts a token twice.
//! Every reader and writer holds the lock of `lock.rs` for at most two seconds (then `Busy`); rows hold only ids,
//! counts, a timestamp, a sequence number and the session's cumulative counters (never prompt text, file names or
//! credentials). A crash between the append and the baseline write is repaired on the next call by SETTING each
//! session's baseline from the cumulative stored in its last unseen row; corrupt data is set aside, never deleted.
//! A session never seen before is seeded, not billed for its whole life (`FirstSeen`). Only tokens are recorded: a change
//! of cost alone appends nothing.
use super::config::UsageConfig;
use super::ledger_files::{self as files, ROTATED};
#[cfg(test)]
use super::ledger_types::Totals;
use super::ledger_types::{Baseline, Counters};
pub use super::ledger_types::{FirstSeen, LedgerError, LedgerRow, Outcome, ROW_VERSION, Warn};
use super::lock::{self, LockError};
#[cfg(test)]
use super::window::{self, Row};
use super::window::{cycle, matches_provider};
use crate::opencode::Usage;
use chrono::{DateTime, Duration, FixedOffset, SecondsFormat, Utc};
use std::path::PathBuf;

/// A ledger over this many bytes is rotated at the next ingest.
pub const DEFAULT_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// A session untouched for this many days (and without rows in the current cycle) leaves the baseline.
const SESSION_TTL_DAYS: i64 = 90;
const MAX_SESSION_BYTES: usize = 256;
const MAX_MODEL_BYTES: usize = 256;
const MAX_PROVIDER_BYTES: usize = 64;

pub struct Ledger {
    dir: PathBuf,
    max_bytes: u64,
    /// The oldest instant a total may still need; a rotated file whose rows are all older may be dropped. `None` never
    /// drops anything.
    keep_from: Option<DateTime<Utc>>,
    /// Where the current cycle starts, for `FirstSeen::FromCreated`.
    cycle_start: Option<DateTime<Utc>>,
}

fn no_hook() -> Result<(), String> {
    Ok(())
}

/// `text` cut to at most `max` bytes at a character boundary.
fn cap(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl Ledger {
    /// A ledger in `dir` that knows no cycle: nothing is ever dropped and a created session is seeded. Tests only; the
    /// product opens it with `open`.
    #[cfg(test)]
    pub fn new(dir: PathBuf) -> Ledger {
        Ledger {
            dir,
            max_bytes: DEFAULT_MAX_BYTES,
            keep_from: None,
            cycle_start: None,
        }
    }

    /// A ledger in `dir` (`<runtime-home>/usage`) for the cycle that contains `now`: rotated files are dropped only
    /// when everything in them is older than the start of the PREVIOUS cycle.
    pub fn open(
        dir: PathBuf,
        now: DateTime<Utc>,
        tz: FixedOffset,
        cfg: &UsageConfig,
    ) -> Result<Ledger, LedgerError> {
        let current = cycle(now, tz, cfg.reset_day).map_err(LedgerError::Window)?;
        let previous = cycle(current.start - Duration::seconds(1), tz, cfg.reset_day)
            .map_err(LedgerError::Window)?;
        Ok(Ledger {
            dir,
            max_bytes: DEFAULT_MAX_BYTES,
            keep_from: Some(previous.start),
            cycle_start: Some(current.start),
        })
    }

    #[cfg(test)]
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Ledger {
        self.max_bytes = max_bytes;
        self
    }

    #[cfg(test)]
    pub fn with_keep_from(mut self, keep_from: Option<DateTime<Utc>>) -> Ledger {
        self.keep_from = keep_from;
        self
    }

    #[cfg(test)]
    pub fn with_cycle_start(mut self, cycle_start: Option<DateTime<Utc>>) -> Ledger {
        self.cycle_start = cycle_start;
        self
    }

    fn locked(&self) -> Result<lock::Guard, LedgerError> {
        files::ensure_dir(&self.dir)?;
        let path = self.dir.join("ledger.lock");
        files::refuse_symlink(&path, "the lock file")?;
        lock::exclusive(&path).map_err(|e| match e {
            LockError::Busy => LedgerError::Busy,
            LockError::Symlink => LedgerError::Symlink("the lock file"),
            LockError::Io(kind) => LedgerError::Io(kind),
        })
    }

    /// Every row, oldest file first, with corrupt lines already set aside.
    fn load(
        &self,
        now: DateTime<Utc>,
        warn: &mut Option<Warn>,
    ) -> Result<Vec<LedgerRow>, LedgerError> {
        let mut all = Vec::new();
        for name in ROTATED.iter().copied().chain(["ledger.jsonl"]) {
            let (rows, found) = files::load_file(&self.dir.join(name), now)?;
            all.extend(rows);
            *warn = warn.take().or(found);
        }
        Ok(all)
    }

    fn load_baseline(
        &self,
        now: DateTime<Utc>,
        warn: &mut Option<Warn>,
    ) -> Result<Baseline, LedgerError> {
        let path = self.dir.join("baseline.json");
        let Some(text) = files::read(&path)? else {
            return Ok(Baseline::default());
        };
        if let Ok(found) = serde_json::from_str::<Baseline>(&text) {
            return Ok(found);
        }
        let aside = files::aside_name(&path, now)?;
        std::fs::rename(&path, aside).map_err(|e| LedgerError::Io(e.kind().to_string()))?;
        *warn = warn.take().or(Some(Warn::CorruptBaseline));
        Ok(Baseline::default())
    }

    fn save_baseline(&self, baseline: &Baseline) -> Result<(), LedgerError> {
        let text = serde_json::to_string(baseline).map_err(|e| LedgerError::Io(e.to_string()))?;
        files::replace(&self.dir.join("baseline.json"), text.as_bytes())
    }

    /// Fold the rows the baseline never saw (a crash after the append, or a lost baseline) into it: each session is SET
    /// to the cumulative stored in its last row. A row without one (written by an older build) is added up instead and
    /// flagged as approximate.
    fn recover(
        &self,
        rows: &[LedgerRow],
        baseline: &mut Baseline,
        warn: &mut Option<Warn>,
    ) -> Result<(), LedgerError> {
        let last_seq = rows.iter().map(|r| r.seq).max().unwrap_or(0);
        if last_seq <= baseline.last_seq {
            return Ok(());
        }
        let mut unseen: Vec<&LedgerRow> =
            rows.iter().filter(|r| r.seq > baseline.last_seq).collect();
        unseen.sort_by_key(|r| r.seq);
        let mut lost: std::collections::BTreeMap<String, u64> = Default::default();
        for row in unseen {
            match &row.cum {
                Some(cum) => {
                    let before = baseline
                        .sessions
                        .get(&row.session)
                        .cloned()
                        .unwrap_or_default();
                    baseline
                        .sessions
                        .insert(row.session.clone(), before.after_row(row, cum));
                    baseline.touched.insert(row.session.clone(), row.ts.clone());
                    baseline.reseed.remove(&row.session);
                    lost.remove(&row.session);
                }
                None => {
                    // a row without the session's cumulative can never be folded in: the baseline would hold a sum of
                    // deltas and the next ingest would bill the session's whole lifetime. Forget the session instead:
                    // its next sighting seeds it at the then-current cumulative (a bounded under-count).
                    baseline.sessions.remove(&row.session);
                    baseline.touched.remove(&row.session);
                    baseline.reseed.insert(row.session.clone());
                    let entry = lost.entry(row.session.clone()).or_insert(0);
                    *entry = entry
                        .saturating_add(row.input)
                        .saturating_add(row.output)
                        .saturating_add(row.reasoning);
                }
            }
        }
        let lost_tokens = lost.values().fold(0u64, |a, b| a.saturating_add(*b));
        if lost_tokens > 0 {
            *warn = warn
                .take()
                .or(Some(Warn::ApproximateBaseline { lost_tokens }));
        }
        baseline.last_seq = last_seq;
        self.save_baseline(baseline)
    }

    /// Write the baseline, then (once, and only after that write succeeded) drop sessions untouched for ninety days
    /// that have no row in the current cycle.
    fn commit(
        &self,
        baseline: &mut Baseline,
        rows: &[LedgerRow],
        now: DateTime<Utc>,
    ) -> Result<(), LedgerError> {
        baseline.v = baseline.v.max(ROW_VERSION);
        self.save_baseline(baseline)?;
        let cutoff = now - Duration::days(SESSION_TTL_DAYS);
        let protect_from = self.cycle_start.unwrap_or(cutoff);
        let live = |s: &str| {
            rows.iter()
                .any(|r| r.session == s && r.when().is_some_and(|t| t >= protect_from))
        };
        let stale: Vec<String> = baseline
            .touched
            .iter()
            .filter(|(s, at)| {
                DateTime::parse_from_rfc3339(at).is_ok_and(|t| t.with_timezone(&Utc) < cutoff)
                    && !live(s)
            })
            .map(|(s, _)| s.clone())
            .collect();
        if stale.is_empty() {
            return Ok(());
        }
        for session in &stale {
            baseline.sessions.remove(session);
            baseline.touched.remove(session);
        }
        self.save_baseline(baseline)
    }

    /// Record what `session` used since the last call, if it is for `provider`. See the module notes for the rules.
    pub fn ingest(
        &self,
        session: &str,
        provider: &str,
        model: &str,
        cumulative: &Usage,
        now: DateTime<Utc>,
        first_seen: FirstSeen,
    ) -> Result<Outcome, LedgerError> {
        self.ingest_with(
            session, provider, model, cumulative, now, first_seen, &no_hook,
        )
    }

    /// `ingest` with `after_append` called between the append and the baseline write (a test stops the ingest there).
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_with(
        &self,
        session: &str,
        provider: &str,
        model: &str,
        cumulative: &Usage,
        now: DateTime<Utc>,
        first_seen: FirstSeen,
        after_append: &dyn Fn() -> Result<(), String>,
    ) -> Result<Outcome, LedgerError> {
        let _guard = self.locked()?;
        let mut warn = None;
        let rows = self.load(now, &mut warn)?;
        let mut baseline = self.load_baseline(now, &mut warn)?;
        self.recover(&rows, &mut baseline, &mut warn)?;
        let session = cap(session, MAX_SESSION_BYTES);
        let now_counters = Counters::of(cumulative);
        let mut outcome = Outcome {
            appended: false,
            warn,
        };
        let before = match baseline.sessions.get(&session) {
            Some(known) => known.clone(),
            None => {
                // trusted only inside the current cycle and not in the future; a session whose old rows carried no
                // totals is seeded whatever it claims
                let counts = !baseline.reseed.contains(&session)
                    && matches!(first_seen, FirstSeen::FromCreated(created)
                        if created <= now && created.timestamp() > 0 && self.cycle_start.is_some_and(|s| created >= s));
                if !counts {
                    baseline.reseed.remove(&session);
                    baseline.sessions.insert(session.clone(), now_counters);
                    baseline.touched.insert(session, stamp(now));
                    self.commit(&mut baseline, &rows, now)?;
                    return Ok(outcome);
                }
                Counters::default()
            }
        };
        let delta = Counters::of(&now_counters.usage().since(&before.usage()));
        if delta.is_zero() || !matches_provider(model, provider) {
            // a reset or another provider: remember the totals so nothing is billed later for what was skipped now
            if now_counters != before {
                baseline.sessions.insert(session.clone(), now_counters);
                baseline.touched.insert(session, stamp(now));
                self.commit(&mut baseline, &rows, now)?;
            }
            return Ok(outcome);
        }
        let last = rows.iter().max_by_key(|r| r.seq);
        let clock_back = last.and_then(|r| r.when()).is_some_and(|ts| ts > now);
        let skipped = files::rotate(&self.dir, self.max_bytes, self.keep_from, now)?;
        let seq = last
            .map_or(0, |r| r.seq)
            .max(baseline.last_seq)
            .saturating_add(1);
        let (id, name) = model.split_once('/').unwrap_or((model, ""));
        let row = LedgerRow {
            v: ROW_VERSION,
            seq,
            ts: stamp(now),
            session: session.clone(),
            provider: cap(id, MAX_PROVIDER_BYTES),
            model: cap(name, MAX_MODEL_BYTES),
            input: delta.input as u64,
            output: delta.output as u64,
            reasoning: delta.reasoning as u64,
            cache_read: delta.cache_read as u64,
            cache_write: delta.cache_write as u64,
            cost: (delta.cost > 0.0).then_some(delta.cost),
            cum: Some(now_counters.cum()),
        };
        let line = serde_json::to_string(&row).map_err(|e| LedgerError::Io(e.to_string()))?;
        files::append_line(&self.dir.join("ledger.jsonl"), &line)?;
        after_append().map_err(LedgerError::Injected)?;
        baseline.sessions.insert(session.clone(), now_counters);
        baseline.touched.insert(session, stamp(now));
        baseline.last_seq = seq;
        self.commit(&mut baseline, &rows, now)?;
        outcome.appended = true;
        outcome.warn = outcome
            .warn
            .take()
            .or(clock_back.then_some(Warn::ClockBackwards))
            .or(skipped);
        Ok(outcome)
    }

    /// Every row in the ledger files (oldest first) and the warning if corrupt lines were set aside. Write-capable (it
    /// takes the exclusive lock and sets corrupt lines aside), so it is for tests; the command reads through `view`.
    #[cfg(test)]
    pub fn rows(&self, now: DateTime<Utc>) -> Result<(Vec<LedgerRow>, Option<Warn>), LedgerError> {
        let _guard = self.locked()?;
        let mut warn = None;
        let rows = self.load(now, &mut warn)?;
        Ok((rows, warn))
    }

    /// The tokens of the configured provider in the cycle that contains `now`. Saturates. Write-capable like `rows`.
    #[cfg(test)]
    pub fn totals(
        &self,
        now: DateTime<Utc>,
        tz: FixedOffset,
        cfg: &UsageConfig,
    ) -> Result<Totals, LedgerError> {
        let _guard = self.locked()?;
        let mut warn = None;
        let rows: Vec<Row> = self
            .load(now, &mut warn)?
            .into_iter()
            .filter_map(|r| {
                Some(Row {
                    ts: r.when()?,
                    model: format!("{}/{}", r.provider, r.model),
                    input: r.input,
                    output: r.output,
                    reasoning: r.reasoning,
                })
            })
            .collect();
        let cycle = cycle(now, tz, cfg.reset_day).map_err(LedgerError::Window)?;
        Ok(Totals {
            tokens: window::total(&rows, &cycle, now, &cfg.provider),
            warn,
        })
    }
}
