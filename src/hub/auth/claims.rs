//! Credential claims and the immutable caller identity derived from them.
use super::revocation::LiveRevocations;
use super::{AUDIENCE, AuthError, CLOCK_SKEW_SECS, ISSUER, MAX_TTL_SECS, PRIMARY_AGENT};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Claims {
    pub(super) v: u8,
    pub(super) iss: String,
    pub(super) aud: String,
    pub(super) sub: String,
    pub(super) agent: String,
    pub(super) project: String,
    pub(super) iat: i64,
    pub(super) exp: i64,
    pub(super) jti: String,
    pub(super) kid: String,
}

/// Immutable identity captured once per connection. Fields are private on purpose.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedCaller {
    pub(super) agent: String,
    pub(super) project: String,
    pub(super) session: String,
    pub(super) exp: i64,
    pub(super) jti: String,
    pub(super) kid: String,
    pub(super) revocations: Option<LiveRevocations>,
}

impl AuthenticatedCaller {
    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// A caller for hub tests that need an enforced gate without minting a credential.
    #[cfg(test)]
    pub(crate) fn for_test(agent: &str) -> Self {
        Self {
            agent: agent.into(),
            project: "/p".into(),
            session: "s1".into(),
            exp: i64::MAX / 2,
            jti: String::new(),
            kid: String::new(),
            revocations: None,
        }
    }

    /// Attach the live revocation lists that every gated call re-checks.
    pub(super) fn with_revocations(mut self, revocations: LiveRevocations) -> Self {
        self.revocations = Some(revocations);
        self
    }
}

pub(super) fn check_claims(c: &Claims, now: i64) -> Result<(), AuthError> {
    if c.v != 1 {
        return Err(AuthError::UnsupportedVersion);
    }
    if c.iss != ISSUER {
        return Err(AuthError::WrongIssuer);
    }
    if c.aud != AUDIENCE {
        return Err(AuthError::WrongAudience);
    }
    if c.agent != PRIMARY_AGENT {
        return Err(AuthError::WrongAgent);
    }
    if c.sub.is_empty() || c.jti.is_empty() || c.project.is_empty() {
        return Err(AuthError::Malformed);
    }
    if c.exp.saturating_sub(c.iat) > MAX_TTL_SECS || c.exp <= c.iat {
        return Err(AuthError::TtlTooLong);
    }
    if c.iat > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(AuthError::NotYetValid);
    }
    if now > c.exp.saturating_add(CLOCK_SKEW_SECS) {
        return Err(AuthError::Expired);
    }
    Ok(())
}
