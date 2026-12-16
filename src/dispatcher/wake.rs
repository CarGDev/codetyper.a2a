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
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn ids_and_panes_must_have_the_expected_shape() {
        assert!(safe_session("8bf9ed69-1a0d-4d23-978a-7b84b5a150c7"));
        assert!(!safe_session("../etc/passwd") && !safe_session("") && !safe_session("a b"));
        assert!(safe_pane("%12") && !safe_pane("12") && !safe_pane("%1;rm") && !safe_pane("%"));
    }

    #[test]
    fn a_pane_round_trips_only_for_valid_input() {
        let dir = std::env::temp_dir().join(format!("a2a-wake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(record_pane(&dir, "s1", "%3"));
        assert_eq!(std::fs::read_to_string(dir.join("s1.pane")).unwrap(), "%3");
        assert!(!record_pane(&dir, "../x", "%3"));
        assert!(!record_pane(&dir, "s1", "$(id)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_whose_recorded_pane_is_gone_is_lost_and_a_headless_one_is_not() {
        let dir = std::env::temp_dir().join(format!("a2a-wake-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!pane_lost(&dir, "headless"), "no pane was ever recorded");
        // a pane number no tmux server has
        assert!(record_pane(&dir, "closed", "%999999999"));
        assert!(pane_lost(&dir, "closed"));
        assert!(!pane_lost(&dir, "../closed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nudge_text_is_flattened_and_bounded() {
        assert_eq!(one_line("a\nb\t c\u{1b}[31m"), "a b c [31m");
        let cut = one_line(&"x".repeat(5000));
        assert_eq!(cut.chars().count(), MAX_TEXT_CHARS);
        assert!(cut.ends_with(CUT_MARK), "a cut is announced, never silent");
        assert_eq!(
            one_line(&"y".repeat(MAX_TEXT_CHARS)),
            "y".repeat(MAX_TEXT_CHARS)
        );
    }

    #[test]
    fn a_running_turn_is_never_typed_into() {
        assert!(busy("✻ Working… (12s · esc to interrupt)"));
        assert!(!busy("> \n  ? for shortcuts"));
    }

    #[test]
    fn text_in_the_input_box_is_detected_and_an_empty_box_is_not() {
        let empty = "done 8:17 PM\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  bypass permissions on (shift+tab to cycle)";
        let typed = "x\n\u{276f} half a mess\n  bypass permissions on (shift+tab to cycle)";
        let wrapped = "x\n\u{276f} \na2a__get_task {id:\"1\"}, judge the result,\n  then continue\n  bypass permissions on (shift+tab to cycle)";
        assert!(!prompt_has_text(empty));
        assert!(prompt_has_text(typed));
        assert!(prompt_has_text(wrapped));
        assert!(!prompt_has_text("no prompt on screen"));
    }

    #[test]
    fn a_bare_shell_is_not_mistaken_for_claude() {
        assert!(looks_like_claude("x\n\u{276f} \n  ? for shortcuts"));
        assert!(looks_like_claude(
            "\u{276f} \n  bypass permissions on (shift+tab to cycle)"
        ));
        assert!(!looks_like_claude("user@host ~ % \n\u{276f} ls"));
        assert!(!looks_like_claude(
            "shift+tab to cycle (text from a file)\nuser@host ~ % "
        ));
    }

    #[test]
    fn a_pane_cools_down_after_a_nudge() {
        let now = Instant::now();
        let mut last = HashMap::new();
        assert!(!cooling_down("%1", now, &last));
        last.insert("%1".to_string(), now);
        assert!(cooling_down("%1", now + Duration::from_secs(1), &last));
        assert!(!cooling_down("%1", now + COOLDOWN, &last));
        assert!(!cooling_down("%2", now, &last));
    }

    #[test]
    fn only_tmux_3_2_or_later_chains_the_enter() {
        for version in [
            "tmux 3.2",
            "tmux 3.2a",
            "tmux 3.8a",
            "tmux next-3.4",
            "tmux 4.0",
        ] {
            assert_eq!(Submit::for_version(version), Submit::Chained, "{version}");
        }
        for version in ["tmux 3.1c", "tmux 2.9a", "tmux master", ""] {
            assert_eq!(Submit::for_version(version), Submit::TwoStep, "{version}");
        }
    }

    #[test]
    fn an_old_tmux_pastes_and_presses_enter_in_two_calls() {
        let calls = std::cell::RefCell::new(Vec::new());
        let tmux = |args: &[&str]| {
            calls.borrow_mut().push(args.join(" "));
            Ok(String::new())
        };
        paste_and_submit(&tmux, "%1", Submit::TwoStep).unwrap();
        assert_eq!(
            calls.into_inner(),
            [
                "paste-buffer -p -d -b a2a-wake -t %1",
                "send-keys -t %1 Enter"
            ]
        );
    }

    /// A private tmux server that is shut down with the test.
    struct Server(PathBuf);

    impl Server {
        fn tmux(&self, args: &[&str]) -> Result<String, String> {
            let out = Command::new("tmux")
                .env_remove("TMUX")
                .arg("-S")
                .arg(&self.0)
                .arg("-f")
                .arg("/dev/null")
                .args(args)
                .output()
                .map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into_owned());
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.tmux(&["kill-server"]);
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// The tmux client is gone before the Enter is due, as when the dispatcher is replaced right
    /// after the paste: the line must still be submitted, by one invocation.
    #[test]
    fn the_enter_survives_the_caller_that_pasted() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return; // tmux is not installed here
        }
        let server = Server(PathBuf::from(format!(
            "/tmp/a2a-wake-{}.sock",
            std::process::id()
        )));
        if server
            .tmux(&["new-session", "-d", "-s", "t", "cat"])
            .is_err()
        {
            return;
        }
        let pane = server
            .tmux(&["display-message", "-p", "-t", "t", "#{pane_id}"])
            .unwrap();
        server
            .tmux(&["set-buffer", "-b", BUFFER, "--", "nudge"])
            .unwrap();
        let calls = std::cell::Cell::new(0);
        let run = |args: &[&str]| {
            calls.set(calls.get() + 1);
            server.tmux(args)
        };
        let submit = Submit::for_version(&server.tmux(&["-V"]).unwrap());
        paste_and_submit(&run, &pane, submit).unwrap();
        let expected_calls = if submit == Submit::Chained { 1 } else { 2 };
        assert_eq!(calls.get(), expected_calls);
        // The terminal echoes the paste once; `cat` prints it again only after the Enter.
        let mut screen = String::new();
        for _ in 0..60 {
            screen = server.tmux(&["capture-pane", "-p", "-t", &pane]).unwrap();
            if screen.matches("nudge").count() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(screen.matches("nudge").count(), 2, "{screen}");
    }

    /// The fake screen is drawn by a child process; wait for it (at most 3 s) instead of racing it.
    fn wait_until_claude_like(pane: &str) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..60 {
            last = screen_of(pane).unwrap_or_default();
            if looks_like_claude(&last) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(last)
    }

    /// Against a real tmux pane running `cat`: the nudge arrives whole, once, and is submitted.
    #[test]
    fn a_nudge_is_pasted_whole_into_a_real_pane() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return; // tmux is not installed here
        }
        let name = format!("a2a-wake-test-{}", std::process::id());
        let started = Command::new("tmux")
            .args([
                "-u",
                "new-session",
                "-d",
                "-s",
                &name,
                "-x",
                "200",
                "-y",
                "20",
                "sh",
                "-c",
                "echo '\u{276f} '; echo '? for shortcuts'; cat",
            ])
            .status();
        if !started.is_ok_and(|s| s.success()) {
            return;
        }
        let pane = sys::tmux(&["display-message", "-p", "-t", &name, "#{pane_id}"]).unwrap();
        let pane = pane.trim().to_string();
        let ready = wait_until_claude_like(&pane);
        let text = "A2A: task 1234 that you sent to \"mentor\" is now completed. Call get_task {id:\"1234\"}, judge the result.";
        let sent = inject(&pane, text);
        std::thread::sleep(Duration::from_millis(300));
        let screen = screen_of(&pane).unwrap_or_default();
        let second = inject(&pane, text); // inside the cooldown
        let _ = Command::new("tmux")
            .args(["kill-session", "-t", &name])
            .status();
        assert!(ready.is_ok(), "fake Claude screen never drew: {ready:?}");
        assert_eq!(sent, Ok(true));
        assert_eq!(second, Ok(false), "a second nudge waits out the cooldown");
        assert!(
            screen.matches(text).count() >= 1,
            "nudge missing or garbled (sent={sent:?}): {screen}"
        );
    }
}
