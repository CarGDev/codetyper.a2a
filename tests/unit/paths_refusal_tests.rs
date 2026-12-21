use super::*;

#[test]
fn the_live_legacy_refusal_keeps_its_prefix_and_names_safe_context_only() {
    assert!(
        LEGACY_LIVE_REFUSAL.starts_with("legacy dispatcher is still running; migration refused")
    );
    assert!(LEGACY_LIVE_REFUSAL.contains("destination_touched=false"));
    assert!(!LEGACY_LIVE_REFUSAL.contains('/'));
}
