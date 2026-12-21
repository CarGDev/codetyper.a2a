use super::*;

#[test]
fn a_folder_without_panes_or_with_panes_that_are_gone_has_no_busy_session() {
    let dir = std::env::temp_dir().join(format!("a2a-wake-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(sessions(&dir).is_empty(), "no folder");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ses-1.pane"), "%999999999").unwrap();
    std::fs::write(dir.join("ses-2.pid"), "1").unwrap();
    assert!(
        sessions(&dir).is_empty(),
        "a pane that does not exist is not a running turn"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_screen_counts_as_busy_only_while_it_offers_to_interrupt() {
    assert!(busy("Thinking... (esc to interrupt)"));
    assert!(!busy("> \n  bypass permissions on"));
}
