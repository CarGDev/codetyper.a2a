use super::*;

const REPORT: &str = "STATUS: input-required\nSUMMARY: stuck\nBLOCKERS: which way?\n1) split (default)\n2) \u{1b}[1mmerge\nFILES: a.rs";

#[test]
fn every_option_and_default_of_the_blockers_is_kept() {
    assert_eq!(
        question_text(REPORT, "[]"),
        "which way?\n1) split (default)\n2) merge"
    );
}

#[test]
fn blockers_in_the_artifact_are_used_when_the_message_has_none() {
    let artifacts = serde_json::json!([{"parts":[{"text":REPORT}]}]).to_string();
    let got = question_text("STATUS: input-required, see artifact", &artifacts);
    assert!(got.contains("1) split (default)"), "{got}");
}

#[test]
fn a_plain_question_stays_whole_however_long() {
    let long = format!("Which?\n{}", "word ".repeat(500));
    assert_eq!(question_text(&long, "[]"), long.trim());
    assert_eq!(
        question_text("a\nBLOCKERS: none", "[]"),
        "a\nBLOCKERS: none"
    );
}
