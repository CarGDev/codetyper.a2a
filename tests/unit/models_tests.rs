use super::*;
fn avail(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn policy_violations_are_reported_not_enforced() {
    let dir = std::env::temp_dir().join(format!("a2a-pol-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a2a")).unwrap();
    std::fs::write(
        dir.join("a2a/model-policy.json"),
        r#"{"default":"p/ok","allow":{"p/ok":"cheap"},"denyPatterns":["opus"]}"#,
    )
    .unwrap();
    let ch = BTreeMap::from([
        (
            "architect".to_string(),
            Some("p/claude-opus-5.5".to_string()),
        ),
        ("brain".to_string(), Some("p/ok".to_string())),
        ("x".to_string(), None),
    ]);
    let v = policy_violations(&dir, &ch);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(
        v[0].starts_with("architect:") && v[0].contains("opus"),
        "{v:?}"
    );
    assert!(
        policy_violations(&dir.join("nowhere"), &ch).is_empty(),
        "no policy file, no notes"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
