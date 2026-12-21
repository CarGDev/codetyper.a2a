//! Connection-scoped caller authentication for the hub.
//!
//! The trusted runtime issues one signed credential per orchestrator connection and hands it to
//! the hub child at launch (one-shot 0600 file, read once and unlinked). The hub verifies it once.
//! Where a credential exists, the gated paths take the caller from it, never from tool arguments,
//! `from`, `_meta` or environment values: task creation, a requester's reply and a requester's
//! cancel (`may_create`, `may_act_as_requester`), and the acting agent of `claim_task`,
//! `update_task`, `heartbeat_task`, `cancel_task` and a `send_message` reply (`bind_agent`, which
//! also re-checks expiry and session liveness on every call). Without a credential (every assignee
//! until per-agent credentials, U6) the `agent`/`from` argument of those tools is unauthenticated.
//! Enforcement is on when a trusted-keys file exists in the runtime home; with no keys file the
//! hub keeps its legacy behavior (`Gate::Open`). With keys but no valid credential
//! (`Gate::Enforced(None)`) task creation and the requester paths are denied, and every other tool
//! keeps the legacy behavior.

mod claims;
mod file;
mod gate;
mod keys;
#[cfg(test)]
#[path = "../../../tests/unit/hub/auth/lifecycle_tests.rs"]
mod lifecycle_tests;
mod revocation;
#[cfg(test)]
#[path = "../../../tests/unit/hub/auth/scope_tests.rs"]
mod scope_tests;
#[cfg(test)]
#[path = "../../../tests/unit/hub/auth/test_support.rs"]
pub(crate) mod test_support;
#[cfg(test)]
#[path = "../../../tests/unit/hub/auth/tests.rs"]
mod tests;
mod trusted_file;
#[cfg(test)]
#[path = "../../../tests/unit/hub/auth/trusted_tests.rs"]
mod trusted_tests;

pub use claims::AuthenticatedCaller;
pub use gate::Gate;
pub use keys::TrustedKeys;
#[cfg(test)]
pub use keys::{Registry, authenticate_connection};
pub(crate) use trusted_file::read_trusted_keys;

pub const ISSUER: &str = "codetypera2a-runtime";
pub const AUDIENCE: &str = "codetyper-hub";
pub const PRIMARY_AGENT: &str = "orchestrator";
pub const FORBIDDEN_TARGET: &str = "gentle-orchestrator";
pub const CLOCK_SKEW_SECS: i64 = 60;
pub const MAX_TTL_SECS: i64 = 15 * 60;
pub const REGISTRY_CAPACITY: usize = 1024;
const MAX_CREDENTIAL_BYTES: usize = 4096;
const MAX_KEYS: usize = 2;
const PREFIX: &str = "a2a1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthError {
    Missing,
    Malformed,
    UnknownKey,
    BadSignature,
    WrongIssuer,
    WrongAudience,
    UnsupportedVersion,
    WrongAgent,
    Expired,
    NotYetValid,
    TtlTooLong,
    Replayed,
    Revoked,
    RegistryFull,
    /// The replay registry lock was poisoned: fail closed rather than accept an unchecked credential.
    RegistryUnavailable,
    SessionNotLive,
}

impl AuthError {
    /// Stable, non-secret category shown to callers.
    pub fn category(self) -> &'static str {
        match self {
            Self::Missing => "credential missing",
            Self::Malformed => "credential malformed",
            Self::UnknownKey => "credential key unknown",
            Self::BadSignature => "credential signature invalid",
            Self::WrongIssuer => "credential issuer rejected",
            Self::WrongAudience => "credential audience rejected",
            Self::UnsupportedVersion => "credential version unsupported",
            Self::WrongAgent => "credential agent is not the primary orchestrator",
            Self::Expired => "credential expired",
            Self::NotYetValid => "credential not yet valid",
            Self::TtlTooLong => "credential lifetime too long",
            Self::Replayed => "credential replayed",
            Self::Revoked => "credential revoked",
            Self::RegistryFull => "credential registry full",
            Self::RegistryUnavailable => "credential registry unavailable",
            Self::SessionNotLive => "primary session could not be validated",
        }
    }
}
