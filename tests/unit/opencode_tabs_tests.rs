use super::*;

#[test]
fn a2a_tabs_wins_else_the_file_sits_next_to_the_database() {
    let x = std::path::PathBuf::from("/x/t.jsonl");
    assert_eq!(tabs_file_from(Some(x.clone())), x);
    assert_eq!(tabs_file_from(None).file_name().unwrap(), "tabs.jsonl");
}
