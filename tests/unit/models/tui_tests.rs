use super::*;
fn avail(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn key(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

#[test]
fn keys_drive_the_picker() {
    let models = avail(&[
        "github-copilot/claude-haiku-5.5",
        "github-copilot/claude-sonnet-5.5",
        "github-copilot/gpt-6.1-sol",
    ]);
    let rows = build_rows(
        vec![
            ("brain".into(), "".into(), None),
            ("code-reviewer".into(), "".into(), None),
        ],
        &BTreeMap::new(),
        &models,
        &DeepList::default(),
    );
    let mut app = App::new(rows, models);
    assert_eq!(app.rows[0].agent, "brain");
    // pick by typing a filter: enter opens, type "sol", enter chooses the first match
    app.key(key(KeyCode::Enter));
    for c in "sol".chars() {
        app.key(key(KeyCode::Char(c)));
    }
    app.key(key(KeyCode::Down)); // index 0 is "(no override)", 1 is the first match
    app.key(key(KeyCode::Enter));
    assert_eq!(
        app.rows[0].choice.as_deref(),
        Some("github-copilot/gpt-6.1-sol")
    );
    assert_eq!(app.changed(), 1);
    // r applies every recommendation, u undoes, c clears
    app.key(key(KeyCode::Char('r')));
    assert_eq!(
        app.rows[0].choice.as_deref(),
        Some("github-copilot/claude-haiku-5.5")
    );
    assert_eq!(
        app.rows[1].choice.as_deref(),
        Some("github-copilot/claude-sonnet-5.5")
    );
    app.key(key(KeyCode::Char('u')));
    assert_eq!(app.changed(), 0);
    app.key(key(KeyCode::Char('c')));
    assert!(app.rows.iter().all(|r| r.choice.is_none()));
    // escape closes the picker without choosing; q quits without saving; s saves
    app.key(key(KeyCode::Enter));
    app.key(key(KeyCode::Esc));
    assert!(!app.done);
    app.key(key(KeyCode::Char('q')));
    assert!(app.done && !app.save);
    let mut app2 = App::new(vec![], vec![]);
    app2.key(key(KeyCode::Char('s')));
    assert!(app2.done && app2.save);
}

#[test]
fn the_screen_renders() {
    use ratatui::{Terminal, backend::TestBackend};
    let models = avail(&["github-copilot/claude-haiku-5.5"]);
    let rows = build_rows(
        vec![("orchestrator".into(), "".into(), None)],
        &BTreeMap::new(),
        &models,
        &DeepList::default(),
    );
    let mut app = App::new(rows, models);
    let mut term = Terminal::new(TestBackend::new(110, 24)).unwrap();
    term.draw(|f| draw(f, &app)).unwrap();
    let text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("orchestrator") && text.contains("Agent models"));
    app.key(key(KeyCode::Enter));
    term.draw(|f| draw(f, &app)).unwrap();
    let text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(text.contains("model for orchestrator") && text.contains("claude-haiku-5.5"));
}
