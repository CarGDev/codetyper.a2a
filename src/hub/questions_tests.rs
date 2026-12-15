//! The question budget's pure rules: what the configuration means and what a task's size changes.
use super::*;

#[test]
fn an_unset_or_unreadable_limit_is_the_default_and_zero_is_no_limit() {
    assert_eq!(max_from(None), Some(DEFAULT_MAX_QUESTIONS));
    assert_eq!(max_from(Some("many")), Some(DEFAULT_MAX_QUESTIONS));
    assert_eq!(max_from(Some("-1")), Some(DEFAULT_MAX_QUESTIONS));
    assert_eq!(max_from(Some(" 5 ")), Some(5));
    assert_eq!(max_from(Some("0")), None);
}

#[test]
fn a_trivial_task_may_ask_once_and_no_limit_stays_no_limit() {
    assert_eq!(budget_for(Some("trivial"), Some(2)), Some(1));
    assert_eq!(budget_for(Some("small"), Some(2)), Some(2));
    assert_eq!(budget_for(None, Some(2)), Some(2));
    assert_eq!(budget_for(Some("trivial"), None), None);
}

#[test]
fn only_the_four_named_sizes_are_accepted() {
    for size in SIZES {
        assert_eq!(checked_size(Some(size)), Ok(Some(size)));
    }
    assert_eq!(checked_size(None), Ok(None));
    let refused = checked_size(Some("huge")).unwrap_err();
    assert!(
        refused.contains("trivial, small, medium, large"),
        "{refused}"
    );
}

#[test]
fn a_shown_text_is_one_bounded_line() {
    let long = format!("which\nway?  {}", "é".repeat(500));
    let line = shown(&long);
    assert!(line.starts_with("which way? "), "{line}");
    assert!(!line.contains('\n'));
    assert_eq!(
        line.chars().count(),
        SHOWN_TEXT_MAX_CHARS + 1,
        "cut mark included"
    );
}
