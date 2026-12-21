use super::*;
use crate::models::tui::build_rows;
fn avail(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn an_override_naming_a_missing_model_is_reported_by_agent() {
    let overrides = BTreeMap::from([
        ("build".to_string(), "x/gone#max".to_string()),
        ("brain".to_string(), "x/here".to_string()),
        ("plan".to_string(), "y/gone".to_string()),
    ]);
    let stale = stale_overrides(&overrides, &avail(&["x/here"]));
    assert_eq!(stale, vec!["build (x/gone#max)", "plan (y/gone)"]);
    assert!(stale_overrides(&BTreeMap::new(), &avail(&["x/here"])).is_empty());
}

#[test]
fn the_model_line_can_be_cleared() {
    let text = "---\ndescription: x\nmodel: a/b\nmode: subagent\n---\nbody model: keep\n";
    assert_eq!(
        clear_frontmatter_model(text).as_deref(),
        Some("---\ndescription: x\nmode: subagent\n---\nbody model: keep\n")
    );
    assert_eq!(
        clear_frontmatter_model("---\ndescription: x\n---\nb\n"),
        None
    );
    assert_eq!(clear_frontmatter_model("no frontmatter"), None);
}

fn repair_dir(tag: &str, agents: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-repair-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    for (name, model) in agents {
        let text = format!("---\ndescription: d\nmodel: {model}\n---\nbody\n");
        std::fs::write(dir.join("agents").join(format!("{name}.md")), text).unwrap();
    }
    dir
}

fn model_of(dir: &Path, name: &str) -> Option<String> {
    frontmatter_model(&dir.join("agents").join(format!("{name}.md")))
}

#[test]
fn an_uninstalled_model_is_replaced_by_the_recommendation_or_cleared() {
    let dir = repair_dir(
        "set",
        &[
            ("build", "github-copilot/claude-sonnet-5.5"),
            ("brain", "github-copilot/claude-haiku-5.5"),
            ("plan", "github-copilot/claude-sonnet-5.5"),
            ("my-own-agent", "github-copilot/claude-sonnet-5.5"),
        ],
    );
    let installed = avail(&["x/gpt-6-luna", "x/grok-4.5", "x/kimi-k3"]);
    let lines = repair_unavailable(&dir, &installed, &BTreeMap::new(), &DeepList::default());
    assert_eq!(model_of(&dir, "brain").as_deref(), Some("x/gpt-6-luna"));
    let build = model_of(&dir, "build").unwrap();
    assert!(installed.contains(&build), "{build}");
    assert_eq!(
        model_of(&dir, "my-own-agent").as_deref(),
        Some("github-copilot/claude-sonnet-5.5"),
        "an agent without a tier is not ours to change"
    );
    assert!(lines.iter().any(|l| l.starts_with("brain: ")), "{lines:?}");
    assert!(
        lines.iter().all(|l| !l.contains("my-own-agent")),
        "{lines:?}"
    );
    let cleared = repair_unavailable(
        &dir,
        &avail(&["x/unpriced"]),
        &BTreeMap::new(),
        &DeepList::default(),
    );
    assert_eq!(model_of(&dir, "plan"), None);
    assert!(
        cleared.iter().any(|l| l.ends_with("-> default")),
        "{cleared:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn installed_models_and_installed_overrides_are_kept() {
    let dir = repair_dir(
        "keep",
        &[
            ("build", "github-copilot/claude-sonnet-5.5"),
            ("brain", "x/mine#max"),
        ],
    );
    let installed = avail(&["github-copilot/claude-sonnet-5.5", "x/mine"]);
    let overrides = BTreeMap::from([("brain".to_string(), "x/mine".to_string())]);
    assert!(repair_unavailable(&dir, &installed, &overrides, &DeepList::default()).is_empty());
    assert_eq!(
        model_of(&dir, "build").as_deref(),
        Some("github-copilot/claude-sonnet-5.5")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn agent_names_follow_the_name_rule() {
    let long = "a".repeat(64);
    let longest = "a".repeat(63);
    for ok in ["build", "a", "0day", "git-historian", longest.as_str()] {
        assert!(is_agent_name(ok), "{ok}");
    }
    for bad in [
        "",
        "Build",
        "-x",
        "a_b",
        "../x",
        "a.b",
        "a b",
        "__proto__",
        long.as_str(),
    ] {
        assert!(!is_agent_name(bad), "{bad}");
    }
}

#[test]
fn only_valid_agent_names_in_regular_files_are_written() {
    let dir = repair_dir("names", &[("build", "github-copilot/x")]);
    let agents = dir.join("agents");
    std::fs::write(agents.join("..bad.md"), "---\nmodel: a/b\n---\n").unwrap();
    let outside = dir.join("outside.md");
    std::fs::write(&outside, "---\nmodel: github-copilot/x\n---\n").unwrap();
    std::os::unix::fs::symlink(&outside, agents.join("brain.md")).unwrap();
    repair_unavailable(
        &dir,
        &avail(&["x/gpt-6-luna"]),
        &BTreeMap::new(),
        &DeepList::default(),
    );
    assert_eq!(model_of(&dir, "build").as_deref(), Some("x/gpt-6-luna"));
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "---\nmodel: github-copilot/x\n---\n",
        "a symlinked agent file is left alone"
    );
    assert_eq!(model_of(&dir, "..bad").as_deref(), Some("a/b"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn frontmatter_model_is_replaced_in_place() {
    let text = "---\ndescription: x\nmodel: github-copilot/claude-sonnet-5.5\nmode: subagent\n---\nbody model: keep\n";
    let out = set_frontmatter_model(text, "openai/gpt-5.6-luna#max").unwrap();
    assert_eq!(
        out,
        "---\ndescription: x\nmodel: openai/gpt-5.6-luna\nmode: subagent\n---\nbody model: keep\n"
    );
    assert_eq!(set_frontmatter_model(&out, "openai/gpt-5.6-luna"), None);
    assert_eq!(set_frontmatter_model("no frontmatter", "a/b"), None);
}

#[test]
fn config_changes_are_merged_not_replaced() {
    let mut cfg = json!({"model":"x/y","agents":{"mentor":{"model":"a/b","temperature":0.2},"plan":{"description":"d"}}});
    let mut ch = BTreeMap::new();
    ch.insert("mentor".to_string(), None); // remove model, keep temperature
    ch.insert(
        "plan".to_string(),
        Some("github-copilot/claude-sonnet-5.5".to_string()),
    );
    ch.insert(
        "brain".to_string(),
        Some("github-copilot/claude-haiku-5.5#high".to_string()),
    );
    apply_models(&mut cfg, &ch);
    assert_eq!(cfg["model"], "x/y");
    assert_eq!(cfg["agents"]["mentor"], json!({"temperature":0.2}));
    assert_eq!(
        cfg["agents"]["plan"],
        json!({"description":"d","model":"github-copilot/claude-sonnet-5.5"})
    );
    assert_eq!(
        cfg["agents"]["brain"]["model"],
        "github-copilot/claude-haiku-5.5#high"
    );
    assert_eq!(
        current_models(&cfg).get("brain").map(String::as_str),
        Some("github-copilot/claude-haiku-5.5#high")
    );
    // removing the last field removes the entry, and an empty table is dropped
    let mut only = json!({"agents":{"a":{"model":"x/y"}}});
    apply_models(&mut only, &BTreeMap::from([("a".to_string(), None)]));
    assert!(only.get("agents").is_none());
    // a v1 `agent` table is kept as is
    let mut v1 = json!({"agent":{"plan":{"model":"p/m"}}});
    apply_models(
        &mut v1,
        &BTreeMap::from([("brain".to_string(), Some("p/n".to_string()))]),
    );
    assert_eq!(v1["agent"]["brain"]["model"], "p/n");
    assert!(v1.get("agents").is_none());
}

#[test]
fn current_model_comes_from_the_agent_file_unless_the_config_overrides_it() {
    let models = avail(&[
        "github-copilot/claude-haiku-5.5",
        "github-copilot/claude-sonnet-5.5",
    ]);
    let agents = vec![
        (
            "brain".to_string(),
            "".to_string(),
            Some("github-copilot/claude-haiku-5.5".to_string()),
        ),
        (
            "plan".to_string(),
            "".to_string(),
            Some("github-copilot/claude-opus-5.5".to_string()),
        ), // not available here
        (
            "mentor".to_string(),
            "".to_string(),
            Some("github-copilot/claude-haiku-5.5".to_string()),
        ),
    ];
    let cfg = BTreeMap::from([(
        "mentor".to_string(),
        "github-copilot/claude-sonnet-5.5#high".to_string(),
    )]);
    let rows = build_rows(agents, &cfg, &models, &DeepList::default());
    let by = |n: &str| rows.iter().find(|r| r.agent == n).unwrap();
    assert_eq!(
        by("brain").current.as_deref(),
        Some("github-copilot/claude-haiku-5.5")
    );
    assert!(!by("brain").unavailable);
    assert!(
        by("plan").unavailable,
        "a model this opencode lacks is flagged"
    );
    assert_eq!(
        by("mentor").current.as_deref(),
        Some("github-copilot/claude-sonnet-5.5#high"),
        "config wins"
    );
    assert!(
        !by("mentor").unavailable,
        "a #variant does not make it unavailable"
    );
}
