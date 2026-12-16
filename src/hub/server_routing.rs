//! Which runtime a requester's context is routed to, from configuration and from what the hub stored.
use crate::dispatcher::resolver::{BackendKind, Resolution, ResolutionSource};
use serde_json::Value;

fn backend_var(agent: &str) -> String {
    agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn configured_backends(agent: &str) -> (Option<String>, Option<String>) {
    if let Some(only) = crate::dispatcher::backend::only() {
        return (Some(only.to_string()), None);
    }
    let per = std::env::var(format!("DISPATCH_BACKEND_{}", backend_var(agent))).ok();
    let global = std::env::var("DISPATCH_BACKEND").ok();
    (per, global)
}

pub(super) fn stored_context_backend(metadata: Option<&str>) -> Option<Option<&'static str>> {
    let value = metadata.and_then(|m| serde_json::from_str::<Value>(m).ok())?;
    let backend = value.get("routing")?.get("backend")?.as_str()?;
    match backend {
        "opencode" => Some(None),
        "claude" => Some(Some("claude")),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) enum ExplicitBackend {
    Missing,
    Valid(BackendKind),
    Invalid,
}

pub(super) fn explicit_resolution(backend: ExplicitBackend, session: &str) -> Resolution {
    match backend {
        ExplicitBackend::Valid(backend) => Resolution {
            backend,
            source: ResolutionSource::Stored,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session backend".into(),
        },
        ExplicitBackend::Missing => Resolution {
            backend: BackendKind::Opencode,
            source: ResolutionSource::SafeDefault,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session unregistered; safe default".into(),
        },
        ExplicitBackend::Invalid => Resolution {
            backend: BackendKind::Opencode,
            source: ResolutionSource::SafeDefault,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session backend invalid; safe default".into(),
        },
    }
}
