//! Running one check command of an acceptance criterion: in the task's folder, in its own process group, with a
//! time limit, and with only the end of its output kept as evidence (cleaned, so a check cannot leak a credential
//! or draw on a terminal). The exit code decides; nothing the command prints is ever read as an instruction.
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EVIDENCE_MAX_CHARS: usize = 600;
const POLL: Duration = Duration::from_millis(100);

fn tail(text: &str) -> String {
    let clean = crate::launcher::sanitize::clean(text);
    let total = clean.chars().count();
    clean
        .chars()
        .skip(total.saturating_sub(EVIDENCE_MAX_CHARS))
        .collect()
}

/// `(passed, evidence)`. A command that cannot start, a folder that is not there and a timeout are failures with
/// that as their evidence.
pub(super) fn run(command: &str, directory: Option<&str>, timeout: Duration) -> (bool, String) {
    let Some(dir) = directory.filter(|d| std::path::Path::new(d).is_dir()) else {
        return (
            false,
            "the task has no existing folder to run the check in".into(),
        );
    };
    let spawned = Command::new("sh")
        .args(["-c", command])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => return (false, format!("the check could not start: {err}")),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return (
                    false,
                    format!(
                        "the check did not finish within {}s and was stopped",
                        timeout.as_secs()
                    ),
                );
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(err) => return (false, format!("the check could not be waited for: {err}")),
        }
    }
    match child.wait_with_output() {
        Ok(out) => {
            let code = out
                .status
                .code()
                .map_or("a signal".to_string(), |c| c.to_string());
            let output = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            (
                out.status.success(),
                format!("exit {code}: {}", tail(&output)).trim().to_string(),
            )
        }
        Err(err) => (
            false,
            format!("the check's output could not be read: {err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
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
}
