use super::*;

const P: &str = "github-copilot/";
fn m(s: &str) -> String {
    format!("{P}{s}")
}
fn repo_policy() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("model-policy.json")
}
fn chk(model: &str) -> Check {
    check(model, Some(&load_policy(&repo_policy()).unwrap()))
}
fn quiet(_: &str) {}

#[test]
fn ollama_models_are_the_cheap_tier_even_without_an_allowlist_entry() {
    for model in [
        "ollama/qwen3.8:27b-mtp-q4_K_M",
        "ollama-100-99-194-92/gemma4:26b",
    ] {
        let c = chk(model);
        assert!(c.ok, "{model}: {:?}", c.reason);
        assert_eq!(c.tier.as_deref(), Some("cheap"), "{model}");
    }
    assert!(!chk("ollamafake/x").ok, "only the two provider prefixes");
}
fn r(
    agent: &str,
    env: &[(&str, String)],
    table: Option<HashMap<String, String>>,
) -> Result<Resolved, String> {
    resolve_model(
        agent,
        ResolveOpts {
            env: Some(
                env.iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
            ),
            table: Some(table.unwrap_or_default()),
            policy_path: Some(repo_policy()),
            log: Some(&quiet),
            ..Default::default()
        },
    )
}

#[test]
fn denies_and_allows() {
    // not on the allowlist (unknown or pricey on purpose), or not even a valid model string
    let deny = [
        m("claude-fable-5.1"),
        m("gpt-6-astra"),
        m("gpt-5.6-sol"),
        m("gemini-4-argon"),
        m("gpt-9-foo"),
        m("claude-haiku-5.5; rm -rf /"),
        "../x".into(),
        "a b".into(),
        "$(id)".into(),
        "".into(),
        "noslash".into(),
    ];
    for d in &deny {
        assert!(!chk(d).ok, "should deny: {d:?}");
    }
    // every default the agent templates use, and the other models the screen can recommend
    let allow = [
        m("claude-haiku-5.5"),
        m("claude-haiku-4.5"),
        m("gpt-6-luna"),
        m("gpt-5.6-luna"),
        m("mai-code-1.1-flash"),
        m("gpt-5.4-mini"),
        m("gemini-3.7-flash"),
        m("gemini-3.8-flash"),
        m("claude-sonnet-5"),
        m("claude-sonnet-5.5"),
        m("claude-sonnet-5.6"),
        m("gpt-5.6-terra"),
        m("gpt-6.1-sol"),
        m("gpt-6-sol"),
        m("gpt-5.3-codex"),
        m("claude-opus-5.5"),
        m("claude-opus-5.6"),
        m("claude-opus-5"),
        "GITHUB-COPILOT/CLAUDE-OPUS-5".to_lowercase(),
        m("claude-haiku-5.5#high"),
    ];
    for a in &allow {
        assert!(chk(a).ok, "should allow: {a}");
    }
    assert_eq!(chk(&m("claude-haiku-5.5")).tier.as_deref(), Some("cheap"));
    assert_eq!(chk(&m("claude-sonnet-5.5")).tier.as_deref(), Some("sonnet"));
    assert_eq!(chk(&m("claude-opus-5.5")).tier.as_deref(), Some("deep"));
    assert_eq!(chk(&m("claude-sonnet-5.6")).tier.as_deref(), Some("sonnet"));
    assert_eq!(chk(&m("claude-opus-5.6")).tier.as_deref(), Some("deep"));
    assert!(chk(&m("gpt-9-foo")).reason.unwrap().contains("unknown"));
}

#[test]
fn deny_patterns_and_blocked_still_work() {
    let policy: Policy = serde_json::from_str(
        r#"{"default":"p/ok","allow":{"p/ok":"cheap","p/opus-x":"deep","p/held":"cheap"},"denyPatterns":["opus"],"blocked":["p/held"]}"#,
    )
    .unwrap();
    assert!(check("p/ok", Some(&policy)).ok);
    assert!(
        check("P/OPUS-X", Some(&policy))
            .reason
            .unwrap()
            .contains("denied by pattern")
    );
    assert!(
        check("p/held", Some(&policy))
            .reason
            .unwrap()
            .contains("blocked")
    );
}

#[test]
fn resolves_in_order() {
    assert_eq!(
        r("summarizer", &[], None).unwrap().model,
        m("claude-haiku-5.5")
    );
    assert_eq!(r("summarizer", &[], None).unwrap().source, "table");
    assert_eq!(
        r("code-debugger", &[], None).unwrap().model,
        m("claude-sonnet-5.6")
    );
    let n = r("nobody-agent", &[], None).unwrap();
    assert_eq!(
        (n.model.as_str(), n.source),
        (m("claude-sonnet-5.6").as_str(), "default")
    );
    let env = [("OC_MODEL", m("claude-haiku-4.5"))];
    let e = r("nobody-agent", &env, None).unwrap();
    assert_eq!(
        (e.model.as_str(), e.source),
        (m("claude-haiku-4.5").as_str(), "env")
    );
    assert_eq!(
        r("summarizer", &[("OC_MODEL", m("claude-sonnet-5"))], None)
            .unwrap()
            .model,
        m("claude-haiku-5.5")
    );
    let force = [
        ("OC_MODEL", m("claude-haiku-4.5")),
        ("OC_MODEL_FORCE", "1".into()),
    ];
    assert_eq!(r("summarizer", &force, None).unwrap().source, "env-force");
    let bad = [("OC_MODEL", m("gpt-9-foo")), ("OC_MODEL_FORCE", "1".into())];
    let d = r("summarizer", &bad, None).unwrap();
    assert_eq!(d.model, m("claude-haiku-5.5"));
    assert!(d.denied.unwrap().contains("gpt-9-foo"));
    assert_eq!(
        r("brain", &[("OC_MODEL", "github-copilot/x;y".into())], None)
            .unwrap()
            .model,
        m("claude-haiku-5.5")
    );
    let t = |v: String| Some(HashMap::from([("summarizer".to_string(), v)]));
    assert_eq!(
        r("summarizer", &[], t(m("gpt-9-foo"))).unwrap().model,
        m("claude-haiku-5.5")
    );
    assert_eq!(
        r("summarizer", &[], t(m("claude-haiku-4.5")))
            .unwrap()
            .model,
        m("claude-haiku-4.5")
    );
    assert!(
        r("bad agent;x", &[], None)
            .unwrap_err()
            .contains("agent name")
    );
}

#[test]
fn fails_open_without_policy() {
    let res = resolve_model(
        "brain",
        ResolveOpts {
            env: Some(HashMap::new()),
            policy_path: Some("/nonexistent/policy.json".into()),
            log: Some(&quiet),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (res.model.as_str(), res.source),
        (m("claude-sonnet-5.6").as_str(), "default-nopolicy")
    );
}

#[test]
fn splits_and_strips() {
    assert_eq!(
        split_model(&m("claude-haiku-5.5")),
        Split {
            provider_id: "github-copilot".into(),
            id: "claude-haiku-5.5".into()
        }
    );
    assert_eq!(split_model("a/b/c").id, "b/c");
    let v: serde_json::Value = serde_json::from_str(&strip_jsonc(
        "{\"a\": \"x//y\", // c\n \"b\": [1,/* k */2,],}",
    ))
    .unwrap();
    assert_eq!(v["a"], "x//y");
    assert_eq!(v["b"][1], 2);
}
