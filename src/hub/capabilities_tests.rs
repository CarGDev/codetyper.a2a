use super::*;
use crate::hub::db::open;

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-caps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    for agent in ["orchestrator", "playwright-tester", "build", "web-tester"] {
        crate::hub::db::ensure_agent(&conn, agent).unwrap();
    }
    conn
}

fn need(list: &[&str]) -> Vec<String> {
    list.iter().map(|c| c.to_string()).collect()
}

fn status(conn: &Connection, agent: &str, capability: &str) -> Status {
    evaluate(conn, agent, &need(&[capability])).unwrap()[0].1
}

const FRONTMATTER: &str = "description: x\nmode: primary\ntools:\n  \"a2a_*\": true\n  \"playwright_*\": false\n  bash: true\n  webfetch: maybe\npermission:\n  task:\n    \"*\": deny\ncolor: accent\n";

#[test]
fn the_tools_block_of_an_agent_file_is_read_as_declarations_and_denials() {
    assert_eq!(
        declared_in(FRONTMATTER),
        [
            ("a2a_*".to_string(), true),
            ("playwright_*".to_string(), false),
            ("bash".to_string(), true)
        ]
    );
}

#[test]
fn a_capability_name_and_a_tool_id_are_matched_in_one_spelling() {
    assert!(covers("playwright_*", "browser.navigate"));
    assert!(covers("playwright_browser_click", "browser.click"));
    assert!(covers("bash", "tool:bash"));
    assert!(
        covers("mcp__playwright__*", "browser.navigate"),
        "Claude Code's spelling of the same server"
    );
    assert!(covers(
        "mcp__playwright__browser_click",
        "playwright_browser_click"
    ));
    assert!(!covers("playwright_browser_click", "browser.type"));
    assert!(!covers("bash", "browser.navigate"));
}

#[test]
fn nothing_known_is_unknown_and_a_declaration_is_only_a_declaration() {
    let conn = db("declared");
    assert_eq!(status(&conn, "build", "browser.navigate"), Status::Unknown);
    store_declared(&conn, "build", &[("bash".into(), true)]).unwrap();
    assert_eq!(status(&conn, "build", "bash"), Status::Declared);
    assert!(
        !qualifies(&evaluate(&conn, "build", &need(&["bash"])).unwrap(), true),
        "declared is not verified"
    );
    assert!(qualifies(
        &evaluate(&conn, "build", &need(&["bash"])).unwrap(),
        false
    ));
}

#[test]
fn a_session_report_verifies_what_it_lists_and_rules_out_what_it_does_not() {
    let conn = db("report");
    store_declared(&conn, "playwright-tester", &[("playwright_*".into(), true)]).unwrap();
    assert_eq!(
        status(&conn, "playwright-tester", "browser.navigate"),
        Status::Declared
    );
    store_report(
        &conn,
        "playwright-tester",
        "ses-1",
        None,
        &need(&["bash", "read"]),
    )
    .unwrap();
    assert_eq!(
        status(&conn, "playwright-tester", "browser.navigate"),
        Status::Unavailable,
        "declared, but the running session does not have it"
    );
    assert_eq!(status(&conn, "playwright-tester", "bash"), Status::Verified);
    std::thread::sleep(std::time::Duration::from_millis(5));
    store_report(
        &conn,
        "playwright-tester",
        "ses-2",
        None,
        &need(&["playwright_browser_navigate"]),
    )
    .unwrap();
    assert_eq!(
        status(&conn, "playwright-tester", "browser.navigate"),
        Status::Verified,
        "the newest session decides"
    );
}

#[test]
fn a_denial_wins_over_availability_and_a_stale_report_is_not_trusted() {
    let conn = db("denied");
    store_declared(&conn, "orchestrator", &[("playwright_*".into(), false)]).unwrap();
    store_report(
        &conn,
        "orchestrator",
        "ses-o",
        None,
        &need(&["playwright_browser_navigate"]),
    )
    .unwrap();
    assert_eq!(
        status(&conn, "orchestrator", "browser.navigate"),
        Status::Denied,
        "having a tool is not permission to use it"
    );
    store_report(
        &conn,
        "web-tester",
        "ses-w",
        None,
        &need(&["playwright_browser_navigate"]),
    )
    .unwrap();
    conn.execute("UPDATE agent_capabilities SET verified_at = '2000-01-01T00:00:00.000Z' WHERE agent = 'web-tester'", []).unwrap();
    assert_eq!(
        status(&conn, "web-tester", "browser.navigate"),
        Status::Stale
    );
    assert!(!qualifies(
        &evaluate(&conn, "web-tester", &need(&["browser.navigate"])).unwrap(),
        false
    ));
}

#[test]
fn candidates_are_only_agents_that_positively_have_everything_verified_first() {
    let conn = db("candidates");
    let required = need(&["browser.navigate", "browser.click"]);
    store_declared(&conn, "build", &[("playwright_*".into(), true)]).unwrap();
    store_report(
        &conn,
        "web-tester",
        "ses-w",
        None,
        &need(&["playwright_browser_navigate", "playwright_browser_click"]),
    )
    .unwrap();
    store_report(
        &conn,
        "playwright-tester",
        "ses-p",
        None,
        &need(&["playwright_browser_navigate"]),
    )
    .unwrap();
    let names: Vec<String> = candidates(&conn, &required, &["orchestrator"])
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(
        names,
        ["web-tester", "build"],
        "verified before declared; partial and unknown agents are left out"
    );
    assert!(
        candidates(&conn, &required, &["web-tester", "build"])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_requested_list_is_checked() {
    assert_eq!(
        requested(Some(&json!(["a", "a", " b "]))).unwrap(),
        ["a", "b"]
    );
    assert!(requested(Some(&json!("browser"))).is_err());
    assert!(requested(Some(&json!([1]))).is_err());
    assert!(requested(None).unwrap().is_empty());
}
