//! Signed credentials for hub tests, so enforced-gate tests run the real verification
//! (`authenticate_connection`) instead of building a caller by hand.
use super::{AUDIENCE, AuthError, ISSUER, PREFIX, Registry, TrustedKeys, authenticate_connection};
use crate::hub::auth::Gate;
use ed25519_dalek::{Signer, SigningKey};

pub(crate) const KEY_ID: &str = "k1";

pub(crate) struct Minted {
    pub(crate) credential: String,
    pub(crate) keys_line: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// The standard claims of a primary-agent credential, for tests that alter one field.
pub(crate) fn claims(sub: &str, project: &str, iat: i64, exp: i64, jti: &str) -> serde_json::Value {
    serde_json::json!({"v":1,"iss":ISSUER,"aud":AUDIENCE,"sub":sub,
        "agent":"orchestrator","project":project,"iat":iat,"exp":exp,"jti":jti,"kid":KEY_ID})
}

/// A credential over exactly `payload` text (so tests can craft duplicate keys), signed with the
/// throwaway key.
pub(crate) fn sign_payload(payload: &str) -> Minted {
    let signing = signing_key();
    let sig = signing.sign(payload.as_bytes());
    Minted {
        credential: format!(
            "{PREFIX}.{}.{}",
            hex(payload.as_bytes()),
            hex(&sig.to_bytes())
        ),
        keys_line: format!("{KEY_ID} {}", hex(signing.verifying_key().as_bytes())),
    }
}

/// A credential for the primary agent, signed with a throwaway key.
pub(crate) fn mint(sub: &str, project: &str, iat: i64, exp: i64, jti: &str) -> Minted {
    sign_payload(&claims(sub, project, iat, exp, jti).to_string())
}

/// The gate a connection gets from `minted` when verified at `now` (session liveness is checked
/// per call by the hub, not here).
pub(crate) fn gate_for(minted: &Minted, revoked: &str, now: i64) -> Result<Gate, AuthError> {
    let keys = TrustedKeys::parse(&minted.keys_line, revoked)?;
    let caller = authenticate_connection(
        &minted.credential,
        &keys,
        &Registry::default(),
        now,
        &|_, _| true,
    )?;
    Ok(Gate::Enforced(Some(caller)))
}

/// Just the credential text for `payload` signed with `signing` (for keys a test generated itself).
pub(crate) fn sign_payload_with(signing: &SigningKey, payload: &str) -> String {
    let sig = signing.sign(payload.as_bytes());
    format!(
        "{PREFIX}.{}.{}",
        hex(payload.as_bytes()),
        hex(&sig.to_bytes())
    )
}
