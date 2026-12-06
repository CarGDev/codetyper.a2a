//! `codetypera2a usage [--json] [--set key=value]...`: the token meter. Without `--set` it only reads (no file or folder
//! is created); `--set` validates the whole new configuration first and then writes `<runtime-home>/usage.json`. The
//! numbers are tokens as opencode reported them for one provider, never Copilot billing credits. The clock is read here
//! and only here (`A2A_USAGE_NOW`, an RFC 3339 instant, replaces it in tests).
use super::config::UsageConfig;
use super::render::{Level, render};
use super::store::{self, StoreError};
use super::view;
use super::window::cycle;
use chrono::{DateTime, FixedOffset, Local, Offset, SecondsFormat, Utc};
use serde_json::{Map, Value, json};

const USAGE: &str = "usage: codetypera2a usage [--json] [--set key=value]...   keys: budget, reset_day, enabled, provider, warn_at, alert_at";
const OFF: &str = "usage meter is off (enable with: codetypera2a usage --set enabled=true)";
const EMPTY: &str = "no usage yet this cycle";
const KEYS: [&str; 6] = [
    "budget",
    "reset_day",
    "enabled",
    "provider",
    "warn_at",
    "alert_at",
];

struct Args {
    json: bool,
    sets: Vec<(String, String)>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut parsed = Args {
        json: false,
        sets: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => parsed.json = true,
            "--set" => {
                let pair = it.next().ok_or("--set needs key=value")?;
                let (key, value) = pair.split_once('=').ok_or("--set needs key=value")?;
                if !KEYS.contains(&key) {
                    return Err(format!("unknown key (use one of: {})", KEYS.join(", ")));
                }
                if parsed.sets.iter().any(|(k, _)| k == key) {
                    return Err(format!("{key} is given twice"));
                }
                parsed.sets.push((key.to_string(), value.to_string()));
            }
            other => {
                return Err(format!(
                    "unknown option {}",
                    other.chars().take(40).collect::<String>()
                ));
            }
        }
    }
    Ok(parsed)
}

fn apply(cfg: &mut UsageConfig, key: &str, value: &str) -> Result<(), String> {
    let bad = |what: &str| format!("{key} {what}");
    match key {
        "budget" => {
            cfg.budget_tokens = Some(value.parse().map_err(|_| bad("must be a whole number"))?)
        }
        "reset_day" => cfg.reset_day = value.parse().map_err(|_| bad("must be a whole number"))?,
        "enabled" => cfg.enabled = value.parse().map_err(|_| bad("must be true or false"))?,
        "provider" => cfg.provider = value.to_string(),
        "warn_at" => cfg.warn_at = value.parse().map_err(|_| bad("must be a number"))?,
        "alert_at" => cfg.alert_at = value.parse().map_err(|_| bad("must be a number"))?,
        _ => return Err(bad("is not a setting")),
    }
    Ok(())
}

fn now() -> DateTime<Utc> {
    std::env::var("A2A_USAGE_NOW")
        .ok()
        .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
        .map_or_else(Utc::now, |t| t.with_timezone(&Utc))
}

/// The user's UTC offset at `at`, read once (a fixed offset: a daylight-saving change inside a cycle does not move it).
pub(crate) fn local_offset(at: DateTime<Utc>) -> FixedOffset {
    at.with_timezone(&Local).offset().fix()
}

fn level_word(level: Level) -> &'static str {
    match level {
        Level::Normal => "normal",
        Level::Warn => "warn",
        Level::Alert => "alert",
    }
}

/// Everything `usage` shows, computed once.
struct Status {
    cfg: UsageConfig,
    cycle: Option<(DateTime<Utc>, DateTime<Utc>)>,
    used: u64,
    level: Level,
    text: Option<String>,
    warn: Option<String>,
    error: Option<String>,
}

fn status(cfg: UsageConfig, at: DateTime<Utc>, tz: FixedOffset) -> Status {
    let window = cycle(at, tz, cfg.reset_day).ok();
    let mut out = Status {
        cycle: window.map(|w| (w.start, w.end)),
        cfg,
        used: 0,
        level: Level::Normal,
        text: None,
        warn: None,
        error: None,
    };
    let Some(window) = window.filter(|_| out.cfg.enabled) else {
        return out;
    };
    match view::totals(&crate::paths::usage_dir(), at, tz, &out.cfg) {
        Ok((used, note)) => {
            out.used = used;
            out.warn = note;
            if let Some(meter) = render(used, &out.cfg, window.end, tz) {
                out.level = meter.level;
                out.text = Some(meter.text);
            }
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    out
}

fn stamp(t: Option<DateTime<Utc>>) -> Value {
    t.map_or(Value::Null, |t| {
        json!(t.to_rfc3339_opts(SecondsFormat::Secs, true))
    })
}

fn as_json(s: &Status) -> String {
    let mut o = Map::new();
    o.insert("enabled".into(), json!(s.cfg.enabled));
    o.insert("provider".into(), json!(s.cfg.provider));
    o.insert("budgetTokens".into(), json!(s.cfg.budget_tokens));
    o.insert("resetDay".into(), json!(s.cfg.reset_day));
    o.insert("warnAt".into(), json!(s.cfg.warn_at));
    o.insert("alertAt".into(), json!(s.cfg.alert_at));
    o.insert("cycleStart".into(), stamp(s.cycle.map(|c| c.0)));
    o.insert("nextReset".into(), stamp(s.cycle.map(|c| c.1)));
    o.insert("usedTokens".into(), json!(s.used));
    o.insert("level".into(), json!(level_word(s.level)));
    o.insert("text".into(), json!(s.text));
    o.insert("hidden".into(), json!(s.text.is_none()));
    o.insert("warn".into(), json!(s.warn));
    o.insert("error".into(), json!(s.error));
    serde_json::to_string_pretty(&Value::Object(o)).unwrap_or_else(|_| "{}".into())
}

fn print_text(s: &Status) {
    if !s.cfg.enabled {
        println!("{OFF}");
        return;
    }
    println!("{}", s.text.as_deref().unwrap_or(EMPTY));
    println!("level: {}", level_word(s.level));
    println!(
        "counts tokens reported by opencode for provider {}; these are not Copilot billing credits",
        s.cfg.provider
    );
    if let Some(note) = &s.warn {
        println!("warning: {note}");
    }
}

fn config_line(cfg: &UsageConfig) -> String {
    let budget = cfg
        .budget_tokens
        .map_or("none".to_string(), |b| b.to_string());
    format!(
        "enabled={} provider={} budget={budget} reset_day={} warn_at={} alert_at={}",
        cfg.enabled, cfg.provider, cfg.reset_day, cfg.warn_at, cfg.alert_at
    )
}

fn show(cfg: UsageConfig, json: bool, at: DateTime<Utc>, tz: FixedOffset) -> i32 {
    let s = status(cfg, at, tz);
    if json {
        println!("{}", as_json(&s));
    } else if let Some(error) = &s.error {
        eprintln!("usage: {error}");
    } else {
        print_text(&s);
    }
    i32::from(s.error.is_some())
}

fn load_failed(error: &StoreError, json: bool, at: DateTime<Utc>, tz: FixedOffset) -> i32 {
    if json {
        let mut s = status(UsageConfig::default(), at, tz);
        s.cfg.enabled = false;
        s.error = Some(error.to_string());
        println!("{}", as_json(&s));
    } else {
        eprintln!("usage: {error}");
    }
    1
}

pub fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(p) => p,
        Err(why) => {
            eprintln!("usage: {why}\n{USAGE}");
            return 2;
        }
    };
    let at = now();
    let tz = local_offset(at);
    let path = crate::paths::usage_config_path();
    let mut cfg = match store::load(&path) {
        Ok(cfg) => cfg,
        Err(e) => return load_failed(&e, parsed.json, at, tz),
    };
    if !parsed.sets.is_empty() {
        for (key, value) in &parsed.sets {
            if let Err(why) = apply(&mut cfg, key, value) {
                eprintln!("usage: {why}\n{USAGE}");
                return 2;
            }
        }
        if let Err(e) = cfg.validate() {
            eprintln!("usage: {e}\n{USAGE}");
            return 2;
        }
        match store::save(&path, &cfg, at) {
            Ok(backup) => {
                println!("usage: {}", config_line(&cfg));
                if let Some(old) = backup {
                    println!(
                        "usage: the old file is kept as {}",
                        old.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    );
                }
            }
            Err(why) => {
                eprintln!("usage: {why}");
                return 1;
            }
        }
    }
    show(cfg, parsed.json, at, tz)
}
