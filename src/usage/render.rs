//! What the meter shows: one line of text and a level. The unit is tokens as opencode counts them; the text never says
//! anything else. Pure.
use super::config::UsageConfig;
use chrono::{DateTime, FixedOffset, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warn,
    Alert,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Meter {
    pub text: String,
    pub level: Level,
}

/// Ratios are compared in basis points with integers, so 95% of 20,000 is exactly the alert line.
const BASIS: u128 = 10_000;

/// `22798` -> `22,798`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn level(used: u64, budget: Option<u64>, cfg: &UsageConfig) -> Level {
    let Some(budget) = budget else {
        return Level::Normal;
    };
    let line = |ratio: f64| (ratio * BASIS as f64).round() as u128 * u128::from(budget);
    let scaled = u128::from(used) * BASIS;
    if scaled >= line(cfg.alert_at) {
        Level::Alert
    } else if scaled >= line(cfg.warn_at) {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// The meter for `used` tokens, or `None` when there is nothing to show (no usage and no budget). `next_reset` is the
/// instant the cycle ends; it is shown as a date in the user's offset.
pub fn render(
    used: u64,
    cfg: &UsageConfig,
    next_reset: DateTime<Utc>,
    tz: FixedOffset,
) -> Option<Meter> {
    if used == 0 && cfg.budget_tokens.is_none() {
        return None;
    }
    let date = next_reset.with_timezone(&tz).format("%b %-d");
    let text = match cfg.budget_tokens {
        Some(budget) => format!(
            "{} / {} tokens · resets {date}",
            grouped(used),
            grouped(budget)
        ),
        None => format!("{} tokens this cycle · resets {date}", grouped(used)),
    };
    Some(Meter {
        text,
        level: level(used, cfg.budget_tokens, cfg),
    })
}
