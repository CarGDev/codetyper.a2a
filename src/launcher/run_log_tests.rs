use super::*;

const SESSION: &str = "11111111-2222-3333-4444-555555555555";

fn runs(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("a2a-runlog-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn text_event(text: &str) -> String {
    serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}})
        .to_string()
}

fn start(dir: &Path, session: &str, pid: u32) {
    std::fs::write(dir.join(format!("{session}.pid")), pid.to_string()).unwrap();
    std::fs::write(dir.join(format!("{session}.task")), "task-1").unwrap();
}

#[test]
fn the_last_lines_come_clean_redacted_and_capped() {
    let d = runs("lines");
    let tool = serde_json::json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","name":"Bash","input":{"command":"export API_KEY=hunter2"}}]}});
    let long = "x ".repeat(LINE_MAX_CHARS);
    let log = [
        text_event("old"),
        text_event("one\n\u{1b}[31mtwo"),
        tool.to_string(),
        text_event(&long),
        "junk".into(),
    ];
    std::fs::write(d.join("a.log"), log.join("\n")).unwrap();
    let got = lines_of(&d.join("a.log"));
    assert_eq!(got.len(), 5, "{got:?}");
    assert_eq!(got[..3], ["old", "one", "two"]);
    assert!(
        got[3].starts_with("> Bash") && !got[3].contains("hunter2"),
        "{got:?}"
    );
    assert_eq!(got[4].chars().count(), LINE_MAX_CHARS);
}

#[test]
fn a_long_log_is_cut_to_the_newest_lines() {
    let d = runs("many");
    let log: Vec<String> = (0..LINES + 5)
        .map(|i| text_event(&format!("line {i}")))
        .collect();
    std::fs::write(d.join("a.log"), log.join("\n")).unwrap();
    let got = lines_of(&d.join("a.log"));
    assert_eq!(got.len(), LINES);
    assert_eq!(got[0], "line 5");
}

#[test]
fn only_the_end_of_a_big_log_is_read() {
    let d = runs("big");
    let early = text_event("early");
    let filler = format!("{}\n", "{}".repeat(TAIL_BYTES as usize));
    std::fs::write(
        d.join("a.log"),
        format!("{early}\n{filler}{}\n", text_event("late")),
    )
    .unwrap();
    assert_eq!(lines_of(&d.join("a.log")), vec!["late"]);
}

#[test]
fn only_a_live_run_with_a_valid_session_id_is_listed() {
    let d = runs("live");
    start(&d, SESSION, std::process::id());
    start(&d, "not-a-session", std::process::id());
    start(&d, "99999999-2222-3333-4444-555555555555", 999_999_999);
    let got = live_runs(&d);
    assert_eq!(got.len(), 1);
    assert_eq!(got["task-1"], d.join(format!("{SESSION}.log")));
}

#[cfg(unix)]
#[test]
fn a_linked_log_is_never_read() {
    let d = runs("link");
    std::fs::write(d.join("outside"), text_event("private")).unwrap();
    std::os::unix::fs::symlink(d.join("outside"), d.join("a.log")).unwrap();
    assert!(lines_of(&d.join("a.log")).is_empty());
}
