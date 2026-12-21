//! Live revocation: the revocation lists are re-read on gated calls, so a jti or kid revoked
//! while the hub runs is refused on the next call. The gate comes from `Gate::load` over a temp
//! runtime home with a signed credential file, as a real hub start would.
use super::server_bind_tests::{dump, fixture, live_session, new_task, run};
use super::*;
use crate::hub::auth::test_support::{KEY_ID, mint};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

const REVOKED: &str = "denied: credential revoked";
const NOT_VALIDATED: &str = "denied: primary session could not be validated";

fn private(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// A runtime home with trusted keys and a one-shot credential file for session `s1` in `/p`.
fn runtime_home(name: &str, jti: &str) -> (PathBuf, PathBuf) {
    let home = std::env::temp_dir().join(format!("a2a-rev-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("auth")).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let now = chrono::Utc::now().timestamp();
    let minted = mint("s1", "/p", now, now + 600, jti);
    private(&home.join("auth/trusted-keys"), &minted.keys_line);
    let credential = home.join("credential");
    private(&credential, &minted.credential);
    (home, credential)
}

fn enforced(hub: &Hub, home: &Path, credential: &Path) -> Gate {
    live_session(hub, "s1", "/p");
    let gate = Gate::load(home, Some(credential), chrono::Utc::now().timestamp());
    assert!(matches!(gate, Gate::Enforced(Some(_))), "{gate:?}");
    gate
}

/// Claim as the orchestrator, then check the five gated tools all refuse with `want`.
fn assert_every_gated_tool_denies(hub: &Hub, gate: &Gate, want: &str) {
    let id = new_task(hub, "any");
    let before = dump(hub, &id);
    for (tool, args) in [
        ("claim_task", json!({"id": id, "agent": "orchestrator"})),
        ("update_task", json!({"id": id, "agent": "orchestrator"})),
        ("heartbeat_task", json!({"id": id, "agent": "orchestrator"})),
        (
            "send_message",
            json!({"from": "orchestrator", "taskId": id, "text": "x"}),
        ),
        ("cancel_task", json!({"id": id, "agent": "orchestrator"})),
    ] {
        assert_eq!(run(hub, gate, tool, args), Err(want.to_string()), "{tool}");
    }
    assert_eq!(dump(hub, &id), before);
}

#[test]
fn a_jti_revoked_while_the_hub_runs_is_refused_on_the_next_call() {
    let f = fixture("rev-jti");
    let (home, cred) = runtime_home("jti", "j-live");
    let gate = enforced(&f.hub, &home, &cred);
    let id = new_task(&f.hub, "any");
    assert!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
    private(&home.join("auth/revoked-jti"), "# revoked\n\nj-live\n");
    assert_every_gated_tool_denies(&f.hub, &gate, REVOKED);
}

#[test]
fn a_kid_revoked_while_the_hub_runs_is_refused_on_the_next_call() {
    let f = fixture("rev-kid");
    let (home, cred) = runtime_home("kid", "j-kid");
    let gate = enforced(&f.hub, &home, &cred);
    private(&home.join("auth/revoked-kid"), &format!("{KEY_ID}\n"));
    assert_every_gated_tool_denies(&f.hub, &gate, REVOKED);
}

#[test]
fn comments_and_other_ids_do_not_revoke() {
    let f = fixture("rev-comment");
    let (home, cred) = runtime_home("comment", "j-keep");
    let gate = enforced(&f.hub, &home, &cred);
    private(
        &home.join("auth/revoked-jti"),
        "# j-keep\n\n   \nsomeone-else\n",
    );
    let id = new_task(&f.hub, "any");
    assert!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
}

#[test]
fn an_unreadable_symlinked_or_oversized_list_fails_closed() {
    let f = fixture("rev-bad");
    let (home, cred) = runtime_home("bad", "j-bad");
    let gate = enforced(&f.hub, &home, &cred);
    let list = home.join("auth/revoked-jti");
    std::fs::create_dir(&list).unwrap();
    assert_every_gated_tool_denies(&f.hub, &gate, NOT_VALIDATED);
    std::fs::remove_dir(&list).unwrap();
    let target = home.join("elsewhere");
    private(&target, "nothing\n");
    symlink(&target, &list).unwrap();
    assert_every_gated_tool_denies(&f.hub, &gate, NOT_VALIDATED);
    std::fs::remove_file(&list).unwrap();
    private(&list, &"x".repeat(64 * 1024 + 1));
    assert_every_gated_tool_denies(&f.hub, &gate, NOT_VALIDATED);
    private(&list, &"j\n".repeat(4097));
    assert_every_gated_tool_denies(&f.hub, &gate, NOT_VALIDATED);
    private(&list, &"j\n".repeat(4096));
    let id = new_task(&f.hub, "any");
    assert!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
}

#[test]
fn a_list_that_others_can_write_is_refused() {
    let f = fixture("rev-mode");
    let (home, cred) = runtime_home("mode", "j-mode");
    let gate = enforced(&f.hub, &home, &cred);
    let list = home.join("auth/revoked-jti");
    private(&list, "other\n");
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert_every_gated_tool_denies(&f.hub, &gate, NOT_VALIDATED);
}

#[test]
fn a_replaced_or_rewritten_list_is_noticed_even_with_the_same_size_and_mtime() {
    let f = fixture("rev-cache");
    let (home, cred) = runtime_home("cache", "j1");
    let gate = enforced(&f.hub, &home, &cred);
    let list = home.join("auth/revoked-jti");
    private(&list, "zz\n");
    let stamp = std::fs::metadata(&list).unwrap().modified().unwrap();
    let id = new_task(&f.hub, "any");
    assert!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
    // Same size, same mtime, new inode: the content differs, so the cache must not be trusted.
    let staged = home.join("auth/staged");
    private(&staged, "j1\n");
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    std::fs::rename(&staged, &list).unwrap();
    assert_every_gated_tool_denies(&f.hub, &gate, REVOKED);
    // Same inode, same size, same mtime, edited in place back to a harmless id: allowed again.
    let edit = std::fs::File::options().write(true).open(&list).unwrap();
    std::io::Write::write_all(&mut &edit, b"zz\n").unwrap();
    edit.set_modified(stamp).unwrap();
    drop(edit);
    let id = new_task(&f.hub, "any");
    assert!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
}

#[test]
fn without_a_credential_the_revocation_files_change_nothing() {
    let f = fixture("rev-none");
    let (home, _) = runtime_home("none", "j-none");
    let list = home.join("auth/revoked-jti");
    std::fs::create_dir(&list).unwrap();
    for gate in [Gate::Open, Gate::Enforced(None)] {
        let id = new_task(&f.hub, "any");
        assert!(
            run(
                &f.hub,
                &gate,
                "claim_task",
                json!({"id": id, "agent": "build"})
            )
            .is_ok()
        );
    }
}

#[test]
fn a_consumed_one_shot_file_cannot_start_a_second_hub() {
    let (home, cred) = runtime_home("consumed", "j-once");
    let now = chrono::Utc::now().timestamp();
    assert!(matches!(
        Gate::load(&home, Some(&cred), now),
        Gate::Enforced(Some(_))
    ));
    assert!(!cred.exists(), "the credential file is unlinked when read");
    assert!(matches!(
        Gate::load(&home, Some(&cred), now),
        Gate::Enforced(None)
    ));
}
