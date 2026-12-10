//! Plain `init`, `--force` and `--md-only` bring every shipped file to this release: a differing file is first copied
//! to `<file>.bak-<UTC>`, chosen models stay, files we do not ship are never touched. Temporary HOME only.
mod common;

use common::Sandbox;
use std::path::Path;

const CHOSEN: &str = "claude-agent/claude-sonnet-5";

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// The contents of every `<file>.bak-<UTC>` next to `path`.
fn backups(path: &Path) -> Vec<String> {
    let prefix = format!("{}.bak-", path.file_name().unwrap().to_str().unwrap());
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| read(&e.path()))
        .collect()
}

fn with_model(path: &Path, model: &str) -> String {
    let text = read(path);
    let line = text.lines().find(|l| l.starts_with("model:")).unwrap();
    text.replacen(line, &format!("model: {model}"), 1)
}

fn run(sandbox: &Sandbox, args: &[&str]) -> String {
    let out = sandbox.init("c", args);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}");
    text
}

#[test]
fn init_force_and_md_only_refresh_shipped_files_and_keep_the_chosen_models() {
    for (case, flag) in
        ["plain", "force", "md-only"]
            .into_iter()
            .zip([None, Some("--force"), Some("--md-only")])
    {
        let sandbox = Sandbox::new(&format!("refresh-{case}"), true, false);
        run(&sandbox, &["--opencode", "--claude"]);
        let (oc, cl) = (
            sandbox.root.join("c/opencode"),
            sandbox.root.join("c/claude"),
        );
        let agent = oc.join("agents/build.md");
        let claude_agent = cl.join("agents/build.md");
        let command = oc.join("commands/plan-new.md");
        let release = read(&command);
        let chosen = with_model(&agent, CHOSEN);
        let claude_chosen = with_model(&claude_agent, "haiku");
        std::fs::write(&agent, format!("{chosen}my edit\n")).unwrap();
        std::fs::write(&claude_agent, format!("{claude_chosen}my edit\n")).unwrap();
        std::fs::write(&command, "mine").unwrap();
        let own = oc.join("agents/mine.md");
        std::fs::write(&own, "not shipped").unwrap();

        let args: Vec<&str> = ["--opencode", "--claude"].into_iter().chain(flag).collect();
        let text = run(&sandbox, &args);

        assert_eq!(read(&agent), chosen, "{case}");
        assert_eq!(read(&claude_agent), claude_chosen, "{case}");
        assert_eq!(read(&command), release, "{case}");
        assert_eq!(backups(&command), ["mine"], "{case}");
        assert_eq!(backups(&agent), [format!("{chosen}my edit\n")], "{case}");
        assert_eq!(backups(&claude_agent).len(), 1, "{case}");
        assert_eq!(read(&own), "not shipped", "{case}");
        assert!(
            text.contains("replaced") && text.contains("plan-new.md"),
            "{text}"
        );

        run(&sandbox, &args);
        assert_eq!(read(&claude_agent), claude_chosen, "{case}: second run");
        assert_eq!(backups(&agent).len(), 1, "{case}: second run");
    }
}

#[test]
fn diff_agrees_that_a_model_chosen_only_in_the_agent_file_stays() {
    let sandbox = Sandbox::new("refresh-diff", true, false);
    run(&sandbox, &["--opencode", "--claude"]);
    let agent = sandbox.root.join("c/opencode/agents/build.md");
    std::fs::write(&agent, with_model(&agent, CHOSEN)).unwrap();
    let claude_agent = sandbox.root.join("c/claude/agents/build.md");
    std::fs::write(&claude_agent, with_model(&claude_agent, "haiku")).unwrap();
    for extra in [None, Some("--force")] {
        let args: Vec<&str> = ["--diff", "--opencode", "--claude"]
            .into_iter()
            .chain(extra)
            .collect();
        let text = run(&sandbox, &args);
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.ends_with("agents/build.md"))
            .collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines.iter().all(|l| l.contains("unchanged")), "{text}");
    }
}
