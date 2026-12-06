//! The meter's settings (a user file, read by a later unit) and their validation. An invalid value is a typed error that
//! names the field; nothing here panics or reads anything.

pub const DEFAULT_PROVIDER: &str = "github-copilot";
pub const DEFAULT_WARN_AT: f64 = 0.8;
pub const DEFAULT_ALERT_AT: f64 = 0.95;
/// The cycle resets on this day of the month, at local midnight; 28 at most so every month has it.
pub const MIN_RESET_DAY: u32 = 1;
pub const MAX_RESET_DAY: u32 = 28;
const MAX_PROVIDER_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct UsageConfig {
    pub enabled: bool,
    /// The provider id (the part of a model id before the `/`) whose tokens are counted.
    pub provider: String,
    pub budget_tokens: Option<u64>,
    pub reset_day: u32,
    pub warn_at: f64,
    pub alert_at: f64,
}

impl Default for UsageConfig {
    fn default() -> Self {
        UsageConfig {
            enabled: false,
            provider: DEFAULT_PROVIDER.to_string(),
            budget_tokens: None,
            reset_day: MIN_RESET_DAY,
            warn_at: DEFAULT_WARN_AT,
            alert_at: DEFAULT_ALERT_AT,
        }
    }
}

/// Which setting is wrong and why; the reason is a fixed phrase, never the value.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    pub field: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "usage config: {} {}", self.field, self.reason)
    }
}

fn error(field: &'static str, reason: &'static str) -> Result<(), ConfigError> {
    Err(ConfigError { field, reason })
}

/// A provider id is a short plain word: letters, digits, `.`, `_` and `-`.
fn plain_provider(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROVIDER_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl UsageConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.budget_tokens == Some(0) {
            return error("budget_tokens", "must be above 0 (or left out)");
        }
        if !(MIN_RESET_DAY..=MAX_RESET_DAY).contains(&self.reset_day) {
            return error("reset_day", "must be from 1 to 28");
        }
        if !(self.warn_at.is_finite() && self.warn_at > 0.0 && self.warn_at < self.alert_at) {
            return error("warn_at", "must be above 0 and below alert_at");
        }
        if !(self.alert_at.is_finite() && self.alert_at <= 1.0) {
            return error("alert_at", "must be at most 1");
        }
        if !plain_provider(&self.provider) {
            return error("provider", "must be a plain provider id");
        }
        Ok(())
    }
}
