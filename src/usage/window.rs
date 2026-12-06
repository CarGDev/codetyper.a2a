//! The billing-style cycle of the meter and the sum of the ledger rows in it. Pure: every function takes `now` and a
//! fixed UTC offset, so tests need no clock and a daylight-saving change cannot move a boundary.
use super::config::{MAX_RESET_DAY, MIN_RESET_DAY};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeZone, Utc};

/// `[start, end)` in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowError {
    ResetDay,
}

/// One ledger row as the meter reads it: when, which model (`provider/model`) and the tokens it counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub ts: DateTime<Utc>,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Row {
    /// Input, output and reasoning tokens. Cache reads and writes are left out: a cached prompt is not new use.
    pub fn tokens(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.reasoning)
    }
}

/// The date `delta` months from `(year, month)`, on `day` (1..=28, so it always exists).
fn month_date(year: i32, month: u32, delta: i32, day: u32) -> Option<NaiveDate> {
    let index = year * 12 + month as i32 - 1 + delta;
    NaiveDate::from_ymd_opt(index.div_euclid(12), index.rem_euclid(12) as u32 + 1, day)
}

fn local_midnight(date: NaiveDate, tz: FixedOffset) -> Option<DateTime<Utc>> {
    let at = tz
        .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
        .single()?;
    Some(at.with_timezone(&Utc))
}

/// The cycle that contains `now`: it starts on the latest `reset_day` at local midnight that is not after `now`.
pub fn cycle(now: DateTime<Utc>, tz: FixedOffset, reset_day: u32) -> Result<Window, WindowError> {
    if !(MIN_RESET_DAY..=MAX_RESET_DAY).contains(&reset_day) {
        return Err(WindowError::ResetDay);
    }
    let today = now.with_timezone(&tz).date_naive();
    let back = if today.day() >= reset_day { 0 } else { -1 };
    let window = month_date(today.year(), today.month(), back, reset_day)
        .zip(month_date(today.year(), today.month(), back + 1, reset_day))
        .and_then(|(first, next)| Some((local_midnight(first, tz)?, local_midnight(next, tz)?)));
    window
        .map(|(start, end)| Window { start, end })
        .ok_or(WindowError::ResetDay)
}

pub fn cycle_start(
    now: DateTime<Utc>,
    tz: FixedOffset,
    reset_day: u32,
) -> Result<DateTime<Utc>, WindowError> {
    cycle(now, tz, reset_day).map(|w| w.start)
}

/// The instant the next cycle starts (the end of this one).
pub fn next_reset(
    now: DateTime<Utc>,
    tz: FixedOffset,
    reset_day: u32,
) -> Result<DateTime<Utc>, WindowError> {
    cycle(now, tz, reset_day).map(|w| w.end)
}

/// Whether a model id (`provider/model`) belongs to `provider`: an exact match on what comes before the first `/`.
pub fn matches_provider(model: &str, provider: &str) -> bool {
    model
        .split_once('/')
        .is_some_and(|(found, _)| found == provider)
}

/// The tokens of `provider`'s rows with `window.start <= ts < now` (and before the window ends). Saturates.
pub fn total(rows: &[Row], window: &Window, now: DateTime<Utc>, provider: &str) -> u64 {
    let until = now.min(window.end);
    rows.iter()
        .filter(|r| r.ts >= window.start && r.ts < until && matches_provider(&r.model, provider))
        .fold(0u64, |sum, r| sum.saturating_add(r.tokens()))
}
