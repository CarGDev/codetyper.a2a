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
