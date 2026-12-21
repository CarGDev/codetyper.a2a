use super::*;

#[test]
fn the_exit_code_decides_and_the_evidence_is_the_cleaned_end_of_the_output() {
    let dir = std::env::temp_dir();
    let dir = dir.to_str();
    let (passed, evidence) = run(
        "echo all good; echo token=hunter2secret",
        dir,
        Duration::from_secs(10),
    );
    assert!(
        passed && evidence.starts_with("exit 0:") && evidence.contains("all good"),
        "{evidence}"
    );
    assert!(!evidence.contains("hunter2secret"), "{evidence}");
    let (passed, evidence) = run(
        "echo 2 tests failed >&2; exit 3",
        dir,
        Duration::from_secs(10),
    );
    assert!(
        !passed && evidence.starts_with("exit 3:") && evidence.contains("2 tests failed"),
        "{evidence}"
    );
}

#[test]
fn a_check_that_hangs_or_has_no_folder_fails_with_the_reason() {
    let (passed, evidence) = run(
        "sleep 30",
        std::env::temp_dir().to_str(),
        Duration::from_millis(300),
    );
    assert!(!passed && evidence.contains("did not finish"), "{evidence}");
    let (passed, evidence) = run(
        "true",
        Some("/no/such/folder/anywhere"),
        Duration::from_secs(1),
    );
    assert!(
        !passed && evidence.contains("no existing folder"),
        "{evidence}"
    );
    assert!(!run("true", None, Duration::from_secs(1)).0);
}
