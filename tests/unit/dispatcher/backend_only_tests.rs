use super::*;

#[test]
fn only_names_one_known_runtime_and_anything_else_means_both() {
    assert_eq!(only_from(Some("claude")), Some("claude"));
    assert_eq!(only_from(Some(" opencode ")), Some("opencode"));
    assert_eq!(only_from(Some("bogus")), None);
    assert_eq!(only_from(Some("")), None);
    assert_eq!(only_from(None), None);
}
