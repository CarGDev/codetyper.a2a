/// Preference lists, best first; the first one opencode has wins. Model ids, without the provider.
const CHEAP: &[&str] = &[
    "claude-haiku-5.5",
    "gpt-6-luna",
    "gpt-5.6-luna",
    "claude-haiku-4.5",
    "gpt-5.4-nano",
    "mai-code-1.1-flash",
];
const BALANCED: &[&str] = &[
    "claude-sonnet-5.6",
    "claude-sonnet-5.5",
    "claude-sonnet-5",
    "gpt-5.6-terra",
    "claude-sonnet-4.6",
];
const DEEP: &[&str] = &[
    "claude-opus-5.6",
    "claude-opus-5.5",
    "gpt-6.1-sol",
    "claude-opus-5",
    "claude-sonnet-5.6",
    "claude-sonnet-5.5",
    "claude-sonnet-5",
];
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tier {
    Cheap,
    Balanced,
    Deep,
}

impl Tier {
    fn list(self) -> &'static [&'static str] {
        match self {
            Tier::Cheap => CHEAP,
            Tier::Balanced => BALANCED,
            Tier::Deep => DEEP,
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Tier::Cheap => {
                "light work (routing, running commands, summaries, lookups): fast and cheap"
            }
            Tier::Balanced => "everyday coding and agentic work: capable without the top price",
            Tier::Deep => "design and long-horizon reasoning: worth the strongest model",
        }
    }
}

/// Agents that only route, run commands, summarise or look things up.
const CHEAP_AGENTS: &[&str] = &[
    "summarizer",
    "doc-lookup",
    "git-historian",
    "test-runner",
    "pr-commenter",
    "brain",
];

/// Every other shipped agent. Deep is never a default: it is opt-in.
const BALANCED_AGENTS: &[&str] = &[
    "orchestrator",
    "plan",
    "build",
    "architect",
    "mentor",
    "code-debugger",
    "code-reviewer",
    "pr-reviewer",
    "security-scanner",
    "owasp-guardian",
    "test-case-generator",
    "react-frontend-expert",
    "typescript-mcp-expert",
    "api-design-architect",
    "software-architecture-expert",
    "playwright-tester",
];

/// The default tier of a shipped agent; `None` for any other name.
pub fn tier_for(agent: &str) -> Option<Tier> {
    [
        (CHEAP_AGENTS, Tier::Cheap),
        (BALANCED_AGENTS, Tier::Balanced),
    ]
    .into_iter()
    .find(|(names, _)| names.contains(&agent))
    .map(|(_, tier)| tier)
}

/// Deep for an agent the user put on the deep list, else its default tier.
pub fn effective_tier(agent: &str, deep: &super::deep::DeepList) -> Option<Tier> {
    if deep.contains(agent) {
        return Some(Tier::Deep);
    }
    tier_for(agent)
}

/// The Claude Code model name of a tier.
pub fn claude_alias(tier: Tier) -> &'static str {
    match tier {
        Tier::Cheap => "haiku",
        Tier::Balanced => "sonnet",
        Tier::Deep => "opus",
    }
}

/// `provider/model#variant` -> `model` (what the preference lists use).
fn model_id(full: &str) -> &str {
    let base = full.split('#').next().unwrap_or(full);
    base.split_once('/').map(|(_, m)| m).unwrap_or(base)
}

/// The best model of `tier` that `available` (`provider/model` strings) contains; GitHub Copilot first.
pub fn recommend(tier: Tier, available: &[String]) -> Option<String> {
    for id in tier.list() {
        let hits: Vec<&String> = available.iter().filter(|m| model_id(m) == *id).collect();
        if let Some(m) = hits
            .iter()
            .find(|m| m.starts_with(COPILOT_PREFIX))
            .or_else(|| hits.first())
        {
            return Some((*m).clone());
        }
    }
    price_fallback(tier, available)
}

const COPILOT_PREFIX: &str = "github-copilot/";

/// When no preferred model is installed: pick among the installed models that have a known price.
/// Cheap is the cheapest, Balanced the lower median, Deep the most expensive. Equal prices go to
/// GitHub Copilot first, then to the name, so the result is stable and always one of `available`.
fn price_fallback(tier: Tier, available: &[String]) -> Option<String> {
    let mut priced: Vec<(f64, &String)> = available
        .iter()
        .filter_map(|m| price(m).map(|(input, output)| (input + output, m)))
        .collect();
    priced.sort_by(|(a_cost, a), (b_cost, b)| {
        a_cost
            .total_cmp(b_cost)
            .then_with(|| {
                b.starts_with(COPILOT_PREFIX)
                    .cmp(&a.starts_with(COPILOT_PREFIX))
            })
            .then_with(|| a.cmp(b))
    });
    let highest = priced.last()?.0;
    let index = match tier {
        Tier::Cheap => 0,
        Tier::Balanced => (priced.len() - 1) / 2,
        Tier::Deep => priced.iter().position(|(cost, _)| *cost == highest)?,
    };
    priced.get(index).map(|(_, model)| (*model).clone())
}

/// Published GitHub Copilot token prices, USD per 1M tokens input/output (docs.github.com, 2026-10). The
/// Claude 5.6 entries use Anthropic's launch prices (2026-12, unchanged from 5.5) until GitHub publishes its own.
pub fn price_hint(model: &str) -> &'static str {
    match model_id(model) {
        "claude-haiku-5.5" | "gpt-6-luna" => "$0.10 / $0.50",
        "gpt-5.6-luna" | "mai-code-1.1-flash" => "$0.20 / $1.20",
        "gpt-5.4-nano" => "$0.20 / $1.25",
        "gemini-3.8-flash" => "$0.75 / $3.75",
        "claude-haiku-4.5" => "$1 / $5",
        "gpt-5.3-codex" => "$1.75 / $14",
        "claude-sonnet-5" | "claude-sonnet-5.5" | "claude-sonnet-5.6" | "gpt-6-sol"
        | "gpt-6.1-sol" | "gemini-4-argon" => "$2 / $10",
        "gpt-5.6-terra" => "$2 / $12",
        "grok-4.5" | "grok-4.6" | "grok-4.7" => "$2 / $6",
        "claude-sonnet-4.6" | "kimi-k3" => "$3 / $15",
        "claude-opus-5.5" | "claude-opus-5.6" | "gpt-5.6-sol" => "$4 / $20",
        "claude-opus-4.8" | "claude-opus-5" => "$5 / $25",
        "claude-fable-5" | "claude-fable-5.1" | "gpt-6-astra" => "$10 / $50",
        _ => "",
    }
}

/// `price_hint` as numbers: USD per 1M tokens, (input, output). None for unpriced models.
pub fn price(model: &str) -> Option<(f64, f64)> {
    let (i, o) = price_hint(model).split_once('/')?;
    let n = |t: &str| t.trim().trim_start_matches('$').parse::<f64>().ok();
    Some((n(i)?, n(o)?))
}

#[cfg(test)]
#[path = "../../tests/unit/models/tiers_tests.rs"]
mod tests;
