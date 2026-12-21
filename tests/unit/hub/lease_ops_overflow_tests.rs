use super::*;

#[test]
fn a_huge_lease_length_is_capped_and_never_overflows_or_lands_in_the_past() {
    let capped = lease_deadline_for(u64::MAX);
    let past_the_cap = lease_deadline_for(1 << 63);
    let now = crate::hub::db::now();
    assert!(
        capped > now && past_the_cap > now,
        "{capped} {past_the_cap} {now}"
    );
    assert_eq!(&capped[..10], &lease_deadline_for(MAX_LEASE_SECS)[..10]);
}
