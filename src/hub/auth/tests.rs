use super::*;
use ed25519_dalek::{Signer, SigningKey};

const NOW: i64 = 1_000_000;

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn keys_for(signing: &SigningKey) -> TrustedKeys {
    let line = format!("k1 {}", hex(signing.verifying_key().as_bytes()));
    TrustedKeys::parse(&line, "").unwrap()
}

fn claims(jti: &str) -> serde_json::Value {
    serde_json::json!({"v":1,"iss":ISSUER,"aud":AUDIENCE,"sub":"s1","agent":"orchestrator",
        "project":"/p","iat":NOW,"exp":NOW+600,"jti":jti,"kid":"k1"})
}

fn sign(signing: &SigningKey, claims: &serde_json::Value) -> String {
    let payload = claims.to_string();
    let sig = signing.sign(payload.as_bytes());
    format!(
        "{PREFIX}.{}.{}",
        hex(payload.as_bytes()),
        hex(&sig.to_bytes())
    )
}

fn check(c: &serde_json::Value) -> Result<AuthenticatedCaller, AuthError> {
    let s = key(1);
    authenticate_connection(
        &sign(&s, c),
        &keys_for(&s),
        &Registry::default(),
        NOW,
        &|_, _| true,
    )
}

#[test]
fn a_valid_credential_yields_the_primary_caller() {
    let caller = check(&claims("j1")).unwrap();
    assert_eq!(caller.agent(), "orchestrator");
}

#[test]
fn invalid_credentials_are_each_denied_with_their_own_category() {
    let bad = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut c = claims("j");
        f(&mut c);
        check(&c).unwrap_err()
    };
    assert_eq!(bad(&|c| c["agent"] = "build".into()), AuthError::WrongAgent);
    assert_eq!(
        bad(&|c| c["agent"] = "gentle-orchestrator".into()),
        AuthError::WrongAgent
    );
    assert_eq!(bad(&|c| c["iss"] = "x".into()), AuthError::WrongIssuer);
    assert_eq!(bad(&|c| c["aud"] = "x".into()), AuthError::WrongAudience);
    assert_eq!(bad(&|c| c["v"] = 2.into()), AuthError::UnsupportedVersion);
    assert_eq!(bad(&|c| c["kid"] = "zz".into()), AuthError::UnknownKey);
    assert_eq!(
        bad(&|c| {
            c["iat"] = (NOW - 1000).into();
            c["exp"] = (NOW - 120).into();
        }),
        AuthError::Expired
    );
    assert_eq!(
        bad(&|c| c["iat"] = (NOW + 500).into()),
        AuthError::NotYetValid
    );
    assert_eq!(
        bad(&|c| c["exp"] = (NOW + 10_000).into()),
        AuthError::TtlTooLong
    );
    assert_eq!(bad(&|c| c["jti"] = "".into()), AuthError::Malformed);
}

#[test]
fn a_wrong_key_garbage_and_oversize_are_denied() {
    let c = claims("j");
    let forged = sign(&key(9), &c);
    assert_eq!(
        authenticate_connection(
            &forged,
            &keys_for(&key(1)),
            &Registry::default(),
            NOW,
            &|_, _| true
        ),
        Err(AuthError::BadSignature)
    );
    let keys = keys_for(&key(1));
    let r = Registry::default();
    assert_eq!(
        authenticate_connection("", &keys, &r, NOW, &|_, _| true),
        Err(AuthError::Missing)
    );
    assert_eq!(
        authenticate_connection("nope", &keys, &r, NOW, &|_, _| true),
        Err(AuthError::Malformed)
    );
    let big = "a".repeat(MAX_CREDENTIAL_BYTES + 1);
    assert_eq!(
        authenticate_connection(&big, &keys, &r, NOW, &|_, _| true),
        Err(AuthError::Malformed)
    );
}

#[test]
fn replay_revocation_and_dead_sessions_are_denied() {
    let s = key(1);
    let keys = keys_for(&s);
    let cred = sign(&s, &claims("j1"));
    let reg = Registry::default();
    assert!(authenticate_connection(&cred, &keys, &reg, NOW, &|_, _| true).is_ok());
    assert_eq!(
        authenticate_connection(&cred, &keys, &reg, NOW, &|_, _| true),
        Err(AuthError::Replayed)
    );
    assert_eq!(
        authenticate_connection(
            &sign(&s, &claims("j2")),
            &keys,
            &Registry::default(),
            NOW,
            &|_, _| false
        ),
        Err(AuthError::SessionNotLive)
    );
    let line = format!("k1 {}", hex(s.verifying_key().as_bytes()));
    let revoking = TrustedKeys::parse(&line, "j3\n").unwrap();
    assert_eq!(
        authenticate_connection(
            &sign(&s, &claims("j3")),
            &revoking,
            &Registry::default(),
            NOW,
            &|_, _| true
        ),
        Err(AuthError::Revoked)
    );
}

#[test]
fn the_registry_is_bounded_and_prunes_expired_entries() {
    let reg = Registry::default();
    for i in 0..REGISTRY_CAPACITY {
        reg.register(&format!("j{i}"), NOW + 600, NOW).unwrap();
    }
    assert_eq!(
        reg.register("extra", NOW + 600, NOW),
        Err(AuthError::RegistryFull)
    );
    assert!(reg.register("later", NOW + 5000, NOW + 2000).is_ok());
}

#[test]
fn key_rotation_accepts_current_and_previous_only() {
    let (a, b) = (key(1), key(2));
    let text = format!(
        "k1 {}\nk2 {}",
        hex(a.verifying_key().as_bytes()),
        hex(b.verifying_key().as_bytes())
    );
    assert!(TrustedKeys::parse(&text, "").is_ok());
    let three = format!("{text}\nk3 {}", hex(key(3).verifying_key().as_bytes()));
    assert_eq!(
        TrustedKeys::parse(&three, "").err(),
        Some(AuthError::Malformed)
    );
    assert_eq!(TrustedKeys::parse("", "").err(), Some(AuthError::Malformed));
}

fn caller() -> AuthenticatedCaller {
    AuthenticatedCaller {
        agent: "orchestrator".into(),
        project: "/p".into(),
        session: "s1".into(),
        exp: NOW + 600,
        jti: String::new(),
        kid: String::new(),
        revocations: None,
    }
}

#[test]
fn the_gate_requires_the_authenticated_primary_for_creation() {
    let ok = Gate::Enforced(Some(caller()));
    let live = |_: &str, _: &str| true;
    assert!(
        ok.may_create("orchestrator", Some("/p"), NOW, &live)
            .is_ok()
    );
    assert!(ok.may_create("build", Some("/p"), NOW, &live).is_err());
    assert!(
        ok.may_create("orchestrator", Some("/other"), NOW, &live)
            .is_err()
    );
    assert!(ok.may_create("orchestrator", None, NOW, &live).is_err());
    let none = Gate::Enforced(None);
    assert!(
        none.may_create("orchestrator", Some("/p"), NOW, &live)
            .is_err()
    );
    assert!(Gate::Open.may_create("anyone", None, NOW, &live).is_ok());
    assert!(
        ok.may_act_as_requester("orchestrator", "orchestrator", NOW, &live)
            .is_ok()
    );
    assert!(
        none.may_act_as_requester("orchestrator", "orchestrator", NOW, &live)
            .is_err()
    );
}

#[test]
fn expiry_and_a_dead_session_are_rechecked_on_every_call() {
    let gate = Gate::Enforced(Some(caller()));
    let live = |_: &str, _: &str| true;
    let dead = |_: &str, _: &str| false;
    assert!(
        gate.may_create(
            "orchestrator",
            Some("/p"),
            NOW + 600 + CLOCK_SKEW_SECS,
            &live
        )
        .is_ok()
    );
    let err = gate
        .may_create(
            "orchestrator",
            Some("/p"),
            NOW + 601 + CLOCK_SKEW_SECS,
            &live,
        )
        .unwrap_err();
    assert!(err.contains("expired"), "{err}");
    assert!(
        gate.may_create("orchestrator", Some("/p"), NOW, &dead)
            .is_err()
    );
    assert!(
        gate.may_act_as_requester("orchestrator", "orchestrator", NOW, &dead)
            .is_err()
    );
}

#[test]
fn duplicate_key_ids_and_extra_fields_are_rejected() {
    let h = hex(key(1).verifying_key().as_bytes());
    assert!(TrustedKeys::parse(&format!("k1 {h}\nk1 {h}"), "").is_err());
    assert!(TrustedKeys::parse(&format!("k1 {h} extra"), "").is_err());
    assert!(TrustedKeys::parse(&format!("k1\t{h}"), "").is_ok());
}

#[test]
fn load_is_open_only_when_the_keys_file_is_absent() {
    let dir = std::env::temp_dir().join(format!("a2a-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("auth")).unwrap();
    assert!(matches!(Gate::load(&dir, None, NOW), Gate::Open));
    let s = key(1);
    let keys = dir.join("auth/trusted-keys");
    std::fs::write(&keys, format!("k1 {}", hex(s.verifying_key().as_bytes()))).unwrap();
    assert!(matches!(Gate::load(&dir, None, NOW), Gate::Enforced(None)));
    // an unreadable keys path (a directory) fails closed, never open
    std::fs::remove_file(&keys).unwrap();
    std::fs::create_dir(&keys).unwrap();
    assert!(matches!(Gate::load(&dir, None, NOW), Gate::Enforced(None)));
    let _ = std::fs::remove_dir_all(&dir);
}
