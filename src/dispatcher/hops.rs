//! The hop cap: how many agent-to-agent wake-ups a context may chain before the user must continue.
use super::*;

impl Dispatcher {
    /// Only agent-to-agent wake-ups count; no-session / baseline / stall rows do not.
    pub(super) fn hops(&self, context_id: &str) -> R<i64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM nudges WHERE context_id = ? AND kind IN ('assignee','requester') AND status IN ('claimed','delivered')",
                [context_id],
                |r| r.get(0),
            )
            .map_err(e)
    }

    pub(super) fn allowed_hops(&self, context_id: &str) -> i64 {
        let grants: i64 = self
            .conn
            .query_row(
                "SELECT grants FROM hop_allow WHERE context_id = ?",
                [context_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        self.cfg.max_hops * (1 + grants)
    }

    /// Once per cap level: log, and tell the user through the newest open task of the context.
    pub(super) fn announce_cap(&self, t: &TaskRow, n: i64, allowed: i64) -> R<()> {
        let notified: Option<i64> = self
            .conn
            .query_row(
                "SELECT notified_level FROM hop_allow WHERE context_id = ?",
                [&t.context_id],
                |r| r.get(0),
            )
            .ok();
        if notified.is_some_and(|l| l >= allowed) {
            return Ok(());
        }
        let open = db::tasks(
            &self.conn,
            "WHERE context_id = ? AND state IN ('submitted','working','input-required','auth-required') ORDER BY updated_at DESC",
            &[&t.context_id],
        )?
        .into_iter()
        .next();
        let Some(open) = open else {
            log(&format!(
                "context {}: no open task to carry the hop_cap notice; use: oc continue {}",
                t.context_id, t.context_id
            ));
            return self.mark_cap_notified(&t.context_id, allowed);
        };
        self.event(&open, "hop_cap", "dispatcher", &format!("{n}/{allowed}"));
        self.post_marked_message(
            &open,
            "input-required",
            &format!(
                "hop_cap: context {} reached {n} hops; reply 'continue' to allow {} more, or cancel",
                t.context_id, self.cfg.max_hops
            ),
            Some(super::lease_sweep::HOP_CAP_MARKER_VALUE),
        )?;
        log(&format!(
            "hop cap ({allowed}) reached for context {} ({n} hops); work is paused until \"continue\"",
            t.context_id
        ));
        // given only once it was posted: a failed post is tried again on the next poll
        self.mark_cap_notified(&t.context_id, allowed)
    }

    fn mark_cap_notified(&self, context_id: &str, allowed: i64) -> R<()> {
        self.conn
            .execute(
                "INSERT INTO hop_allow (context_id, notified_level, updated_at) VALUES (?, ?, strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(context_id) DO UPDATE SET notified_level = excluded.notified_level, updated_at = excluded.updated_at",
                params![context_id, allowed],
            )
            .map_err(e)?;
        Ok(())
    }

    /// A requester reply containing "continue" on a capped context raises the allowance by MAX_HOPS.
    pub(super) fn check_continue(&self) -> R<()> {
        let cont = Regex::new(r"(?i)\bcontinue\b").unwrap();
        let rows = db::tasks(
            &self.conn,
            "WHERE state = 'submitted' AND updated_at > ?",
            &[&iso_ago_ms(86_400_000)],
        )?;
        for t in rows {
            let Ok((notified, last)) = self.conn.query_row(
                "SELECT notified_level, last_continue_msg FROM hop_allow WHERE context_id = ?",
                [&t.context_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
            ) else {
                continue;
            };
            if notified < self.allowed_hops(&t.context_id) {
                continue; // not currently capped
            }
            let Ok(m) = serde_json::from_str::<Value>(t.status_message.as_deref().unwrap_or("{}"))
            else {
                continue;
            };
            let msg_id = m["messageId"].as_str().unwrap_or("");
            if m["role"] != "user" || m["from"] == "dispatcher" || last.as_deref() == Some(msg_id) {
                continue;
            }
            if !cont.is_match(&status_text(&t)) {
                continue;
            }
            self.conn
                .execute(
                    "UPDATE hop_allow SET grants = grants + 1, last_continue_msg = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE context_id = ?",
                    params![msg_id, t.context_id],
                )
                .map_err(e)?;
            log(&format!(
                "context {}: \"continue\" received; allowance now {} hops",
                t.context_id,
                self.allowed_hops(&t.context_id)
            ));
        }
        Ok(())
    }
}
