//! An `opencode api` call can auto-start the opencode service, which keeps the caller's environment for good. The
//! markers of a Claude Code host must therefore never reach it, or the hub treats opencode as Claude.
mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const MARKERS: [&str; 4] = [
    "A2A_RUNTIME",
    "A2A_SESSION_ID",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];

/// Run the binary with every marker set and a fake opencode, and check what that child saw.
fn assert_markers_stay_out(label: &str, args: &[&str]) {
    let dir = common::sandbox(label);
    let dump = dir.join("env.txt");
    let fake = dir.join("fake-opencode");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n/usr/bin/env > '{}'\necho '{{}}'\n",
            dump.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut oc = Command::new(env!("CARGO_BIN_EXE_codetypera2a"));
    common::isolate(&mut oc, &dir, "/usr/bin:/bin");
    common::isolate_tmux(&mut oc, &dir);
    for marker in MARKERS {
        oc.env(marker, "claude");
    }
    let out = oc
        .env("OPENCODE_BIN", &fake)
        .env("A2A_DB", dir.join("hub.db"))
        .args(args)
        .output()
        .unwrap();

    let seen = std::fs::read_to_string(&dump)
        .unwrap_or_else(|_| panic!("the fake opencode never ran: {}", common::text(&out)));
    for marker in MARKERS {
        assert!(
            !seen
                .lines()
                .any(|line| line.starts_with(&format!("{marker}="))),
            "{marker} leaked into the opencode child"
        );
    }
    assert!(seen.lines().any(|line| line.starts_with("HOME=")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_opencode_api_call_never_sees_the_markers_of_a_claude_host() {
    assert_markers_stay_out("opencode-env-api", &["oc", "status"]);
}

#[test]
fn an_opencode_started_by_oc_never_sees_the_markers_of_a_claude_host() {
    // a plain opencode flag: `oc` hands it over without needing tmux or a dispatcher
    assert_markers_stay_out("opencode-env-launch", &["oc", "--print-logs"]);
}
