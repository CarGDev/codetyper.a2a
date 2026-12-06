//! Credential lifecycle: time boundaries, malformed input, replay memory and its bound.
//! Every credential is signed and goes through `authenticate_connection`.
use super::test_support::{Minted, claims, mint, sign_payload};
use super::*;
use std::sync::Arc;

const NOW: i64 = 1_000_000;
const LIVE: &dyn Fn(&str, &str) -> bool = &|_, _| true;

fn check(m: &Minted, now: i64) -> Result<AuthenticatedCaller, AuthError> {
    let keys = TrustedKeys::parse(&m.keys_line, "").unwrap();
    authenticate_connection(&m.credential, &keys, &Registry::default(), now, LIVE)
}

fn window(iat: i64, exp: i64) -> Minted {
    mint("s1", "/p", iat, exp, "j")
}

#[test]
fn expiry_boundaries() {
    assert!(check(&window(NOW - 100, NOW), NOW).is_ok());
    assert!(check(&window(NOW - 100, NOW - CLOCK_SKEW_SECS), NOW).is_ok());
    assert_eq!(
        check(&window(NOW - 100, NOW - CLOCK_SKEW_SECS - 1), NOW).err(),
        Some(AuthError::Expired)
    );
}

#[test]
fn not_yet_valid_boundaries() {
    assert!(check(&window(NOW + CLOCK_SKEW_SECS, NOW + 100), NOW).is_ok());
    assert_eq!(
        check(&window(NOW + CLOCK_SKEW_SECS + 1, NOW + 100), NOW).err(),
        Some(AuthError::NotYetValid)
    );
}

#[test]
fn lifetime_boundaries() {
    assert_eq!(
        check(&window(NOW, NOW), NOW).err(),
        Some(AuthError::TtlTooLong)
    );
    assert_eq!(
        check(&window(NOW, NOW - 1), NOW).err(),
        Some(AuthError::TtlTooLong)
    );
    assert!(check(&window(NOW, NOW + MAX_TTL_SECS), NOW).is_ok());
    assert_eq!(
        check(&window(NOW, NOW + MAX_TTL_SECS + 1), NOW).err(),
        Some(AuthError::TtlTooLong)
    );
}

#[test]
fn extreme_timestamps_never_panic_or_overflow() {
    let extremes = [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX];
    for iat in extremes {
        for exp in extremes {
            for now in extremes {
                let _ = check(&window(iat, exp), now);
            }
        }
    }
    assert_eq!(
        check(&window(i64::MIN, i64::MAX), NOW).err(),
        Some(AuthError::TtlTooLong)
    );
    let caller = check(&window(i64::MAX - 1, i64::MAX), i64::MAX - 5).unwrap();
    let gate = Gate::Enforced(Some(caller));
    let _ = gate.bind_agent(None, i64::MAX, &|_, _| true);
}

#[test]
fn a_clock_that_goes_backwards_only_rejects_what_is_not_yet_valid() {
    let m = window(NOW, NOW + 600);
    assert_eq!(check(&m, NOW - 1_000).err(), Some(AuthError::NotYetValid));
    assert!(check(&m, NOW + 10).is_ok());
    let caller = check(&m, NOW + 10).unwrap();
    let gate = Gate::Enforced(Some(caller));
    assert!(gate.bind_agent(None, NOW - 5_000, LIVE).is_ok());
}

#[test]
fn wrong_fields_are_each_rejected() {
    let mut keyed = claims("s1", "/p", NOW, NOW + 600, "j");
    keyed["kid"] = "other".into();
    let unknown = sign_payload(&keyed.to_string());
    assert_eq!(check(&unknown, NOW).err(), Some(AuthError::UnknownKey));
    for (field, value, want) in [
        ("aud", "x", AuthError::WrongAudience),
        ("iss", "x", AuthError::WrongIssuer),
    ] {
        let mut c = claims("s1", "/p", NOW, NOW + 600, "j");
        c[field] = value.into();
        assert_eq!(check(&sign_payload(&c.to_string()), NOW).err(), Some(want));
    }
    let mut missing = claims("s1", "/p", NOW, NOW + 600, "j");
    missing.as_object_mut().unwrap().remove("jti");
    assert_eq!(
        check(&sign_payload(&missing.to_string()), NOW).err(),
        Some(AuthError::Malformed)
    );
}

#[test]
fn extra_claim_fields_are_ignored_because_the_issuer_signed_them() {
    let mut c = claims("s1", "/p", NOW, NOW + 600, "j");
    c["extra"] = "x".into();
    assert!(check(&sign_payload(&c.to_string()), NOW).is_ok());
}

#[test]
fn duplicate_keys_in_the_payload_are_rejected() {
    let payload = format!(
        r#"{{"v":1,"iss":"{ISSUER}","aud":"{AUDIENCE}","sub":"s1","agent":"orchestrator","project":"/p","iat":{NOW},"exp":{},"jti":"a","jti":"b","kid":"k1"}}"#,
        NOW + 600
    );
    assert_eq!(
        check(&sign_payload(&payload), NOW).err(),
        Some(AuthError::Malformed)
    );
}

#[test]
fn malformed_truncated_and_flipped_credentials_are_rejected() {
    let m = window(NOW, NOW + 600);
    let (head, tail) = m.credential.rsplit_once('.').unwrap();
    let cases = [
        format!("{head}.{}", &tail[..tail.len() - 2]),
        format!("{head}.{}zz", &tail[..tail.len() - 2]),
        format!("{head}.{}", &tail[..tail.len() - 1]),
        format!("{head}.{tail}.extra"),
        m.credential.replacen("a2a1", "a2a2", 1),
    ];
    for bad in cases {
        let got = check(
            &Minted {
                credential: bad.clone(),
                keys_line: m.keys_line.clone(),
            },
            NOW,
        );
        assert!(got.is_err(), "{bad}");
    }
    let mut sig: Vec<char> = tail.chars().collect();
    sig[0] = if sig[0] == '0' { '1' } else { '0' };
    let flipped_sig = format!("{head}.{}", sig.into_iter().collect::<String>());
    assert_eq!(
        check(
            &Minted {
                credential: flipped_sig,
                keys_line: m.keys_line.clone()
            },
            NOW
        )
        .err(),
        Some(AuthError::BadSignature)
    );
    let mut body: Vec<char> = head.chars().collect();
    let at = body.len() - 3;
    body[at] = if body[at] == '0' { '1' } else { '0' };
    let flipped_body = format!("{}.{tail}", body.into_iter().collect::<String>());
    assert!(
        check(
            &Minted {
                credential: flipped_body,
                keys_line: m.keys_line.clone()
            },
            NOW
        )
        .is_err()
    );
}

#[test]
fn a_third_trusted_key_is_refused() {
    let line = |n: u8| {
        let key = ed25519_dalek::SigningKey::from_bytes(&[n; 32]).verifying_key();
        let hex: String = key.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("k{n} {hex}")
    };
    let text = format!("{}\n{}\n{}", line(1), line(2), line(3));
    assert_eq!(
        TrustedKeys::parse(&text, "").err(),
        Some(AuthError::Malformed)
    );
}

#[test]
fn garbage_and_bit_flips_never_panic() {
    let m = window(NOW, NOW + 600);
    let keys = TrustedKeys::parse(&m.keys_line, "").unwrap();
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for _ in 0..500 {
        let len = next() % 300;
        let junk: String = (0..len)
            .map(|_| char::from_u32((next() % 0x2FF) as u32).unwrap_or('x'))
            .collect();
        for text in [
            junk.clone(),
            format!("a2a1.{junk}.{junk}"),
            format!("a2a1.{}.{}", "ab".repeat(len), "cd".repeat(len)),
        ] {
            let _ = authenticate_connection(&text, &keys, &Registry::default(), NOW, LIVE);
        }
        let mut bytes = m.credential.clone().into_bytes();
        let at = next() % bytes.len();
        bytes[at] ^= 1 << (next() % 7);
        if let Ok(text) = String::from_utf8(bytes) {
            let _ = authenticate_connection(&text, &keys, &Registry::default(), NOW, LIVE);
        }
    }
}

#[test]
fn a_restarted_hub_forgets_replay_memory_but_the_ttl_still_bounds_the_credential() {
    let m = window(NOW, NOW + 600);
    let keys = TrustedKeys::parse(&m.keys_line, "").unwrap();
    let first = Registry::default();
    assert!(authenticate_connection(&m.credential, &keys, &first, NOW, LIVE).is_ok());
    assert_eq!(
        authenticate_connection(&m.credential, &keys, &first, NOW, LIVE).err(),
        Some(AuthError::Replayed)
    );
    let after_restart = Registry::default();
    assert!(authenticate_connection(&m.credential, &keys, &after_restart, NOW + 1, LIVE).is_ok());
    let past_ttl = NOW + 600 + CLOCK_SKEW_SECS + 1;
    assert_eq!(
        authenticate_connection(&m.credential, &keys, &Registry::default(), past_ttl, LIVE).err(),
        Some(AuthError::Expired)
    );
}

#[test]
fn eight_threads_with_one_credential_give_exactly_one_success() {
    let m = window(NOW, NOW + 600);
    let keys = Arc::new(TrustedKeys::parse(&m.keys_line, "").unwrap());
    let registry = Arc::new(Registry::default());
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (keys, registry, cred) = (keys.clone(), registry.clone(), m.credential.clone());
                scope.spawn(move || authenticate_connection(&cred, &keys, &registry, NOW, LIVE))
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(AuthError::Replayed)))
            .count(),
        7
    );
}

#[test]
fn a_full_registry_refuses_new_credentials_and_never_evicts_a_live_one() {
    let registry = Registry::default();
    for i in 0..REGISTRY_CAPACITY {
        registry.register(&format!("j{i}"), NOW + 600, NOW).unwrap();
    }
    assert_eq!(
        registry.register("new", NOW + 600, NOW),
        Err(AuthError::RegistryFull)
    );
    assert_eq!(
        registry.register("j0", NOW + 600, NOW),
        Err(AuthError::Replayed)
    );
    assert_eq!(
        registry.register("new", NOW + 600, NOW + 600 + CLOCK_SKEW_SECS),
        Err(AuthError::RegistryFull)
    );
    assert!(
        registry
            .register("new", NOW + 5_000, NOW + 600 + CLOCK_SKEW_SECS + 1)
            .is_ok()
    );
}

#[test]
fn a_registry_with_extreme_expiries_does_not_overflow() {
    let registry = Registry::default();
    registry.register("max", i64::MAX, NOW).unwrap();
    assert_eq!(
        registry.register("max", i64::MAX, i64::MAX),
        Err(AuthError::Replayed)
    );
}

#[test]
fn revocation_lists_skip_comments_and_blank_lines_and_cap_their_entries() {
    use super::revocation::{MAX_LIST_ENTRIES, parse_list};
    let ids = parse_list("# note\n\n  a  \nb\n#c\na\n").unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains("a") && ids.contains("b"));
    let full: String = (0..MAX_LIST_ENTRIES).map(|i| format!("j{i}\n")).collect();
    assert_eq!(parse_list(&full).unwrap().len(), MAX_LIST_ENTRIES);
    assert!(parse_list(&format!("{full}one-more\n")).is_none());
}

#[test]
fn a_revoked_kid_is_refused_at_authentication_before_the_replay_registry_is_touched() {
    let m = window(NOW, NOW + 600);
    let keys = TrustedKeys::from_sets(
        &m.keys_line,
        std::collections::HashSet::new(),
        ["k1".to_string()].into(),
    )
    .unwrap();
    let registry = Registry::default();
    assert_eq!(
        authenticate_connection(&m.credential, &keys, &registry, NOW, LIVE).err(),
        Some(AuthError::Revoked)
    );
    assert_eq!(
        registry.register("j", NOW + 600, NOW),
        Ok(()),
        "the jti was not marked as used"
    );
}
