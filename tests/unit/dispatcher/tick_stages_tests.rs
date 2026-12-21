use super::*;

#[test]
fn the_same_error_is_printed_once_per_minute() {
    let (mut log, start) = (ErrorLog::default(), Instant::now());
    assert!(log.admit("boom", start));
    assert!(!log.admit("boom", start + Duration::from_secs(1)));
    assert!(!log.admit("boom", start + Duration::from_secs(59)));
    assert!(log.admit("boom", start + Duration::from_secs(60)));
}

#[test]
fn distinct_errors_are_each_printed() {
    let (mut log, start) = (ErrorLog::default(), Instant::now());
    assert!(log.admit("one", start));
    assert!(log.admit("two", start));
    assert!(!log.admit("one", start));
}

#[test]
fn the_memory_of_printed_errors_is_bounded() {
    let (mut log, start) = (ErrorLog::default(), Instant::now());
    for n in 0..(ERROR_LOG_CAPACITY * 3) {
        assert!(log.admit(&format!("error {n}"), start));
    }
    assert!(log.last_printed.len() <= ERROR_LOG_CAPACITY);
}
