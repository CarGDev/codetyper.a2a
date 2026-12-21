use super::*;

fn agent(name: &str, i: Option<i64>, o: Option<i64>, cost: Option<f64>) -> AgentStats {
    AgentStats {
        agent: name.into(),
        tokens_in: i,
        tokens_out: o,
        cost_usd: cost,
        ..Default::default()
    }
}

#[test]
fn agents_are_listed_from_most_tokens_to_least() {
    let out = render(
        &[
            agent("small", Some(10), Some(1), None),
            agent("big", Some(1_000_000), Some(5), Some(1.0)),
            AgentStats {
                agent: "none".into(),
                received: 1,
                ..Default::default()
            },
        ],
        false,
    );
    let (big, small, none) = (
        out.find("big").unwrap(),
        out.find("small").unwrap(),
        out.find("none").unwrap(),
    );
    assert!(big < small && small < none, "{out}");
}

#[test]
fn durations_use_the_largest_unit() {
    assert_eq!(duration(850), "850ms");
    assert_eq!(duration(12_300), "12.3s");
    assert_eq!(duration(226_300), "3m 46s");
    assert_eq!(duration(10_180_400), "2h 49m");
    assert_eq!(duration(14_371_200 * 10), "1d 15h");
}

#[test]
fn unknown_values_are_blank_not_na() {
    let out = render(
        &[AgentStats {
            agent: "mentor".into(),
            received: 2,
            completed: 1,
            ..Default::default()
        }],
        false,
    );
    assert!(out.contains("mentor") && !out.contains("n/a"), "{out}");
}

#[test]
fn the_biggest_agent_has_a_full_bar_and_the_total_sums_up() {
    let out = render(
        &[
            agent("a", Some(1_500_000), Some(2_000), Some(0.6)),
            agent("b", Some(500), Some(100), None),
        ],
        false,
    );
    assert!(out.contains(&"█".repeat(BAR)), "{out}");
    assert!(
        out.contains("1.5M/2.0k") && out.contains("500/100") && out.contains("~$0.6000"),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("total") && l.contains("1.5M/2.1k")),
        "{out}"
    );
}

#[test]
fn colour_is_only_added_when_asked_for() {
    let s = [agent("a", Some(10), Some(1), Some(0.1))];
    assert!(!render(&s, false).contains('\x1b'));
    assert!(render(&s, true).contains("\x1b["));
}

#[test]
fn an_unpriced_total_is_zero_not_negative_zero() {
    let out = render(&[agent("a", Some(10), Some(1), None)], false);
    assert!(out.contains("~$0.0000") && !out.contains("-0.0"), "{out}");
}

fn model(name: &str, i: i64, o: i64, cost: Option<f64>) -> ModelStats {
    ModelStats {
        source: "opencode".into(),
        model: name.into(),
        tokens_in: i,
        tokens_out: o,
        cost_usd: cost,
        turns: 2,
        tasks: 1,
        agents: 1,
        cache_read: 0,
        cache_write: 0,
    }
}

fn claude(name: &str, i: i64, o: i64) -> ModelStats {
    ModelStats {
        source: "claude-code".into(),
        ..model(name, i, o, None)
    }
}

/// The table without its title line: what `oc stats --model` printed before the split by source.
fn without_title(out: &str) -> &str {
    out.split_once('\n').unwrap().1
}

#[test]
fn each_source_gets_its_own_titled_table_with_its_own_total_and_footnote() {
    let sonnet = ModelStats {
        cache_read: 80_400_000,
        cache_write: 2_000_000,
        ..claude("claude-sonnet-5-5", 9_000, 100)
    };
    let out = render_models(
        &[
            sonnet,
            model("big", 1_500_000, 2_000, Some(0.6)),
            model("small", 10, 1, None),
        ],
        false,
    );
    let (oc, cc) = (
        out.find("opencode\n").unwrap(),
        out.find("claude code\n").unwrap(),
    );
    assert!(oc < cc && out.starts_with("opencode\n"), "{out}");
    let totals: Vec<&str> = out.lines().filter(|l| l.starts_with("total")).collect();
    assert!(
        totals.len() == 2 && totals[0].contains("1.5M/2.0k") && totals[1].contains("80.4M/2.0M"),
        "{out}"
    );
    assert!(
        totals[1].contains("9.0k") && totals[1].contains("100"),
        "in and out are their own columns: {out}"
    );
    assert!(
        out[..cc].contains("opencode's figure") && !out[..cc].contains("cache r/w"),
        "{out}"
    );
    assert!(
        out[cc..].contains("cached tokens are listed apart")
            && !out[cc..].contains("opencode's figure"),
        "{out}"
    );
    let header = out[cc..]
        .lines()
        .nth(1)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    assert_eq!(
        header,
        [
            "model", "in", "out", "cache", "r/w", "share", "cost", "turns", "sessions"
        ],
        "{out}"
    );
    assert!(
        !out[..cc].contains("claude-sonnet-5-5") && !out[cc..].contains("big"),
        "{out}"
    );
}

#[test]
fn the_opencode_table_is_what_the_single_table_used_to_be() {
    let rows = [
        model("small", 10, 1, None),
        model("big", 1_500_000, 2_000, Some(0.6)),
    ];
    let with_claude = render_models(
        &[rows[0].clone(), rows[1].clone(), claude("c", 5, 5)],
        false,
    );
    let alone = render_models(&rows, false);
    let table = without_title(&alone);
    assert!(
        table.starts_with("model") && table.ends_with("published price table\n"),
        "{alone}"
    );
    assert!(
        without_title(&with_claude).starts_with(table),
        "{with_claude}"
    );
}

#[test]
fn an_empty_source_is_skipped_and_only_claude_usage_prints_only_its_table() {
    let out = render_models(&[claude("c", 5, 5)], false);
    assert!(
        out.starts_with("claude code\n") && !out.contains("opencode") && !out.contains("no usage"),
        "{out}"
    );
}

#[test]
fn models_are_listed_from_most_tokens_to_least_with_a_total() {
    let out = render_models(
        &[
            model("small", 10, 1, None),
            model("big", 1_500_000, 2_000, Some(0.6)),
            model("unknown", 5, 0, None),
        ],
        false,
    );
    let (big, small, unknown) = (
        out.find("big").unwrap(),
        out.find("small").unwrap(),
        out.find("unknown").unwrap(),
    );
    assert!(big < small && small < unknown, "{out}");
    assert!(
        out.contains(&"█".repeat(BAR)) && out.contains("~$0.6000"),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("total") && l.contains("1.5M/2.0k")),
        "{out}"
    );
}

#[test]
fn a_long_model_name_is_not_cut_and_columns_still_line_up() {
    let long = "github-copilot/claude-sonnet-5.5-with-a-very-long-suffix";
    let out = render_models(&[model(long, 100, 10, None), model("a", 1, 1, None)], false);
    assert!(out.contains(long), "{out}");
    let col: Vec<_> = out
        .lines()
        .filter_map(|l| l.chars().position(|c| c == '█'))
        .collect();
    assert!(col.len() == 2 && col[0] == col[1], "{out}");
}

#[test]
fn models_without_usage_say_so() {
    let out = render_models(&[], false);
    assert!(
        out.starts_with("model") && out.contains("no usage recorded yet") && !out.contains("total"),
        "{out}"
    );
}

#[test]
fn model_colour_is_only_added_when_asked_for() {
    let s = [model("a", 10, 1, Some(0.1))];
    assert!(!render_models(&s, false).contains('\x1b'));
    assert!(render_models(&s, true).contains("\x1b["));
}
