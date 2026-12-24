use super::*;
use serde_json::json;

#[test]
fn a_block_list_and_an_inline_list_are_read() {
    assert_eq!(
        from_frontmatter("description: d\nskills:\n  - build\n  - \"tdd\"\nmode: primary"),
        ["build", "tdd"]
    );
    assert_eq!(
        from_frontmatter("skills: [plan, 'review']"),
        ["plan", "review"]
    );
    assert!(from_frontmatter("description: no skills here").is_empty());
}

#[test]
fn the_list_ends_at_the_next_key() {
    assert_eq!(
        from_frontmatter("skills:\n  - one\nmodel: x\n  - not-a-skill"),
        ["one"]
    );
}

#[test]
fn names_are_cleaned_deduplicated_and_capped() {
    let long = "x".repeat(MAX_SKILL_CHARS + 1);
    let got = clean(["ok", " ok ", "bad name", "ctrl\u{7}", "", &long, "a.b_c-1"]);
    assert_eq!(got, ["ok", "a.b_c-1"]);
    let many: Vec<String> = (0..40).map(|i| format!("s{i}")).collect();
    assert_eq!(clean(many.iter().map(String::as_str)).len(), MAX_SKILLS);
}

#[test]
fn json_skills_keep_only_clean_strings() {
    let v = json!(["build", 7, null, "x y", "plan"]);
    assert_eq!(from_json(Some(&v)), ["build", "plan"]);
    assert!(from_json(Some(&json!("build"))).is_empty());
    assert!(from_json(None).is_empty());
}

#[test]
fn an_agent_file_is_read_by_plain_name_only() {
    let dir = std::env::temp_dir().join(format!("a2a-skills-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("build.md"),
        "---\ndescription: b\nskills:\n  - build\n---\nbody\nskills:\n  - not-frontmatter\n",
    )
    .unwrap();
    assert_eq!(of_agent_file(&dir, "build"), ["build"]);
    assert!(of_agent_file(&dir, "../build").is_empty());
    assert!(of_agent_file(&dir, "missing").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_shipped_agent_declares_its_own_skill() {
    let agents = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("agents");
    for entry in std::fs::read_dir(&agents).unwrap().flatten() {
        let name = entry
            .path()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            of_agent_file(&agents, &name),
            std::slice::from_ref(&name),
            "{name}"
        );
    }
}
