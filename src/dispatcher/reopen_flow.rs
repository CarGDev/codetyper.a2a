//! The reopen side of a pending requester result: open an orchestrator session once, within the caps, park the row
//! while it appears, and end it when the folder cannot be used. Every write to a row is guarded by its status, so a
//! row that was ended (given up, cancelled with `oc cancel`) can never be spent or revived here.
use super::nudges::iso_after_ms;
use super::pending::{self, backoff_ms};
use super::pending_flow::{PENDING_MARKER, PENDING_NOTE};
use super::posting::short_id;
use super::*;
use std::path::Path;

/// How long a row waits after a reopen before it is judged: longer than the opener may run, so a row is never given
/// up while the opener can still succeed.
pub(super) const REOPEN_WAIT_MS: u64 = reopen::OPEN_TIMEOUT_MS + 15_000;

// Checked at compile time in production builds, not only in tests: a shorter wait would judge rows too early.
const _: () = assert!(REOPEN_WAIT_MS > reopen::OPEN_TIMEOUT_MS);

/// How long a row waits after the opener could not even be started: nothing is coming, so the next look ends it.
const SPAWN_FAILED_WAIT_MS: u64 = 20_000;

/// How far back reopens count towards the per-folder cap.
const FOLDER_CAP_WINDOW_MS: i64 = 3_600_000;

/// The same event (task, kind, detail) is written at most once in this time, so a row that parks again and again for
/// one reason leaves one event, not one per retry.
const EVENT_REPEAT_MS: i64 = 3_600_000;

/// Parks for a missing or unusable folder before the row is ended.
const FOLDER_PARKS_BEFORE_GIVE_UP: u32 = 5;

pub(super) const REOPENING: &str = "reopening orchestrator session";
pub(super) const NO_FOLDER: &str = "no folder to reopen";
pub(super) const FOLDER_UNUSABLE: &str = "folder cannot be used";
pub(super) const COULD_NOT_RECORD: &str = "could not record the reopen";
pub(super) const SESSION_APPEARED: &str = "a session appeared";
pub(super) const SPAWN_FAILED: &str = "could not reopen a session";
pub(super) const FOLDER_UNAVAILABLE: &str = "project folder unavailable";
const GAVE_UP_NOTE: &str = "result stays in the hub; run oc status or reopen an orchestrator tab";

/// The folder as the cap counts it: the canonical path, else (the folder is gone or unreadable) the same path written
/// without `.`, `..` and trailing slashes. The flag says whether it is canonical, i.e. whether an opener may run for it.
pub(super) fn folder_key(dir: &str) -> (String, bool) {
    if let Ok(canonical) = std::fs::canonicalize(dir) {
        return (canonical.display().to_string(), true);
    }
    let path = std::path::Path::new(dir);
    let absolute = match path.is_absolute() {
        true => path.to_path_buf(),
        false => std::env::current_dir().unwrap_or_default().join(path),
    };
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for component in absolute.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(part.to_os_string()),
            std::path::Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    let joined: std::path::PathBuf = parts.iter().collect();
    (format!("/{}", joined.display()), false)
}

/// A task's folder, resolved once per evaluation: as given, as the cap counts it, and whether an opener may run for it.
pub(super) struct Folder {
    pub raw: String,
    pub key: String,
    pub canonical: bool,
}

impl Folder {
    pub(super) fn of(dir: &str) -> Folder {
        let (key, canonical) = folder_key(dir);
        Folder {
            raw: dir.to_string(),
            key,
            canonical,
        }
    }
}

const LIVE_ROW: &str = "status IN ('pending','claimed')";

impl Dispatcher {
    /// The rules say a reopen is next: unless the facts forbid it (switched off, not the orchestrator, not opencode,
    /// hop-capped), do it; otherwise the row waits with the reason.
    pub(super) fn reopen_or_park(
        &self,
        t: &TaskRow,
        key: &str,
        folder: Option<&Folder>,
        misses: u32,
    ) -> R<()> {
        let backend = self.backend_for_task(t, &t.from_agent).name();
        let wait = backoff_ms(misses);
        if let Some(why) = reopen::veto_for(&t.from_agent, backend, self.cfg.reopen) {
            return self.park(t, key, &why, wait);
        }
        if self.cap_holds(t)? {
            return self.park(t, key, pending::HoldReason::HopCap.reason(), wait);
        }
        self.reopen_row(t, key, folder, misses)
    }

    /// Reopens recorded for this folder in the last hour; the event is written before each spawn, so a crash cannot
    /// make the count (and the cap) forget a spawn.
    pub(super) fn folder_reopens_last_hour(&self, folder: Option<&Folder>) -> R<u32> {
        let Some(folder) = folder else {
            return Ok(0);
        };
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'reopen' AND detail = ? AND ts > ?",
                params![folder.key, db::iso_ago_ms(FOLDER_CAP_WINDOW_MS)],
                |r| r.get(0),
            )
            .map_err(e)?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Open an orchestrator session for this row, at most once: look again right before (a tab a person opened in the
    /// meantime wins), record the attempt (compare-and-set, so two dispatchers cannot both spawn), write the event,
    /// park the row for the new session to appear, and only then start the opener. A failed start is an event and a
    /// short wait, never a retry: the next evaluation judges the row.
    pub(super) fn reopen_row(
        &self,
        t: &TaskRow,
        key: &str,
        folder: Option<&Folder>,
        misses: u32,
    ) -> R<()> {
        let Some(folder) = folder else {
            return self.folder_unavailable(t, key, NO_FOLDER, misses);
        };
        let dir = Some(folder.raw.as_str());
        if self.requester_session_count(t, dir)? > 0 || self.requester_session(t, dir)?.is_some() {
            // a session exists now: deliver on the next pass instead of opening a second one
            return self.release_pending(key, SESSION_APPEARED);
        }
        if !folder.canonical {
            self.event_once(t, "reopen_failed", "the folder cannot be used");
            return self.folder_unavailable(t, key, FOLDER_UNUSABLE, misses);
        }
        match self.spend_reopen(t, key, &folder.key) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(err) => {
                log(&format!(
                    "task {}: could not record the reopen: {err}",
                    short_id(&t.id)
                ));
                return self.park(t, key, COULD_NOT_RECORD, backoff_ms(misses));
            }
        }
        self.park(t, key, REOPENING, REOPEN_WAIT_MS)?;
        // the canonical path as resolved above: the opener only checks it, it does not resolve it again
        if let Err(err) = self
            .reopener
            .reopen(Path::new(&folder.key), &t.from_agent, &t.context_id)
        {
            let why: String = first_line(&err).chars().take(200).collect();
            self.event_once(t, "reopen_failed", &why);
            log(&format!(
                "task {}: could not reopen a session: {why}",
                short_id(&t.id)
            ));
            return self.park(t, key, SPAWN_FAILED, SPAWN_FAILED_WAIT_MS);
        }
        Ok(())
    }

    /// The folder is missing or cannot be used: park with the growing backoff, and after
    /// `FOLDER_PARKS_BEFORE_GIVE_UP` misses end the row instead of waiting for a folder that is not coming back.
    fn folder_unavailable(&self, t: &TaskRow, key: &str, reason: &str, misses: u32) -> R<()> {
        if misses >= FOLDER_PARKS_BEFORE_GIVE_UP {
            return self.give_up_pending(t, key, FOLDER_UNAVAILABLE);
        }
        self.park(t, key, reason, backoff_ms(misses))
    }

    /// Spend the row's single reopen and write the `reopen` event of the folder in ONE transaction, so a crash can
    /// neither spend the attempt without the folder cap seeing it nor count one that was not spent. `false` = another
    /// dispatcher spent it first, or the row is no longer live (ended rows are never spent).
    fn spend_reopen(&self, t: &TaskRow, key: &str, folder: &str) -> Result<bool, String> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|err| err.to_string())?;
        let won = tx
            .execute(
                &format!("UPDATE nudges SET reopen_attempts = 1 WHERE key = ? AND reopen_attempts = 0 AND {LIVE_ROW}"),
                [key],
            )
            .map_err(|err| err.to_string())?;
        if won != 1 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO events (ts, task_id, context_id, kind, agent, detail) VALUES (?, ?, ?, 'reopen', 'dispatcher', ?)",
            params![now(), t.id, t.context_id, folder],
        )
        .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(true)
    }

    /// A session appeared: the row is delivered on the next pass. Only a live row moves; an ended one stays ended.
    fn release_pending(&self, key: &str, reason: &str) -> R<()> {
        self.conn
            .execute(
                &format!("UPDATE nudges SET status='pending', next_attempt_at=?, last_error=?, updated_at=?, claimed_by=NULL, claim_expires_at=NULL WHERE key=? AND {LIVE_ROW}"),
                params![now(), reason, now(), key],
            )
            .map_err(e)?;
        Ok(())
    }

    /// The reopen did not produce a session: the row ends, with an event, the reason in the row and a note the
    /// requester can read in the task history. A row that already ended is left alone (no second event or note).
    pub(super) fn give_up_pending(&self, t: &TaskRow, key: &str, reason: &str) -> R<()> {
        let ended = self
            .conn
            .execute(
                &format!("UPDATE nudges SET status='dead', reason=?, last_error=?, updated_at=?, claimed_by=NULL, claim_expires_at=NULL WHERE key=? AND {LIVE_ROW}"),
                params![reason, reason, now(), key],
            )
            .map_err(e)?;
        if ended != 1 {
            return Ok(());
        }
        self.event(t, "pending_gave_up", "dispatcher", reason);
        log(&format!(
            "task {}: giving up on the requester ({reason}); the result stays in the hub",
            short_id(&t.id)
        ));
        self.note_in_history(t, GAVE_UP_NOTE, PENDING_MARKER);
        Ok(())
    }

    /// Park a live row as `pending` for `delay_ms`. An ended row is never revived: no update matches it, so no event,
    /// log line or note is written either.
    pub(super) fn park(&self, t: &TaskRow, key: &str, reason: &str, delay_ms: u64) -> R<()> {
        let first = self
            .conn
            .execute(
                &format!("UPDATE nudges SET pending_since = ? WHERE key = ? AND pending_since IS NULL AND {LIVE_ROW}"),
                params![now(), key],
            )
            .map_err(e)?
            == 1;
        let parked = self
            .conn
            .execute(
                &format!("UPDATE nudges SET status='pending', next_attempt_at=?, reason=?, last_error=?, updated_at=?, claimed_by=NULL, claim_expires_at=NULL WHERE key=? AND {LIVE_ROW}"),
                params![iso_after_ms(delay_ms as i64), reason, reason, now(), key],
            )
            .map_err(e)?;
        if parked != 1 {
            return Ok(());
        }
        if self.event_once(t, "no_session", reason) {
            log(&format!(
                "task {}: no open session for requester {} ({reason}); the result waits and is retried",
                short_id(&t.id),
                t.from_agent
            ));
        }
        if first {
            self.note_in_history(t, PENDING_NOTE, PENDING_MARKER);
        }
        Ok(())
    }

    /// Write the event unless the same one (task, kind, detail) was written within `EVENT_REPEAT_MS`; says whether it did.
    fn event_once(&self, t: &TaskRow, kind: &str, detail: &str) -> bool {
        let seen = db::exists(
            &self.conn,
            "SELECT 1 FROM events WHERE task_id = ? AND kind = ? AND detail = ? AND ts > ?",
            &[&t.id, kind, detail, &db::iso_ago_ms(EVENT_REPEAT_MS)],
        );
        if seen {
            return false;
        }
        let agent = if kind == "no_session" {
            &t.from_agent
        } else {
            "dispatcher"
        };
        self.event(t, kind, agent, detail);
        true
    }
}
