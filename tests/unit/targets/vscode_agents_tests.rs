use super::*;
use crate::cli::AGENTS;
use crate::targets::allow::{Format, exact_ids};

const RULES_START: &str = "<!-- engineering-rules:start";
const RULES_END: &str = "<!-- engineering-rules:end -->";

fn templates() -> Vec<(String, String)> {
    AGENTS
        .files()
        .map(|f| {
            let name = f.path().file_stem().unwrap().to_string_lossy().into_owned();
            (name, String::from_utf8(f.contents().to_vec()).unwrap())
        })
        .collect()
}

fn front_and_body(text: &str) -> (&str, &str) {
    text.strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
        .expect("front matter")
}

fn rules_block(text: &str) -> Option<&str> {
    let from = text.find(RULES_START)?;
    let to = text.find(RULES_END)? + RULES_END.len();
    Some(&text[from..to])
}

#[test]
fn every_template_becomes_one_agent_file_with_the_documented_fields_only() {
    let all = templates();
    assert!(all.len() >= 20, "{}", all.len());
    for (name, raw) in &all {
        let file = agent_file(name, raw).unwrap_or_else(|| panic!("{name}: no output"));
        assert_eq!(
            file.rel,
            std::path::Path::new(&format!(".github/agents/{name}.agent.md"))
        );
        let (front, body) = front_and_body(&file.contents);
        let keys: Vec<&str> = front
            .lines()
            .filter_map(|l| l.split_once(':'))
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, ["name", "description", "tools"], "{name}");
        assert!(front.starts_with(&format!("name: {name}\n")));
        assert!(!file.contents.contains("handoffs"), "{name}");
        assert!(!file.contents.contains("\nmodel:"), "{name}");
        assert!(body.trim().len() > 200, "{name}: body is empty");
    }
}

#[test]
fn the_tools_line_has_the_exact_hub_ids_and_no_wildcard() {
    for (name, raw) in templates() {
        let file = agent_file(&name, &raw).unwrap();
        let (front, _) = front_and_body(&file.contents);
        let line = front.lines().find(|l| l.starts_with("tools:")).unwrap();
        assert!(!line.contains('*'), "{name}: {line}");
        for id in exact_ids(Format::Vscode) {
            assert!(line.contains(&id), "{name} lacks {id}");
        }
    }
}

#[test]
fn only_read_only_tools_are_mapped_and_never_edit_shell_or_web() {
    let raw = "---\ndescription: d\ntools:\n  read: true\n  grep: true\n  glob: true\n  edit: true\n  write: true\n  bash: true\n  webfetch: true\n  task: true\n---\nBody body body.\n";
    let file = agent_file("x", raw).unwrap();
    let line = file
        .contents
        .lines()
        .find(|l| l.starts_with("tools:"))
        .unwrap()
        .to_string();
    assert!(line.starts_with("tools: [read, search, a2a/"), "{line}");
    let listed: Vec<&str> = line
        .trim_start_matches("tools: [")
        .trim_end_matches(']')
        .split(", ")
        .collect();
    for banned in [
        "edit", "write", "bash", "execute", "web", "webfetch", "task",
    ] {
        assert!(!listed.contains(&banned), "{banned} in {line}");
    }
    let off = agent_file("x", "---\ndescription: d\ntools:\n  read: false\n---\nB\n").unwrap();
    assert!(off.contents.contains("tools: [a2a/"), "{}", off.contents);
}

#[test]
fn the_rules_block_is_carried_over_untouched() {
    for (name, raw) in templates() {
        let file = agent_file(&name, &raw).unwrap();
        assert_eq!(rules_block(&file.contents), rules_block(&raw), "{name}");
    }
}

#[test]
fn a_poll_only_note_comes_first_and_names_the_heartbeat_and_the_tool_spelling() {
    let (name, raw) = templates().into_iter().find(|(n, _)| n == "build").unwrap();
    let file = agent_file(&name, &raw).unwrap();
    let (_, body) = front_and_body(&file.contents);
    assert!(body.starts_with("> VS Code note:"), "{}", &body[..80]);
    for needed in [
        "a2a/inbox",
        "a2a/heartbeat_task",
        "every 15 s",
        "a2a/update_task",
    ] {
        assert!(body.contains(needed), "{needed}");
    }
}

#[test]
fn output_is_deterministic_and_a_template_without_a_description_is_skipped() {
    let (name, raw) = templates().into_iter().next().unwrap();
    assert_eq!(agent_file(&name, &raw), agent_file(&name, &raw));
    assert!(agent_file("x", "no front matter").is_none());
    assert!(agent_file("x", "---\nmode: subagent\n---\nbody").is_none());
}

#[test]
fn a_name_that_is_not_a_plain_identifier_is_refused() {
    for bad in ["../x", "a/b", "", "a b", "x\ny"] {
        assert!(
            agent_file(bad, "---\ndescription: d\n---\nbody").is_none(),
            "{bad:?}"
        );
    }
}

fn golden(name: &str) -> String {
    let (_, raw) = templates().into_iter().find(|(n, _)| n == name).unwrap();
    agent_file(name, &raw).unwrap().contents
}

#[test]
fn golden_files_for_orchestrator_build_and_code_reviewer() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/unit/targets/vscode_golden");
    for name in ["orchestrator", "build", "code-reviewer"] {
        let path = dir.join(format!("{name}.agent.md"));
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, golden(name)).unwrap();
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            golden(name),
            want,
            "{name}: run with UPDATE_GOLDEN=1 after changing a template or the generator"
        );
    }
}
