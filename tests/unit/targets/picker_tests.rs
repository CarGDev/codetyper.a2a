use super::*;
use std::path::{Path, PathBuf};

fn picker(bins: &'static [&'static str]) -> Picker {
    let probe = Probe {
        on_path: Box::new(move |b| bins.contains(&b)),
        exists: Box::new(|_: &Path| false),
        home: PathBuf::from("/h"),
    };
    Picker::new(&probe)
}

fn press(p: &mut Picker, code: KeyCode) {
    p.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn text(p: &Picker) -> Vec<String> {
    lines(p)
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

#[test]
fn detected_targets_start_checked_and_the_cursor_on_the_first_ready_one() {
    let p = picker(&["claude"]);
    assert_eq!(p.selected(), [Id::Claude]);
    assert_eq!(p.cursor, 0);
    let t = text(&p);
    assert_eq!(t[0], "Which agents should codetypera2a configure?");
    assert_eq!(t[2], "› ■ Claude Code (detected) — global only");
    assert_eq!(t[3], "  □ opencode (not found) — global only");
    assert_eq!(t[4], "  □ Codex CLI (coming soon)");
    assert_eq!(t.len(), 7 + 4);
}

#[test]
fn cursor_skips_coming_soon_rows_and_wraps() {
    let mut p = picker(&[]);
    press(&mut p, KeyCode::Down);
    assert_eq!(p.cursor, 1);
    press(&mut p, KeyCode::Char('j'));
    assert_eq!(p.cursor, 0, "wraps past the coming-soon rows");
    press(&mut p, KeyCode::Up);
    assert_eq!(p.cursor, 1);
    press(&mut p, KeyCode::Char('k'));
    assert_eq!(p.cursor, 0);
}

#[test]
fn space_toggles_and_a_flips_all() {
    let mut p = picker(&[]);
    assert!(p.selected().is_empty());
    press(&mut p, KeyCode::Char(' '));
    assert_eq!(p.selected(), [Id::Claude]);
    press(&mut p, KeyCode::Char('a'));
    assert_eq!(p.selected(), [Id::Claude, Id::Opencode]);
    press(&mut p, KeyCode::Char('a'));
    assert!(p.selected().is_empty());
}

#[test]
fn coming_soon_rows_cannot_be_selected() {
    let mut p = picker(&["codex"]);
    p.cursor = 2;
    press(&mut p, KeyCode::Char(' '));
    assert!(p.selected().is_empty());
    press(&mut p, KeyCode::Char('a'));
    assert_eq!(p.selected(), [Id::Claude, Id::Opencode]);
}

#[test]
fn enter_confirms_and_esc_or_ctrl_c_cancel() {
    let mut p = picker(&["claude"]);
    press(&mut p, KeyCode::Enter);
    assert!(p.done && p.confirmed);
    for code in [KeyCode::Esc, KeyCode::Char('q')] {
        let mut p = picker(&["claude"]);
        press(&mut p, code);
        assert!(p.done && !p.confirmed);
    }
    let mut p = picker(&["claude"]);
    p.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(p.done && !p.confirmed);
}
