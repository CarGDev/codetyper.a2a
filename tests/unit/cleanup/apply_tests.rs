use super::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-apply-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_hand_built_stop_for_a_reserved_pid_is_refused() {
    for pid in [0, 1, i32::MAX as u32 + 1, u32::MAX] {
        let refused = stop(pid, SystemTime::now());
        assert!(
            refused.is_err(),
            "pid {pid} must never be signalled: {refused:?}"
        );
    }
}

#[test]
fn remove_deletes_files_dirs_and_links_and_tolerates_absence() {
    let dir = tmp("remove");
    std::fs::create_dir_all(dir.join("d/sub")).unwrap();
    std::fs::write(dir.join("d/sub/f"), "x").unwrap();
    std::fs::write(dir.join("file"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("file"), dir.join("link")).unwrap();
    for name in ["d", "file", "link", "missing"] {
        assert!(remove(&dir.join(name)).is_ok());
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn json_edits_keep_other_keys_and_unparsable_files_are_reported_not_changed() {
    let dir = tmp("json");
    let file = dir.join("opencode.jsonc");
    std::fs::write(
        &file,
        "// c\n{\"model\":\"m\",\"default_agent\":\"orchestrator\",}",
    )
    .unwrap();
    assert!(
        edit_json(&file, JsonKind::Opencode)
            .unwrap()
            .contains("default_agent")
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap().trim(),
        "{\n  \"model\": \"m\"\n}"
    );
    let bad = dir.join("bad.json");
    std::fs::write(&bad, "{not json").unwrap();
    assert!(edit_json(&bad, JsonKind::ClaudeJson).is_err());
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{not json");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_shell_file_loses_only_the_block() {
    let dir = tmp("rc");
    let rc = dir.join(".zshrc");
    std::fs::write(
        &rc,
        "a\n# >>> a2a (codetypera2a) >>>\nx\n# <<< a2a (codetypera2a) <<<\nb\n",
    )
    .unwrap();
    edit_rc(&rc).unwrap();
    assert_eq!(std::fs::read_to_string(&rc).unwrap(), "a\nb\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn an_atomic_write_keeps_the_mode_follows_a_symlink_and_leaves_no_temp_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("atomic");
    let real = dir.join("real.json");
    std::fs::write(&real, "old").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&real, dir.join("link.json")).unwrap();
    write_atomic(&dir.join("link.json"), "new").unwrap();
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
    assert!(
        std::fs::symlink_metadata(dir.join("link.json"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        2,
        "no temp file left behind"
    );
    assert!(write_atomic(&dir.join("missing.json"), "x").is_err());
    let _ = std::fs::remove_dir_all(dir);
}
