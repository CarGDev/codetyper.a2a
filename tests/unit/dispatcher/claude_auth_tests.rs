use super::*;

#[test]
fn the_mode_is_read_from_the_environment_with_a_legacy_flag() {
    assert_eq!(mode_from(None, false), Mode::Auto);
    assert_eq!(mode_from(Some("subscription"), false), Mode::Subscription);
    assert_eq!(mode_from(Some("api"), false), Mode::Api);
    assert_eq!(mode_from(Some("bogus"), false), Mode::Auto);
    assert_eq!(mode_from(None, true), Mode::Api);
}

#[test]
fn claude_auth_status_is_classified() {
    assert_eq!(
        parse_status(r#"{"loggedIn":true,"authMethod":"claude.ai"}"#),
        Subscription::Yes
    );
    assert_eq!(
        parse_status(r#"{"loggedIn":true,"authMethod":"api_key"}"#),
        Subscription::No
    );
    assert_eq!(
        parse_status(r#"{"loggedIn":false,"authMethod":"claude.ai"}"#),
        Subscription::No
    );
    assert_eq!(parse_status("not json"), Subscription::Unknown);
}

#[test]
fn the_key_is_removed_only_when_the_subscription_should_win() {
    use Subscription::{No, Unknown, Yes};
    assert!(strip_key(Mode::Auto, Yes, true), "both: subscription wins");
    assert!(!strip_key(Mode::Auto, No, true), "only a key: use it");
    assert!(
        !strip_key(Mode::Auto, Unknown, true),
        "cannot tell: leave the environment alone"
    );
    assert!(strip_key(Mode::Subscription, No, true));
    assert!(!strip_key(Mode::Api, Yes, true));
    assert!(
        !strip_key(Mode::Auto, Yes, false),
        "no key, nothing to remove"
    );
}

#[test]
fn the_run_reports_which_credential_it_used() {
    let log = "{\"type\":\"system\",\"hook_event\":\"x\"}\n{\"type\":\"system\",\"subtype\":\"init\",\"apiKeySource\":\"none\"}\n";
    assert_eq!(reported_source(log).as_deref(), Some("none"));
    assert_eq!(reported_source("{}"), None);
}
