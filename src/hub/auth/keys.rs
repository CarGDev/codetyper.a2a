//! Trusted keys, the replay registry and one-time credential verification.
use super::claims::{AuthenticatedCaller, Claims, check_claims};
use super::revocation::parse_list;
use super::{
    AuthError, CLOCK_SKEW_SECS, MAX_CREDENTIAL_BYTES, MAX_KEYS, PREFIX, REGISTRY_CAPACITY,
};
use ed25519_dalek::{Signature, VerifyingKey};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

pub struct TrustedKeys {
    keys: Vec<(String, VerifyingKey)>,
    revoked: HashSet<String>,
    revoked_kids: HashSet<String>,
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

impl TrustedKeys {
    /// Lines of `<kid> <64 hex chars>`; `#` comments allowed. Current plus previous key only.
    pub fn parse(keys: &str, revoked: &str) -> Result<Self, AuthError> {
        let revoked = parse_list(revoked).ok_or(AuthError::Malformed)?;
        Self::from_sets(keys, revoked, HashSet::new())
    }

    /// The trusted keys plus the jti and kid revocations known at start (the live lists are
    /// re-read on every gated call, see `revocation`).
    pub(super) fn from_sets(
        keys: &str,
        revoked: HashSet<String>,
        revoked_kids: HashSet<String>,
    ) -> Result<Self, AuthError> {
        let mut parsed = Vec::new();
        for line in keys
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let mut fields = line.split_whitespace();
            let (Some(kid), Some(hex), None) = (fields.next(), fields.next(), fields.next()) else {
                return Err(AuthError::Malformed);
            };
            if parsed.iter().any(|(known, _)| known == kid) {
                return Err(AuthError::Malformed);
            }
            let raw: [u8; 32] = unhex(hex)
                .and_then(|b| b.try_into().ok())
                .ok_or(AuthError::Malformed)?;
            let key = VerifyingKey::from_bytes(&raw).map_err(|_| AuthError::Malformed)?;
            parsed.push((kid.to_string(), key));
        }
        if parsed.is_empty() || parsed.len() > MAX_KEYS {
            return Err(AuthError::Malformed);
        }
        Ok(Self {
            keys: parsed,
            revoked,
            revoked_kids,
        })
    }
}

/// In-process replay registry: bounded, never persisted, expired entries pruned first.
#[derive(Default)]
pub struct Registry {
    seen: Mutex<HashMap<String, i64>>,
}

impl Registry {
    pub fn register(&self, jti: &str, exp: i64, now: i64) -> Result<(), AuthError> {
        let mut seen = self
            .seen
            .lock()
            .map_err(|_| AuthError::RegistryUnavailable)?;
        seen.retain(|_, until| until.saturating_add(CLOCK_SKEW_SECS) >= now);
        if seen.contains_key(jti) {
            return Err(AuthError::Replayed);
        }
        if seen.len() >= REGISTRY_CAPACITY {
            return Err(AuthError::RegistryFull);
        }
        seen.insert(jti.to_string(), exp);
        Ok(())
    }
}

/// Verify a credential once. `session_live(sub, project)` must consult the hub's own session rows.
pub fn authenticate_connection(
    credential: &str,
    keys: &TrustedKeys,
    registry: &Registry,
    now: i64,
    session_live: &dyn Fn(&str, &str) -> bool,
) -> Result<AuthenticatedCaller, AuthError> {
    if credential.is_empty() {
        return Err(AuthError::Missing);
    }
    if credential.len() > MAX_CREDENTIAL_BYTES {
        return Err(AuthError::Malformed);
    }
    let mut parts = credential.trim().split('.');
    let (Some(PREFIX), Some(payload_hex), Some(sig_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(AuthError::Malformed);
    };
    let payload = unhex(payload_hex).ok_or(AuthError::Malformed)?;
    let sig_bytes: [u8; 64] = unhex(sig_hex)
        .and_then(|b| b.try_into().ok())
        .ok_or(AuthError::Malformed)?;
    let claims: Claims = serde_json::from_slice(&payload).map_err(|_| AuthError::Malformed)?;
    let (_, key) = keys
        .keys
        .iter()
        .find(|(kid, _)| *kid == claims.kid)
        .ok_or(AuthError::UnknownKey)?;
    key.verify_strict(&payload, &Signature::from_bytes(&sig_bytes))
        .map_err(|_| AuthError::BadSignature)?;
    check_claims(&claims, now)?;
    if keys.revoked.contains(&claims.jti) || keys.revoked_kids.contains(&claims.kid) {
        return Err(AuthError::Revoked);
    }
    if !session_live(&claims.sub, &claims.project) {
        return Err(AuthError::SessionNotLive);
    }
    registry.register(&claims.jti, claims.exp, now)?;
    Ok(AuthenticatedCaller {
        agent: claims.agent,
        project: claims.project,
        session: claims.sub,
        exp: claims.exp,
        jti: claims.jti,
        kid: claims.kid,
        revocations: None,
    })
}
