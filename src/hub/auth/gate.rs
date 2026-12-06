//! Per-connection authorization gate and its decisions.
use super::file::take_one_shot;
use super::keys::{Registry, TrustedKeys, authenticate_connection};
use super::revocation::LiveRevocations;
use super::trusted_file::read_trusted_keys;
use super::{AuthenticatedCaller, CLOCK_SKEW_SECS, PRIMARY_AGENT};
use std::path::Path;

/// True for the primary's name and for spellings that differ only in case, whitespace or control
/// characters: later comparisons are exact, so such a row must never be able to pass for the primary.
fn names_the_primary(name: &str) -> bool {
    let core = name.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    core.to_lowercase() == PRIMARY_AGENT
}

/// An explicit set (not a Unicode category) of invisible format characters that must not appear in
/// an agent name under an enforced gate, because a name carrying one cannot be told from another
/// by eye: U+00AD, U+0600-U+0605, U+061C, U+06DD, U+070F, U+08E2, U+180E, U+200B-U+200F,
/// U+202A-U+202E, U+2060-U+2064, U+2066-U+206F, U+FEFF, U+FFF9-U+FFFB, U+E0001 and the tag
/// characters U+E0020-U+E007F. Other lookalikes are distinct, non-primary names (accepted).
fn is_invisible_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// Per-connection authorization state, decided once at connection setup.
#[derive(Clone, Debug)]
pub enum Gate {
    /// No trusted-keys file: legacy behavior.
    Open,
    /// Keys configured: orchestrator-role actions need the authenticated caller.
    Enforced(Option<AuthenticatedCaller>),
}

impl Gate {
    /// Re-checked on every gated call: the credential must still be inside its validity window and
    /// the primary session must still be live, so expiry, logout and a session that registers
    /// after the hub started are all honored without trusting connection-setup state.
    fn current(
        &self,
        now: i64,
        live: &dyn Fn(&str, &str) -> bool,
    ) -> Result<Option<&AuthenticatedCaller>, &'static str> {
        let Gate::Enforced(caller) = self else {
            return Ok(None);
        };
        let caller = caller
            .as_ref()
            .ok_or("primary session could not be validated")?;
        if now > caller.exp.saturating_add(CLOCK_SKEW_SECS) {
            return Err("credential expired");
        }
        if let Some(lists) = &caller.revocations {
            match lists.revokes(&caller.jti, &caller.kid) {
                Ok(false) => {}
                Ok(true) => return Err("credential revoked"),
                Err(()) => return Err("primary session could not be validated"),
            }
        }
        if !live(&caller.session, &caller.project) {
            return Err("primary session could not be validated");
        }
        Ok(Some(caller))
    }

    pub fn may_create(
        &self,
        from: &str,
        request_dir: Option<&str>,
        now: i64,
        live: &dyn Fn(&str, &str) -> bool,
    ) -> Result<(), String> {
        let Some(caller) = self
            .current(now, live)
            .map_err(|e| format!("task creation denied: {e}"))?
        else {
            return Ok(());
        };
        if caller.agent != from {
            return Err("task creation denied: caller is not the primary orchestrator".into());
        }
        let dir = request_dir.ok_or("task creation denied: project directory required")?;
        if !crate::hub::project::same_project(&caller.project, dir) {
            return Err(
                "task creation denied: project does not match the authenticated session".into(),
            );
        }
        Ok(())
    }

    /// Acting as the task's requester (re-open by reply, cancel) needs the same authenticated agent.
    pub fn may_act_as_requester(
        &self,
        requester: &str,
        who: &str,
        now: i64,
        live: &dyn Fn(&str, &str) -> bool,
    ) -> Result<(), String> {
        let Some(caller) = self
            .current(now, live)
            .map_err(|e| format!("denied: {e}"))?
        else {
            return Ok(());
        };
        if caller.agent == requester && who == requester {
            return Ok(());
        }
        Err("denied: caller is not the primary orchestrator".into())
    }

    /// Binds the acting agent of claim/update/heartbeat, cancel and a `send_message` reply to the
    /// authenticated caller. With a credential the credential's expiry and session liveness are
    /// re-checked first (same `denied:` texts as the other gated calls), then the `agent` argument
    /// is only compared, never used as identity: absent means the caller, anything else must equal
    /// it exactly. `Open` and `Enforced(None)` pass the argument through unchanged: assignee
    /// processes hold no credential until per-agent credentials exist (U6), so without a credential
    /// the argument stays unauthenticated for these tools.
    pub fn bind_agent<'a>(
        &'a self,
        claimed: Option<&'a str>,
        now: i64,
        live: &dyn Fn(&str, &str) -> bool,
    ) -> Result<Option<&'a str>, String> {
        if !matches!(self, Gate::Enforced(Some(_))) {
            return Ok(claimed);
        }
        let Some(caller) = self
            .current(now, live)
            .map_err(|e| format!("denied: {e}"))?
        else {
            return Ok(claimed);
        };
        match claimed {
            None => Ok(Some(&caller.agent)),
            Some(value) if value == caller.agent => Ok(Some(value)),
            Some(_) => Err("denied: argument does not match the authenticated caller".into()),
        }
    }

    /// Registration under an enforced gate. Names with invisible format characters are refused
    /// outright (they could pass for another name in a listing). The primary agent's name
    /// (`PRIMARY_AGENT`, or any spelling that only differs in case, whitespace or control
    /// characters) is the one a `sessions` row is trusted for, so only the authenticated primary
    /// may write it: with a live credential (expiry and revocation re-checked, same `denied:`
    /// texts as the other gated calls), for its own credential's session and project, and never
    /// for a session that was already retired (`retired(session, project)`), so a logged-out
    /// session cannot be revived. A first registration of a session with no row yet is allowed:
    /// for an OpenCode orchestrator this tool is the only way to write that row. Lookalike names
    /// (other scripts, homoglyphs) are distinct, non-primary rows: accepted, and visible in
    /// `list_agents`. Other names and `Open` are untouched.
    pub fn may_register(
        &self,
        name: &str,
        session: Option<&str>,
        directory: Option<&str>,
        now: i64,
        retired: &dyn Fn(&str, &str) -> bool,
    ) -> Result<(), String> {
        let Gate::Enforced(caller) = self else {
            return Ok(());
        };
        if name.chars().any(is_invisible_format_char) {
            return Err("denied: invalid agent name".into());
        }
        if !names_the_primary(name) {
            // A session row for any agent lives in a project: a credential only writes its own.
            let foreign = match (caller, directory) {
                (Some(c), Some(dir)) => !crate::hub::project::same_project(&c.project, dir),
                _ => false,
            };
            return if foreign {
                Err("denied: directory belongs to another project".into())
            } else {
                Ok(())
            };
        }
        let denied =
            || "denied: the primary agent session is registered by the runtime".to_string();
        let Some(caller) = caller else {
            return Err(denied());
        };
        // Expiry and revocation only: liveness is not required for the first registration.
        self.current(now, &|_, _| true)
            .map_err(|e| format!("denied: {e}"))?;
        let own_session = name == PRIMARY_AGENT
            && caller.agent == PRIMARY_AGENT
            && session == Some(caller.session.as_str())
            && directory.is_some_and(|d| crate::hub::project::same_project(&caller.project, d));
        if !own_session {
            return Err(denied());
        }
        if retired(&caller.session, &caller.project) {
            return Err("denied: primary session retired; start a new session".into());
        }
        Ok(())
    }

    /// The project directories a new task is stored with. Under a credential both
    /// `fromDirectory` and `directory` (each when given) must be the credential's project, and when
    /// only one is given the other is derived from it, so a task can never be filed into another
    /// project's inbox through the field `may_create` did not look at. `Open` and `Enforced(None)`
    /// store what was sent.
    pub fn create_directories<'a>(
        &self,
        from_directory: Option<&'a str>,
        directory: Option<&'a str>,
    ) -> Result<(Option<&'a str>, Option<&'a str>), String> {
        let Gate::Enforced(Some(caller)) = self else {
            return Ok((from_directory, directory));
        };
        for dir in [from_directory, directory].into_iter().flatten() {
            if !crate::hub::project::same_project(&caller.project, dir) {
                return Err("denied: task belongs to another project".into());
            }
        }
        Ok((from_directory.or(directory), directory.or(from_directory)))
    }

    /// Under a credential a task of another project is out of reach. The row's project is its
    /// `from_directory`, else its `directory`; a row with neither (legacy) or a credential without
    /// a project is not compared, and `Open` / `Enforced(None)` never are.
    pub fn may_touch_project(
        &self,
        from_directory: Option<&str>,
        directory: Option<&str>,
    ) -> Result<(), String> {
        let Gate::Enforced(Some(caller)) = self else {
            return Ok(());
        };
        let row = from_directory
            .filter(|d| !d.is_empty())
            .or(directory.filter(|d| !d.is_empty()));
        match row {
            Some(dir) if !caller.project.is_empty() => {
                if crate::hub::project::same_project(&caller.project, dir) {
                    Ok(())
                } else {
                    Err("denied: task belongs to another project".into())
                }
            }
            _ => Ok(()),
        }
    }

    /// Build the gate for a connection. No keys file means `Open`; any other problem with the
    /// keys, revocation list or credential means `Enforced(None)` (fail closed). The session row is
    /// checked per call (`current`), not here, so start-up order does not matter.
    pub fn load(home: &Path, credential_file: Option<&Path>, now: i64) -> Gate {
        let keys_text = match read_trusted_keys(home) {
            Ok(Some(text)) => text,
            Ok(None) => return Gate::Open,
            Err(_) => return Gate::Enforced(None),
        };
        // The one-shot credential is consumed first: a start that fails later must not leave it on disk.
        let credential = credential_file.and_then(|f| take_one_shot(f, home));
        let lists = LiveRevocations::new(home);
        let Ok((revoked_jti, revoked_kid)) = lists.snapshot() else {
            return Gate::Enforced(None);
        };
        let Ok(keys) = TrustedKeys::from_sets(&keys_text, revoked_jti, revoked_kid) else {
            return Gate::Enforced(None);
        };
        let Some(text) = credential else {
            return Gate::Enforced(None);
        };
        match authenticate_connection(&text, &keys, &Registry::default(), now, &|_, _| true) {
            Ok(caller) => Gate::Enforced(Some(caller.with_revocations(lists))),
            Err(denied) => {
                eprintln!("a2a-hub: credential rejected: {}", denied.category());
                Gate::Enforced(None)
            }
        }
    }
}
