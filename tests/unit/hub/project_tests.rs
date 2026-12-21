use super::*;

#[test]
fn the_git_cache_is_bounded_and_long_paths_never_probe_git() {
    for n in 0..(MAX_CACHE_ENTRIES + 40) {
        let _ = git_root(&format!("/no/such/bound-{n}"));
    }
    assert!(cache_len() <= MAX_CACHE_ENTRIES, "{}", cache_len());
    let long = format!("/{}", "a".repeat(MAX_PROBE_DIR_BYTES + 1));
    let before = cache_len();
    assert_eq!(git_root(&long), None);
    assert_eq!(
        cache_len(),
        before,
        "an oversized path is not cached or probed"
    );
    assert!(same_project(&long, &long), "exact equality still holds");
    assert!(!same_project(&long, &format!("{long}x")));
}

#[test]
fn identity_rules() {
    assert!(!same_project("", "/x"));
    assert!(same_project("/no/such/dir", "/no/such/dir"));
    assert!(!same_project("/no/such/a", "/no/such/b"));
    assert_eq!(project_root(""), None);
    assert_eq!(
        project_root("/no/such/dir").as_deref(),
        Some("/no/such/dir")
    );
    let here = env!("CARGO_MANIFEST_DIR");
    assert!(same_project(here, &format!("{here}/src")));
}
