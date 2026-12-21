use super::*;

#[test]
fn home_override_beats_home_and_defaults_are_client_neutral() {
    let home = PathBuf::from("/tmp/example-home");
    assert_eq!(
        runtime_home_from(None, Some(home.clone())),
        home.join(".codetypera2a")
    );
    let override_home = PathBuf::from("/tmp/a2a-home");
    assert_eq!(
        runtime_home_from(Some(override_home.clone()), Some(home)),
        override_home
    );
}

#[cfg(unix)]
#[test]
fn runtime_directories_and_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("a2a-paths-{}", std::process::id()));
    let dir = root.join("nested");
    let file = dir.join("state");
    let _ = std::fs::remove_dir_all(&root);
    ensure_private_dir(&dir).unwrap();
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    std::fs::write(&file, "state").unwrap();
    ensure_private_file(&file).unwrap();
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_home_moves_atomically_and_fallback_expires_by_release_marker() {
    let root = std::env::temp_dir().join(format!("a2a-migration-{}", std::process::id()));
    let legacy = root.join("legacy");
    let home = root.join("home");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(legacy.join("clients")).unwrap();
    std::fs::write(legacy.join("hub.db"), "db").unwrap();
    std::fs::write(legacy.join("hub.db-wal"), "wal").unwrap();
    std::fs::write(legacy.join("clients/one"), "client").unwrap();
    assert!(migrate_legacy(&home, &legacy).unwrap());
    assert!(!legacy.exists());
    assert!(home.join("hub.db-wal").exists());
    assert_eq!(
        std::fs::read_to_string(home.join(".migration-release")).unwrap(),
        COMPAT_RELEASE
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_state_is_not_read_without_migration() {
    let root = std::env::temp_dir().join(format!("a2a-fallback-marker-{}", std::process::id()));
    let legacy = root.join("legacy");
    let home = root.join("home");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("hub.db"), "legacy-db").unwrap();
    assert!(!home.exists());
    std::fs::create_dir_all(&home).unwrap();
    assert!(!home.join("hub.db").exists());
    assert_eq!(
        std::fs::read_to_string(legacy.join("hub.db")).unwrap(),
        "legacy-db"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn migration_refuses_nonempty_destinations_without_deleting_legacy() {
    let root = std::env::temp_dir().join(format!("a2a-migration-conflict-{}", std::process::id()));
    let legacy = root.join("legacy");
    let home = root.join("home");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(legacy.join("hub.db"), "db").unwrap();
    std::fs::write(home.join("keep"), "keep").unwrap();
    assert!(migrate_legacy(&home, &legacy).is_err());
    assert!(legacy.join("hub.db").exists());
    std::fs::remove_dir_all(&home).unwrap();
    std::fs::write(root.join(".codetypera2a.migration.lock"), "locked").unwrap();
    assert!(migrate_legacy(&home, &legacy).is_err());
    std::fs::remove_file(root.join(".codetypera2a.migration.lock")).unwrap();
    std::fs::write(
        legacy.join("hub.db.dispatcher.pid"),
        std::process::id().to_string(),
    )
    .unwrap();
    assert!(migrate_legacy(&home, &legacy).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn migration_accepts_only_documented_scaffolding() {
    for marker in [".legacy-fallback-release", ".migration-release"] {
        let root =
            std::env::temp_dir().join(format!("a2a-scaffold-{}-{marker}", std::process::id()));
        let legacy = root.join("legacy");
        let home = root.join("home");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("hub.db"), "db").unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(marker), COMPAT_RELEASE).unwrap();
        assert!(migrate_legacy(&home, &legacy).unwrap());
        assert!(home.join("hub.db").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn live_legacy_never_selects_an_active_runtime_owner() {
    let root = std::env::temp_dir().join(format!("a2a-owner-{}", std::process::id()));
    let legacy = root.join("legacy");
    let canonical = root.join("canonical");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::create_dir_all(&canonical).unwrap();
    std::fs::write(canonical.join("sentinel"), "must-survive").unwrap();
    std::fs::write(
        legacy.join("hub.db.dispatcher.pid"),
        std::process::id().to_string(),
    )
    .unwrap();
    assert!(migrate_legacy(&canonical, &legacy).is_err());
    assert!(canonical.exists());
    assert_eq!(
        std::fs::read_to_string(canonical.join("sentinel")).unwrap(),
        "must-survive"
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join("hub.db.dispatcher.pid")).unwrap(),
        std::process::id().to_string()
    );
    let owner = resolve_runtime_home(&canonical, &legacy);
    assert_eq!(owner.root, canonical);
    assert!(!owner.legacy);
    let pid = runtime_paths(&owner).pid;
    assert!(
        std::env::var_os("A2A_DISPATCHER_PID")
            .map_or(pid == canonical.join("dispatcher.pid"), |value| pid
                == value)
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn migration_rejects_relative_and_non_directory_roots_without_touching_destination() {
    let root = std::env::temp_dir().join(format!("a2a-unsafe-root-{}", std::process::id()));
    let legacy = root.join("legacy");
    let home = root.join("home");
    let relative = PathBuf::from(format!(".a2a-relative-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&relative);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("hub.db"), "db").unwrap();
    std::fs::write(&relative, "relative file").unwrap();
    assert!(migrate_legacy(&relative, &legacy).is_err());
    assert_eq!(
        std::fs::read_to_string(legacy.join("hub.db")).unwrap(),
        "db"
    );
    std::fs::remove_file(&relative).unwrap();
    std::fs::write(&home, "not a directory").unwrap();
    assert!(migrate_legacy(&home, &legacy).is_err());
    assert_eq!(
        std::fs::read_to_string(legacy.join("hub.db")).unwrap(),
        "db"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn migration_rejects_symlinked_runtime_entries() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("a2a-migration-symlink-{}", std::process::id()));
    let legacy = root.join("legacy");
    let outside = root.join("outside");
    let home = root.join("home");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(&outside, "outside").unwrap();
    std::fs::write(legacy.join("hub.db"), "db").unwrap();
    symlink(&outside, legacy.join("linked")).unwrap();
    assert!(migrate_legacy(&home, &legacy).is_err());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
    let _ = std::fs::remove_dir_all(root);
}
