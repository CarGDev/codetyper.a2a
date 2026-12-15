//! The compact report an A2A worker sends back, as the dispatcher states it in the task prompt. The same
//! five fields are pinned in every agent template by `docs/report-back.md`.

pub const REPORT_FIELDS: &str =
    "STATUS, SUMMARY (<=8 lines), FILES (path:line), EVIDENCE (command: result), BLOCKERS";

/// Only the orchestrator talks to the user: every other agent's chat reply is one token.
pub const CHAT_RULE: &str = "Chat reply: exactly one lowercase token (send | failed | updated | done); everything else via A2A.";

/// Longest assignee-prompt tail, in bytes; keeps every task prompt short.
pub const ASSIGNEE_TAIL_MAX_BYTES: usize = 360;

/// Appended to the assignee prompt: how to report and that a blocking choice is relayed complete.
pub fn assignee_tail() -> String {
    format!(
        " Report as {REPORT_FIELDS}; ask only when no safe default exists, and relay any blocking choice complete. {CHAT_RULE}"
    )
}

/// Appended to the requester wake.
pub fn requester_tail() -> &'static str {
    " Relay any blocking choice to the user complete."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_fields_in_order_and_summary_limit() {
        let positions: Vec<usize> = ["STATUS", "SUMMARY", "FILES", "EVIDENCE", "BLOCKERS"]
            .iter()
            .map(|field| REPORT_FIELDS.find(field).expect(field))
            .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{REPORT_FIELDS}"
        );
        assert!(REPORT_FIELDS.contains("8 lines"), "{REPORT_FIELDS}");
    }

    #[test]
    fn tails_carry_the_fields_and_the_blocking_choice_rule() {
        let assignee = assignee_tail();
        assert!(assignee.contains(REPORT_FIELDS), "{assignee}");
        assert!(assignee.contains("blocking choice"), "{assignee}");
        assert!(
            assignee.contains("ask only when no safe default exists"),
            "{assignee}"
        );
        assert!(
            assignee.len() <= ASSIGNEE_TAIL_MAX_BYTES,
            "{} bytes",
            assignee.len()
        );
        assert!(assignee.contains(CHAT_RULE), "{assignee}");
        for token in [
            "send",
            "failed",
            "updated",
            "done",
            "everything else via A2A",
        ] {
            assert!(assignee.contains(token), "{assignee}");
        }
        assert!(requester_tail().contains("blocking choice"));
        assert!(!assignee.contains('\n') && !requester_tail().contains('\n'));
    }

    #[test]
    fn the_chat_rule_matches_the_shared_report_back_block() {
        let doc = include_str!("../../docs/report-back.md");
        let chat_line = doc
            .lines()
            .find(|line| line.starts_with("- Chat reply:"))
            .expect("docs/report-back.md has a chat reply line");
        for rule in [chat_line, CHAT_RULE] {
            for phrase in [
                "exactly one lowercase token",
                "everything else via A2A",
                "send",
                "updated",
                "done",
                "failed",
            ] {
                assert!(rule.contains(phrase), "{phrase} missing from {rule}");
            }
        }
    }

    #[test]
    fn the_heartbeat_rule_in_the_docs_names_the_tool_and_the_period() {
        let doc = include_str!("../../docs/report-back.md");
        let rule = doc
            .lines()
            .find(|line| line.starts_with("- Lease:"))
            .expect("docs/report-back.md has a lease line");
        assert!(rule.contains("heartbeat_task"), "{rule}");
        assert!(
            rule.contains(&format!("every {} s", crate::hub::lease::HEARTBEAT_SECS)),
            "the rule and HEARTBEAT_SECS agree: {rule}"
        );
        assert!(
            rule.contains("input-required") && rule.contains("finish"),
            "{rule}"
        );
        assert!(
            rule.contains("never call `a2a_heartbeat_task`"),
            "a dispatched turn spends no call on heartbeats: {rule}"
        );
    }
}
