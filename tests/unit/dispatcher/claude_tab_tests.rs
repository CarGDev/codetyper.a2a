//! The follow window of a headless turn, against a fake tmux.
use super::*;
use std::cell::RefCell;
use std::path::PathBuf;

const PROJECT: &str = "/work/mine";

fn runs_with_panes(label: &str, panes: &[&str]) -> PathBuf {
    let runs = std::env::temp_dir().join(format!("a2a-tab-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runs);
    std::fs::create_dir_all(&runs).unwrap();
    for (n, pane) in panes.iter().enumerate() {
        std::fs::write(runs.join(format!("s{n}.pane")), pane).unwrap();
    }
    runs
}

/// Open the window with `live` as tmux's pane list; returns the outcome and every tmux call made.
fn open(
    runs: &Path,
    own_pane: Option<&str>,
    live: &str,
) -> (Result<Tab, String>, Vec<Vec<String>>) {
    let calls = RefCell::new(Vec::new());
    let name = format!("coder-{}", runs.display().to_string().replace('/', "_"));
    let tmux = |args: &[&str]| {
        calls
            .borrow_mut()
            .push(args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        Ok(match args {
            ["-u", "list-panes", ..] => live.to_string(),
            ["display-message", _, _, pane, _] => format!("session-of-{pane}"),
            _ => String::new(),
        })
    };
    let window = FollowWindow {
        runs,
        own_pane: own_pane.map(String::from),
        dir: PROJECT,
        name: &name,
        cmd: "follow",
    };
    let outcome = window.open(&tmux);
    let _ = std::fs::remove_dir_all(runs);
    (outcome, calls.into_inner())
}

fn opened_in(calls: &[Vec<String>]) -> Option<&str> {
    calls
        .iter()
        .find(|call| call[0] == "new-window")
        .map(|call| call[3].as_str())
}

#[test]
fn without_an_own_pane_the_window_opens_beside_a_registered_pane_of_the_same_project() {
    let runs = runs_with_panes("same", &["%2", "%7"]);
    let (outcome, calls) = open(&runs, None, "%2 /work/other\n%7 /work/mine");
    assert_eq!(outcome, Ok(Tab::Created));
    assert_eq!(opened_in(&calls), Some("session-of-%7:"));
}

#[test]
fn a_pane_of_another_project_an_unregistered_one_and_a_dead_one_are_never_used() {
    let runs = runs_with_panes("foreign", &["%2", "%9"]);
    let (outcome, calls) = open(&runs, None, "%2 /work/other\n%3 /work/mine");
    assert_eq!(outcome, Ok(Tab::NotInTmux));
    assert_eq!(opened_in(&calls), None);
}

#[test]
fn with_no_registered_pane_tmux_is_not_asked_at_all() {
    let runs = runs_with_panes("none", &[]);
    let (outcome, calls) = open(&runs, None, "%1 /work/mine");
    assert_eq!(outcome, Ok(Tab::NotInTmux));
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn the_dispatchers_own_pane_wins() {
    let runs = runs_with_panes("own", &["%7"]);
    let (outcome, calls) = open(&runs, Some("%1"), "%7 /work/mine\n%1 /work/mine");
    assert_eq!(outcome, Ok(Tab::Created));
    assert_eq!(opened_in(&calls), Some("session-of-%1:"));
}

#[test]
fn an_own_pane_of_another_project_is_not_used() {
    let runs = runs_with_panes("own-foreign", &["%7"]);
    let (_, calls) = open(&runs, Some("%1"), "%1 /work/other\n%7 /work/mine");
    assert_eq!(opened_in(&calls), Some("session-of-%7:"));

    let runs = runs_with_panes("own-only-foreign", &[]);
    let (outcome, calls) = open(&runs, Some("%1"), "%1 /work/other");
    assert_eq!(outcome, Ok(Tab::NotInTmux));
    assert_eq!(opened_in(&calls), None);
}

#[test]
fn windows_of_two_projects_never_share_a_name() {
    let names = [
        window_name("coder", "/work/mine"),
        window_name("coder", "/work/other"),
        window_name("coder", "/elsewhere/mine"),
    ];
    assert!(names[0].starts_with("coder-mine-"), "{}", names[0]);
    assert_ne!(names[0], names[1]);
    assert_ne!(names[0], names[2]);
    assert_eq!(names[0], window_name("coder", "/work/mine"));
}
