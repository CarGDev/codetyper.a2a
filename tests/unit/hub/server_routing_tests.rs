//! Backend resolution for an explicit caller session.
use super::*;
use crate::dispatcher::resolver::ResolutionSource;

#[test]
fn registered_explicit_backend_is_authoritative() {
    let resolution = explicit_resolution(
        ExplicitBackend::Valid(BackendKind::Claude),
        "opaque-session",
    );
    assert_eq!(resolution.backend, BackendKind::Claude);
    assert_eq!(resolution.caller_session.as_deref(), Some("opaque-session"));
    assert!(!resolution.diagnostic.contains("opaque-session"));
}

#[test]
fn unregistered_explicit_session_uses_safe_opencode() {
    let resolution = explicit_resolution(ExplicitBackend::Missing, "unknown-session");
    assert_eq!(resolution.backend, BackendKind::Opencode);
    assert_eq!(resolution.source, ResolutionSource::SafeDefault);
    assert!(!resolution.diagnostic.contains("unknown-session"));
}

#[test]
fn invalid_explicit_backend_uses_safe_default() {
    let resolution = explicit_resolution(ExplicitBackend::Invalid, "opaque-session");
    assert_eq!(resolution.source, ResolutionSource::SafeDefault);
    assert!(!resolution.diagnostic.contains("opaque-session"));
}
