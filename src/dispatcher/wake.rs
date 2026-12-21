//! Wake an interactive Claude Code session that runs in a tmux pane.
//!
//! A headless `claude -p` cannot inject a prompt into an open session, so the `SessionStart` hook
//! records the pane the session lives in and the Claude backend types the nudge there instead.
//! Everything read back from disk or tmux is validated: ids and pane ids have a fixed shape, a
//! pane must still exist, and nothing is typed while the session is busy.
use crate::sys;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_ID_LEN: usize = 128;
const MAX_TEXT_CHARS: usize = 600;
const BUSY_MARKER: &str = "esc to interrupt";
const TAIL_LINES: &str = "-15";

fn safe_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn safe_pane(pane: &str) -> bool {
    pane.strip_prefix('%')
        .is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.chars().all(|c| c.is_ascii_digit()))
}

fn pane_file(runs: &Path, session: &str) -> PathBuf {
    runs.join(format!("{session}.pane"))
}

/// Remember the pane of an interactive session. Headless runs never record one.
pub fn record_pane(runs: &Path, session: &str, pane: &str) -> bool {
    if !safe_session(session) || !safe_pane(pane) {
        return false;
    }
    if crate::paths::ensure_private_dir(runs).is_err() {
        return false;
    }
    let path = pane_file(runs, session);
    std::fs::write(&path, pane).is_ok() && crate::paths::ensure_private_file(&path).is_ok()
}

/// The recorded pane, only if it still exists.
pub fn pane_for(runs: &Path, session: &str) -> Option<String> {
    if !safe_session(session) {
        return None;
    }
    let pane = std::fs::read_to_string(pane_file(runs, session)).ok()?;
    let pane = pane.trim();
    if !safe_pane(pane) {
        return None;
    }
    let live = sys::tmux(&["display-message", "-p", "-t", pane, "#{pane_id}"]).ok()?;
    (live.trim() == pane).then(|| pane.to_string())
}

/// An interactive session whose recorded pane is gone: its window was closed, so nothing can be typed to it.
/// Such a session counts as gone: a headless turn would resume a conversation the user never sees.
pub fn pane_lost(runs: &Path, session: &str) -> bool {
    safe_session(session) && pane_file(runs, session).is_file() && pane_for(runs, session).is_none()
}

/// Said at the end of a text that did not fit, so a cut is never silent and the reader knows how to get the rest.
const CUT_MARK: &str = " [cut: call get_current_task for the rest]";

/// One short line: no control characters, no newlines, bounded length. A text that does not fit ends with
/// `CUT_MARK` instead of stopping in the middle of an instruction.
pub fn one_line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_TEXT_CHARS {
        return line;
    }
    let kept = MAX_TEXT_CHARS - CUT_MARK.chars().count();
    line.chars().take(kept).chain(CUT_MARK.chars()).collect()
}

pub(crate) fn busy(screen: &str) -> bool {
    screen.to_lowercase().contains(BUSY_MARKER)
}

const PROMPT_MARK: char = '\u{276f}'; // the prompt character of Claude Code's input box
const FOOTER_MARKS: [&str; 3] = ["shift+tab", "? for shortcuts", "bypass permissions"];

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c == '\u{2500}' || c == '-')
}

/// Claude Code's own footer is on screen. Without it the pane may be a bare shell, where a pasted
/// nudge plus Enter would run as a command, so nothing is ever typed.
pub fn looks_like_claude(screen: &str) -> bool {
    let lower = screen.to_lowercase();
    let has_footer = FOOTER_MARKS.iter().any(|mark| lower.contains(mark));
    let has_prompt = screen
        .lines()
        .any(|l| l.trim_start().starts_with(PROMPT_MARK));
    has_footer && has_prompt
}

/// Is there already text in the input box (the user typing, or an earlier nudge not submitted)?
/// Everything between the last prompt line and the footer counts as input.
pub fn prompt_has_text(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(at) = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with(PROMPT_MARK))
    else {
        return false;
    };
    let first = lines[at]
        .trim_start()
        .trim_start_matches(PROMPT_MARK)
        .trim();
    if !first.is_empty() {
        return true;
    }
    lines[at + 1..]
        .iter()
        .take_while(|l| !FOOTER_MARKS.iter().any(|m| l.to_lowercase().contains(m)) && !is_rule(l))
        .any(|l| !l.trim().is_empty())
}

/// Minimum gap between two nudges to the same pane: a second one typed while the first is still
/// being taken in garbles the input box.
const COOLDOWN: Duration = Duration::from_secs(8);
const SUBMIT_DELAY: Duration = Duration::from_millis(250);
const SETTLE: Duration = Duration::from_millis(700);
const BUFFER: &str = "a2a-wake";
const NUDGE_PROBE_CHARS: usize = 24;

static LAST: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn cooling_down(pane: &str, now: Instant, last: &HashMap<String, Instant>) -> bool {
    last.get(pane)
        .is_some_and(|at| now.duration_since(*at) < COOLDOWN)
}

pub(crate) fn screen_of(pane: &str) -> Result<String, String> {
    sys::tmux(&["capture-pane", "-p", "-t", pane, "-S", TAIL_LINES])
}

/// The first tmux release with `run-shell -C`, which lets the server press Enter later.
const CHAINED_SUBMIT_VERSION: (u32, u32) = (3, 2);

/// How the pasted nudge is submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Submit {
    /// Paste and delayed Enter in one invocation, so a dispatcher replaced during the delay cannot lose the Enter.
    Chained,
    /// Paste, wait, then Enter: works on any tmux.
    TwoStep,
}

impl Submit {
    /// From the output of `tmux -V`; a version that cannot be read takes the path that works everywhere.
    fn for_version(output: &str) -> Self {
        let version = output.trim().trim_start_matches("tmux ");
        let version = version.trim_start_matches("next-");
        let is_chainable = version.split_once('.').is_some_and(|(major, minor)| {
            let digits: String = minor.chars().take_while(char::is_ascii_digit).collect();
            match (major.parse(), digits.parse()) {
                (Ok(major), Ok(minor)) => (major, minor) >= CHAINED_SUBMIT_VERSION,
                _ => false,
            }
        });
        if is_chainable {
            Self::Chained
        } else {
            Self::TwoStep
        }
    }

    /// The installed tmux, probed once.
    fn installed() -> Self {
        static PROBED: OnceLock<Submit> = OnceLock::new();
        *PROBED.get_or_init(|| Self::for_version(&sys::tmux(&["-V"]).unwrap_or_default()))
    }
}

/// Paste the buffer and press Enter. `pane` must have passed `safe_pane`: it is part of a tmux command string.
fn paste_and_submit(
    tmux: &dyn Fn(&[&str]) -> Result<String, String>,
    pane: &str,
    submit: Submit,
) -> Result<(), String> {
    let paste = ["paste-buffer", "-p", "-d", "-b", BUFFER, "-t", pane];
    match submit {
        Submit::Chained => {
            let delay_secs = SUBMIT_DELAY.as_secs_f64().to_string();
            let enter = format!("send-keys -t {pane} Enter");
            let delayed_enter = [";", "run-shell", "-b", "-d", &delay_secs, "-C", &enter];
            tmux(&[&paste[..], &delayed_enter[..]].concat())?;
        }
        Submit::TwoStep => {
            tmux(&paste)?;
            std::thread::sleep(SUBMIT_DELAY);
            tmux(&["send-keys", "-t", pane, "Enter"])?;
        }
    }
    Ok(())
}

/// Put the nudge into the input box in one piece (a bracketed paste, not a stream of keys) and submit it.
/// `Ok(false)` = not now (mid-turn, input box in use, or another nudge just went in): retry later.
pub fn inject(pane: &str, text: &str) -> Result<bool, String> {
    if !safe_pane(pane) {
        return Err("invalid tmux pane".into());
    }
    let mut guard = LAST.lock().map_err(|_| "wake state poisoned")?;
    let last = guard.get_or_insert_with(HashMap::new);
    if cooling_down(pane, Instant::now(), last) {
        return Ok(false);
    }
    let before = screen_of(pane)?;
    if !looks_like_claude(&before) {
        return Err("the pane no longer shows a Claude Code session".into());
    }
    if busy(&before) || prompt_has_text(&before) {
        return Ok(false);
    }
    last.insert(pane.to_string(), Instant::now());
    sys::tmux(&["set-buffer", "-b", BUFFER, "--", &one_line(text)])?;
    paste_and_submit(&sys::tmux, pane, Submit::installed())?;
    std::thread::sleep(SUBMIT_DELAY + SETTLE);
    let after = screen_of(pane)?;
    let probe: String = one_line(text).chars().take(NUDGE_PROBE_CHARS).collect();
    if prompt_has_text(&after) && after.contains(&probe) && !busy(&after) {
        // our own text is still sitting unsubmitted in the input box: clear it, never the user's
        sys::tmux(&["send-keys", "-t", pane, "C-u"])?;
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/wake_tests.rs"]
mod tests;
