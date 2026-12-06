//! Checks of the installed files: agents (against this release and the manifest), the model policy, byte budgets, the
//! default agent and the slash commands. Read-only: counts, names and fixed reasons are reported, never file contents.
use super::checks_hosts::read_json;
use super::{Check, Env, Status};
use crate::cli::AGENTS;
use crate::models::DeepList;
use crate::stale::{FileState, classify};
use crate::targets::claude::Manifest;
use std::path::Path;

/// The orchestrator's byte budget (`tests/agents_slim.rs`): the stage-triage and dependency blocks plus 1% headroom.
const ORCHESTRATOR_BUDGET: usize = 27_200;
/// Template sizes the small agents must stay within, each with 5% headroom (`tests/agents_slim.rs`).
const SIZE_TABLE: [(&str, usize); 6] = [
    ("brain", 8_047),
    ("mentor", 7_990),
    ("summarizer", 3_970),
    ("doc-lookup", 3_585),
    ("git-historian", 4_493),
    ("test-runner", 5_720),
];
const HEADROOM_DIVISOR: usize = 20;
const SLASH_COMMANDS: [&str; 3] = ["a2a-answer", "a2a-continue", "a2a-cancel"];
const DEFAULT_AGENT: &str = "orchestrator";

pub fn all(env: &Env) -> Vec<Check> {
    vec![
        opencode_agents(env),
        claude_agents(env),
        model_policy(env),
        byte_budgets(env),
        default_agent(env),
        slash_commands(env),
    ]
}

/// The byte limit an installed agent file is held to, for the agents that have one.
pub(super) fn budget_of(name: &str) -> Option<usize> {
    if name == "orchestrator" {
        return Some(ORCHESTRATOR_BUDGET);
    }
    SIZE_TABLE
        .iter()
        .find(|(agent, _)| *agent == name)
        .map(|(_, size)| size + size / HEADROOM_DIVISOR)
}

/// The Claude Code agent file this release writes for `name` (the converter `init` uses, with the deep list given).
pub(super) fn claude_agent(name: &str, raw: &str, deep: &DeepList) -> Result<String, String> {
    let tier = crate::models::effective_tier(name, deep).map(crate::models::claude_alias);
    crate::targets::convert::agent(name, raw, tier)
}

/// How many installed files are in each state; the only thing about the files that is ever reported.
#[derive(Default)]
pub(super) struct Counts {
    current: usize,
    stale: usize,
    edited: usize,
    missing: usize,
    unreadable: usize,
}

impl Counts {
    pub(super) fn add(&mut self, state: FileState) {
        match state {
            FileState::Current => self.current += 1,
            FileState::Stale => self.stale += 1,
            FileState::Edited => self.edited += 1,
            FileState::Missing => self.missing += 1,
            FileState::Unreadable => self.unreadable += 1,
        }
    }

    pub(super) fn all_current(&self) -> bool {
        self.stale + self.edited + self.missing + self.unreadable == 0
    }

    pub(super) fn line(&self) -> String {
        format!(
            "{} current, {} stale, {} edited, {} missing, {} unreadable",
            self.current, self.stale, self.edited, self.missing, self.unreadable
        )
    }
}

fn opencode_agents(env: &Env) -> Check {
    const ID: &str = "opencode-agents";
    const NAME: &str = "opencode agent files";
    let dir = &env.host.opencode_agents;
    if !dir.is_dir() {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            "not installed (run `codetypera2a init`)",
        );
    }
    // opencode has no manifest, so a file that differs is "edited" even when only a model was chosen with `models`.
    let manifest = Manifest::default();
    let mut counts = Counts::default();
    for file in AGENTS.files() {
        let Some(name) = file.path().file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        counts.add(classify(dir, name, file.contents(), &manifest));
    }
    let detail = format!(
        "{} (opencode keeps no manifest: a model chosen with `models` also counts as edited)",
        counts.line()
    );
    let status = if counts.all_current() {
        Status::Pass
    } else {
        Status::Warn
    };
    Check::new(ID, NAME, status, detail)
}

fn claude_agents(env: &Env) -> Check {
    const ID: &str = "claude-agents";
    const NAME: &str = "Claude Code agent files";
    let root = &env.host.claude_root;
    if !root.join("agents").is_dir() {
        return Check::new(
            ID,
            NAME,
            Status::Warn,
            "not installed (run `codetypera2a init --claude`)",
        );
    }
    let manifest = Manifest::load(root);
    let mut counts = Counts::default();
    for file in AGENTS.files() {
        let (Some(name), Some(raw)) = (
            file.path().file_stem().and_then(|n| n.to_str()),
            file.contents_utf8(),
        ) else {
            continue;
        };
        let Ok(release) = claude_agent(name, raw, &env.host.deep) else {
            continue;
        };
        let rel = format!("agents/{name}.md");
        counts.add(classify(root, &rel, release.as_bytes(), &manifest));
    }
    let damaged = manifest.is_corrupt();
    let note = if damaged {
        "; the manifest is damaged, so stale files cannot be told from edited ones"
    } else {
        ""
    };
    let status = if counts.all_current() && !damaged {
        Status::Pass
    } else {
        Status::Warn
    };
    Check::new(ID, NAME, status, format!("{}{note}", counts.line()))
}

fn model_policy(env: &Env) -> Check {
    use crate::policy_migrate::{PolicyState, read_state};
    const ID: &str = "model-policy";
    const NAME: &str = "Model policy";
    const UNREADABLE: &str = "model-policy.json cannot be read as a policy";
    match read_state(&env.host.policy) {
        PolicyState::Missing => {
            let why = "model-policy.json is not installed (run `codetypera2a init`)";
            Check::new(ID, NAME, Status::Warn, why)
        }
        PolicyState::Invalid | PolicyState::Unreadable => {
            Check::new(ID, NAME, Status::Warn, UNREADABLE)
        }
        PolicyState::PreRelease(plan) | PolicyState::MissingRestrictions(plan) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!(
                "this release has entries your policy lacks ({} restriction(s), {} model entr(ies), {} key(s)); review with `codetypera2a init --policy-migrate`, apply with `codetypera2a {}`. The check-models result is not available to doctor: run `codetypera2a check-models`",
                plan.restrictions.len(),
                plan.new_models.len(),
                plan.auto_added.len(),
                plan.hint()
            ),
        ),
        PolicyState::Current | PolicyState::Edited(_) => Check::new(
            ID,
            NAME,
            Status::Pass,
            "matches the shape of this release; your own differences are kept (run codetypera2a check-models: it flags read-only agents above the cheap tier)",
        ),
    }
}

fn byte_budgets(env: &Env) -> Check {
    const ID: &str = "byte-budgets";
    const NAME: &str = "Agent byte budgets";
    let dir = &env.host.opencode_agents;
    let mut over = Vec::new();
    let mut measured = 0;
    for file in AGENTS.files() {
        let Some(name) = file.path().file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(limit) = budget_of(name) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(dir.join(format!("{name}.md"))) else {
            continue;
        };
        measured += 1;
        if meta.len() > limit as u64 {
            over.push(format!("{name} {} > {limit} bytes", meta.len()));
        }
    }
    if over.is_empty() {
        let ok = format!("{measured} installed agent file(s) within budget");
        return Check::new(ID, NAME, Status::Pass, ok);
    }
    let detail = format!("over budget: {}", over.join(", "));
    Check::new(ID, NAME, Status::Warn, detail)
}

fn default_agent(env: &Env) -> Check {
    const ID: &str = "default-agent";
    const NAME: &str = "Default agent";
    let config = env.host.opencode_root.join("opencode.jsonc");
    match read_json(&config, true) {
        Ok(value) if value["default_agent"].as_str() == Some(DEFAULT_AGENT) => {
            Check::new(ID, NAME, Status::Pass, "opencode opens on the orchestrator")
        }
        Ok(_) => Check::new(
            ID,
            NAME,
            Status::Warn,
            "default_agent is not `orchestrator`: run `codetypera2a init` (without --no-default-agent) or edit the one `default_agent` line in opencode.jsonc",
        ),
        Err(fail) => Check::new(
            ID,
            NAME,
            Status::Warn,
            format!("opencode.jsonc: {}", fail.reason()),
        ),
    }
}

fn missing_commands(dir: &Path) -> Vec<&'static str> {
    SLASH_COMMANDS
        .into_iter()
        .filter(|name| !dir.join(format!("{name}.md")).is_file())
        .collect()
}

fn slash_commands(env: &Env) -> Check {
    const ID: &str = "slash-commands";
    const NAME: &str = "Slash commands";
    let hosts = [
        ("opencode", env.host.opencode_root.join("commands")),
        ("Claude Code", env.host.claude_root.join("commands")),
    ];
    let mut gaps = Vec::new();
    for (label, dir) in &hosts {
        let missing = missing_commands(dir);
        if !missing.is_empty() {
            gaps.push(format!("{label} is missing {}", missing.join(", ")));
        }
    }
    if gaps.is_empty() {
        let ok = "a2a-answer, a2a-continue and a2a-cancel are installed for both hosts";
        return Check::new(ID, NAME, Status::Pass, ok);
    }
    let detail = format!("{} (run `codetypera2a init`)", gaps.join("; "));
    Check::new(ID, NAME, Status::Warn, detail)
}
