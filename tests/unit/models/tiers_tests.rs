use super::*;
use crate::models::config::frontmatter_model;
use std::path::Path;
fn avail(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn recommends_by_role_and_falls_back() {
    let all = avail(&[
        "github-copilot/claude-haiku-5.5",
        "github-copilot/claude-sonnet-5.5",
        "github-copilot/claude-opus-5.5",
        "github-copilot/gpt-6.1-sol",
    ]);
    assert_eq!(
        recommend(Tier::Cheap, &all).as_deref(),
        Some("github-copilot/claude-haiku-5.5")
    );
    assert_eq!(
        recommend(Tier::Balanced, &all).as_deref(),
        Some("github-copilot/claude-sonnet-5.5")
    );
    assert_eq!(
        recommend(Tier::Deep, &all).as_deref(),
        Some("github-copilot/claude-opus-5.5")
    );
    // nothing suitable: no recommendation
    assert_eq!(recommend(Tier::Deep, &avail(&["x/unknown"])), None);
    // a direct provider works too, and GitHub Copilot is preferred when both exist
    let both = avail(&[
        "anthropic/claude-sonnet-5.5",
        "github-copilot/claude-sonnet-5.5",
    ]);
    assert_eq!(
        recommend(Tier::Balanced, &both).as_deref(),
        Some("github-copilot/claude-sonnet-5.5")
    );
    assert_eq!(
        recommend(Tier::Balanced, &avail(&["anthropic/claude-sonnet-5.5"])).as_deref(),
        Some("anthropic/claude-sonnet-5.5")
    );
}

#[test]
fn the_5_6_models_lead_their_tiers_and_5_5_stays_the_fallback() {
    let both = avail(&[
        "github-copilot/claude-sonnet-5.5",
        "github-copilot/claude-sonnet-5.6",
        "github-copilot/claude-opus-5.5",
        "github-copilot/claude-opus-5.6",
    ]);
    assert_eq!(
        recommend(Tier::Balanced, &both).as_deref(),
        Some("github-copilot/claude-sonnet-5.6")
    );
    assert_eq!(
        recommend(Tier::Deep, &both).as_deref(),
        Some("github-copilot/claude-opus-5.6")
    );
    let only_sonnet_5_6 = avail(&["anthropic/claude-sonnet-5.6"]);
    assert_eq!(
        recommend(Tier::Deep, &only_sonnet_5_6).as_deref(),
        Some("anthropic/claude-sonnet-5.6")
    );
    assert_eq!(price("p/claude-sonnet-5.6"), Some((2.0, 10.0)));
    assert_eq!(price("p/claude-opus-5.6"), Some((4.0, 20.0)));
}

const CHEAP_AGENTS: [&str; 6] = [
    "summarizer",
    "doc-lookup",
    "git-historian",
    "test-runner",
    "pr-commenter",
    "brain",
];

#[test]
fn the_tier_table_is_fixed_for_every_agent() {
    let names: Vec<String> = templates().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 22);
    for name in &names {
        let want = if CHEAP_AGENTS.contains(&name.as_str()) {
            Tier::Cheap
        } else {
            Tier::Balanced
        };
        assert_eq!(tier_for(name), Some(want), "{name}");
    }
    assert_eq!(tier_for("someones-own-agent"), None);
    assert_eq!(tier_for(""), None);
    assert_eq!(tier_for("__proto__"), None);
}

#[test]
fn the_agent_tables_are_disjoint() {
    for name in CHEAP_AGENTS {
        assert!(!BALANCED_AGENTS.contains(&name), "{name} is in both tables");
    }
}

#[test]
fn the_price_fallback_picks_by_tier_among_installed_priced_models() {
    let none_preferred = avail(&[
        "x/unpriced",
        "github-copilot/gemini-3.8-flash",
        "github-copilot/claude-haiku-4.5",
        "github-copilot/grok-4.5",
        "github-copilot/claude-sonnet-4.5-unknown",
        "github-copilot/claude-fable-5",
    ]);
    assert_eq!(
        price_fallback(Tier::Cheap, &none_preferred).as_deref(),
        Some("github-copilot/gemini-3.8-flash")
    );
    assert_eq!(
        price_fallback(Tier::Balanced, &none_preferred).as_deref(),
        Some("github-copilot/claude-haiku-4.5")
    );
    assert_eq!(
        price_fallback(Tier::Deep, &none_preferred).as_deref(),
        Some("github-copilot/claude-fable-5")
    );
    assert_eq!(price_fallback(Tier::Cheap, &avail(&["x/unpriced"])), None);
    assert_eq!(price_fallback(Tier::Deep, &[]), None);
}

#[test]
fn price_ties_prefer_github_copilot_then_the_name() {
    let tied = avail(&["z/grok-4.6", "a/grok-4.7", "github-copilot/grok-4.5"]);
    assert_eq!(
        price_fallback(Tier::Cheap, &tied).as_deref(),
        Some("github-copilot/grok-4.5")
    );
    let tied = avail(&["z/grok-4.6", "a/grok-4.7"]);
    assert_eq!(
        price_fallback(Tier::Cheap, &tied).as_deref(),
        Some("a/grok-4.7")
    );
}

#[test]
fn recommend_prefers_the_lists_and_only_then_falls_back_by_price() {
    let listed = avail(&["github-copilot/claude-sonnet-5.5", "x/grok-4.5"]);
    assert_eq!(
        recommend(Tier::Balanced, &listed).as_deref(),
        Some("github-copilot/claude-sonnet-5.5")
    );
    let unlisted = avail(&["x/grok-4.5", "x/kimi-k3"]);
    let got = recommend(Tier::Balanced, &unlisted).unwrap();
    assert!(unlisted.contains(&got), "{got} is not installed");
    assert_eq!(recommend(Tier::Cheap, &avail(&["x/unpriced"])), None);
}

#[test]
fn claude_aliases_follow_the_tiers() {
    assert_eq!(claude_alias(Tier::Cheap), "haiku");
    assert_eq!(claude_alias(Tier::Balanced), "sonnet");
    assert_eq!(claude_alias(Tier::Deep), "opus");
}

fn templates() -> Vec<(String, Option<String>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("agents");
    let mut v: Vec<(String, Option<String>)> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            (
                e.path().file_stem().unwrap().to_string_lossy().into_owned(),
                frontmatter_model(&e.path()),
            )
        })
        .collect();
    v.sort();
    v
}

#[test]
fn every_template_carries_the_recommended_model_of_its_tier() {
    let t = templates();
    assert!(
        t.len() >= 22,
        "expected all agent templates, saw {}",
        t.len()
    );
    for (name, model) in t {
        let tier = tier_for(&name).unwrap_or_else(|| panic!("{name}: no tier in tier_for()"));
        let want = format!("github-copilot/{}", tier.list()[0]);
        assert_eq!(
            model.as_deref(),
            Some(want.as_str()),
            "{name}: template model must be its tier's first choice"
        );
    }
}

#[test]
fn the_shipped_policy_allows_every_template_model_and_keeps_readonly_agents_cheap() {
    let policy = crate::model_guard::load_policy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("model-policy.json"),
    )
    .unwrap();
    let t = templates();
    for (name, model) in &t {
        let m = model.as_deref().unwrap();
        let c = crate::model_guard::check(m, Some(&policy));
        assert!(
            c.ok,
            "{name}: {m} must be allowed by the shipped policy: {:?}",
            c.reason
        );
        assert_eq!(
            policy.agent_defaults.get(name).map(String::as_str),
            Some(m),
            "{name}: agentDefaults must match the template"
        );
    }
    for name in &policy.read_only_agents {
        if let Some((_, Some(m))) = t.iter().find(|(n, _)| n == name) {
            assert_eq!(
                crate::model_guard::check(m, Some(&policy)).tier.as_deref(),
                Some("cheap"),
                "{name} is listed read-only, so it must use a cheap model"
            );
        }
    }
}
