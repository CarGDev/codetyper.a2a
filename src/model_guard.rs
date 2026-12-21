//! model-guard: validate and resolve the model for an agent (policy in `model-policy.json`).
//! Model/agent strings are regex-validated and only ever travel in JSON bodies.
//!
//! `resolve_model` order: OC_MODEL_FORCE=1 + OC_MODEL > per-agent table (opencode.jsonc
//! `agent.<n>.model`, then policy.agentDefaults) > OC_MODEL > policy default. A denied value is
//! logged and skipped. Policy file missing/corrupt: fail open to the hard-coded default with a
//! loud log.
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const HARD_DEFAULT: &str = "github-copilot/claude-sonnet-5.5";

static MODEL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._#:/-]+$").unwrap());
static AGENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+$").unwrap());
static TRAILING_COMMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",(\s*[}\]])").unwrap());

pub fn policy_path() -> PathBuf {
    crate::paths::policy_path()
}

pub fn config_path() -> PathBuf {
    crate::paths::opencode_config_path()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub default: String,
    #[serde(default)]
    pub deny_patterns: Vec<String>,
    #[serde(default)]
    pub blocked: Vec<String>,
    pub allow: BTreeMap<String, String>,
    #[serde(default)]
    pub agent_defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub read_only_agents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub ok: bool,
    pub tier: Option<String>,
    pub reason: Option<String>,
}

impl Check {
    fn ok(tier: &str) -> Self {
        Check {
            ok: true,
            tier: Some(tier.to_string()),
            reason: None,
        }
    }
    fn deny(reason: impl Into<String>) -> Self {
        Check {
            ok: false,
            tier: None,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub provider_id: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub model: String,
    pub provider_id: String,
    pub id: String,
    pub source: &'static str,
    pub denied: Option<String>,
}

#[derive(Default)]
pub struct ResolveOpts<'a> {
    pub env: Option<HashMap<String, String>>,
    pub table: Option<HashMap<String, String>>,
    pub policy_path: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub log: Option<&'a dyn Fn(&str)>,
}

/// Strip `//` and `/* */` comments and trailing commas from JSONC text.
pub fn strip_jsonc(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let (mut in_str, mut esc) = (false, false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let n = chars.get(i + 1).copied();
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && n == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push('\n');
        } else if c == '/' && n == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 1;
        } else {
            out.push(c);
        }
        i += 1;
    }
    TRAILING_COMMA.replace_all(&out, "$1").into_owned()
}

pub fn read_jsonc(file: &Path) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    serde_json::from_str(&strip_jsonc(&text)).map_err(|e| e.to_string())
}

pub fn load_policy(file: &Path) -> Result<Policy, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let p: Policy = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if p.default.is_empty() {
        return Err("model-policy.json: missing default/allow".into());
    }
    Ok(p)
}

pub fn split_model(model: &str) -> Split {
    let mut it = model.split('/');
    let provider_id = it.next().unwrap_or("").to_string();
    Split {
        provider_id,
        id: it.collect::<Vec<_>>().join("/"),
    }
}

pub fn check(model: &str, policy: Option<&Policy>) -> Check {
    if model.is_empty() {
        return Check::deny("empty or non-string model");
    }
    if !MODEL_RE.is_match(model) {
        return Check::deny("invalid characters in model string");
    }
    if !model.contains('/') {
        return Check::deny("model must look like provider/model");
    }
    let loaded;
    let policy = match policy {
        Some(p) => p,
        None => match load_policy(&policy_path()) {
            Ok(p) => {
                loaded = p;
                &loaded
            }
            Err(e) => return Check::deny(format!("policy unreadable: {e}")),
        },
    };
    let base = model.split('#').next().unwrap_or(model);
    for pat in &policy.deny_patterns {
        match Regex::new(&format!("(?i){pat}")) {
            Ok(re) if re.is_match(base) => {
                return Check::deny(format!("denied by pattern /{pat}/"));
            }
            Ok(_) => {}
            Err(e) => return Check::deny(format!("policy unreadable: {e}")),
        }
    }
    if policy.blocked.iter().any(|b| b == base) {
        return Check::deny("blocked by decision (above sonnet tier or pending approval)");
    }
    if let Some(tier) = policy.allow.get(base) {
        return Check::ok(tier);
    }
    if LOCAL_PROVIDERS.iter().any(|p| base.starts_with(p)) {
        return Check::ok("cheap");
    }
    Check::deny("unknown model (not on the allowlist)")
}

/// Providers `init` writes for Ollama hosts (`ollama`, `ollama-<host>`): free and local, so the cheap tier.
const LOCAL_PROVIDERS: [&str; 2] = ["ollama/", "ollama-"];

/// Per-agent models from `agent.<name>.model` in opencode.jsonc; empty on any failure.
pub fn config_table(file: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(v) = read_jsonc(file)
        && let Some(agents) = v
            .get("agents")
            .or_else(|| v.get("agent"))
            .and_then(|a| a.as_object())
    {
        for (k, v) in agents {
            if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
                out.insert(k.clone(), m.to_string());
            }
        }
    }
    out
}

fn resolved(model: &str, source: &'static str, denied: &[String]) -> Resolved {
    let s = split_model(model);
    Resolved {
        model: model.to_string(),
        provider_id: s.provider_id,
        id: s.id,
        source,
        denied: (!denied.is_empty()).then(|| denied.join("; ")),
    }
}

pub fn resolve_model(agent: &str, opts: ResolveOpts) -> Result<Resolved, String> {
    let env = opts.env.unwrap_or_else(|| std::env::vars().collect());
    let log = |m: &str| match opts.log {
        Some(f) => f(m),
        None => eprintln!("[model-guard] {m}"),
    };
    if !AGENT_RE.is_match(agent) {
        return Err(format!("agent name has invalid characters: {agent:?}"));
    }
    let pp = opts.policy_path.unwrap_or_else(policy_path);
    let policy = match load_policy(&pp) {
        Ok(p) => p,
        Err(e) => {
            log(&format!(
                "WARNING policy unavailable ({e}); FAILING OPEN to {HARD_DEFAULT}"
            ));
            return Ok(resolved(HARD_DEFAULT, "default-nopolicy", &[]));
        }
    };
    let table = opts
        .table
        .unwrap_or_else(|| config_table(&opts.config_path.unwrap_or_else(config_path)));
    let from_env = env.get("OC_MODEL").filter(|s| !s.is_empty());
    let force = env.get("OC_MODEL_FORCE").map(String::as_str) == Some("1");

    let mut candidates: Vec<(String, &'static str)> = Vec::new();
    if let (true, Some(m)) = (force, from_env) {
        candidates.push((m.clone(), "env-force"));
    }
    if let Some(m) = table.get(agent).filter(|s| !s.is_empty()) {
        candidates.push((m.clone(), "table"));
    }
    if let Some(m) = policy.agent_defaults.get(agent).filter(|s| !s.is_empty()) {
        candidates.push((m.clone(), "table"));
    }
    if let (false, Some(m)) = (force, from_env) {
        candidates.push((m.clone(), "env"));
    }
    candidates.push((policy.default.clone(), "default"));

    let mut denied = Vec::new();
    for (m, source) in candidates {
        let c = check(&m, Some(&policy));
        if c.ok {
            let base = m.split('#').next().unwrap_or(&m);
            return Ok(resolved(base, source, &denied));
        }
        let msg = format!(
            "{agent}: refused {source} model {m:?}: {}",
            c.reason.unwrap_or_default()
        );
        log(&msg);
        denied.push(msg);
    }
    log(&format!(
        "WARNING no allowed model for {agent}; FAILING OPEN to {HARD_DEFAULT}"
    ));
    Ok(resolved(HARD_DEFAULT, "default-nopolicy", &denied))
}

#[cfg(test)]
#[path = "../tests/unit/model_guard_tests.rs"]
mod tests;
