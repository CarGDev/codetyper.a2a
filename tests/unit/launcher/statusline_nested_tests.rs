use super::nested_in_opencode;
use std::ffi::OsString;

#[test]
fn claude_code_inside_opencode_never_registers_a_pane_session() {
    let inside = |name: &str| (name == "OPENCODE_SESSION_ID").then(|| OsString::from("ses_1"));
    assert!(nested_in_opencode(inside));
    assert!(nested_in_opencode(
        |name| (name == "OPENCODE").then(|| OsString::from("1"))
    ));
    assert!(!nested_in_opencode(|_| None));
    assert!(
        !nested_in_opencode(|_| Some(OsString::new())),
        "an empty value is not set"
    );
}
