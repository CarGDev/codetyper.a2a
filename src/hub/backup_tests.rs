use super::*;
use std::io::ErrorKind;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-bak-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A small database at `dir/t.db` stamped with `version`.
fn database(dir: &Path, version: i64) -> (Connection, PathBuf) {
    let path = dir.join("t.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1); PRAGMA user_version = {version};"
    ))
    .unwrap();
    (conn, path)
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("t.db.bak"))
        .collect();
    names.sort();
    names
}

fn take(conn: &Connection, path: &Path, publisher: &Publish) -> Result<BackupOutcome, String> {
    backup(conn, path, 6, 6, &snapshot_into, publisher)
}

#[test]
fn a_backup_is_published_once_and_valid() {
    let dir = temp_dir("once");
    let (conn, path) = database(&dir, 6);
    assert_eq!(take(&conn, &path, &publish), Ok(BackupOutcome::Taken));
    assert_eq!(files(&dir), ["t.db.bak-v6"]);
    let copy = Connection::open(backup_path(&path, 6)).unwrap();
    assert_eq!(user_version(&copy).unwrap(), 6);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_existing_backup_is_kept_untouched_and_reported() {
    let dir = temp_dir("existing");
    let (conn, path) = database(&dir, 6);
    std::fs::write(backup_path(&path, 6), "older backup").unwrap();
    assert_eq!(
        take(&conn, &path, &publish),
        Ok(BackupOutcome::AlreadyThere)
    );
    assert_eq!(
        std::fs::read_to_string(backup_path(&path, 6)).unwrap(),
        "older backup"
    );
    assert_eq!(files(&dir), ["t.db.bak-v6"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_snapshot_taken_after_another_process_migrated_publishes_nothing() {
    let dir = temp_dir("superseded");
    let (conn, path) = database(&dir, 6);
    let migrated_meanwhile = |c: &Connection, target: &Path| {
        snapshot_into(c, target)?;
        Connection::open(target)
            .and_then(|s| s.execute_batch("PRAGMA user_version = 7"))
            .map_err(|e| e.to_string())
    };
    let outcome = backup(&conn, &path, 6, 6, &migrated_meanwhile, &publish);
    assert_eq!(outcome, Ok(BackupOutcome::Superseded));
    assert_eq!(
        files(&dir),
        Vec::<String>::new(),
        "no backup, no temporary file"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failing_publish_is_an_error_and_leaves_no_temporary_file() {
    let dir = temp_dir("publish-fails");
    let (conn, path) = database(&dir, 6);
    let err = take(&conn, &path, &|_, _| Err("no space left".into())).unwrap_err();
    assert!(err.contains("no space left"), "{err}");
    assert_eq!(files(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publishing_falls_back_when_hard_links_are_unsupported() {
    let dir = temp_dir("fallback");
    let (conn, path) = database(&dir, 6);
    let tmp = dir.join("t.db.bak-v6.tmp-1-2-3");
    snapshot_into(&conn, &tmp).unwrap();
    let no_links = |_: &Path, _: &Path| Err(std::io::Error::from(ErrorKind::Unsupported));
    publish_with(&tmp, &backup_path(&path, 6), &no_links).unwrap();
    let copy = Connection::open(backup_path(&path, 6)).unwrap();
    assert_eq!(user_version(&copy).unwrap(), 6);
    assert_eq!(
        files(&dir),
        ["t.db.bak-v6"],
        "the temporary file was moved, not left behind"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_fallback_never_replaces_an_existing_backup() {
    let dir = temp_dir("fallback-exists");
    let (conn, path) = database(&dir, 6);
    let tmp = dir.join("t.db.bak-v6.tmp-1-2-3");
    snapshot_into(&conn, &tmp).unwrap();
    std::fs::write(backup_path(&path, 6), "older backup").unwrap();
    let no_links = |_: &Path, _: &Path| Err(std::io::Error::from(ErrorKind::Unsupported));
    publish_with(&tmp, &backup_path(&path, 6), &no_links).unwrap();
    assert_eq!(
        std::fs::read_to_string(backup_path(&path, 6)).unwrap(),
        "older backup"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fallback_that_cannot_publish_fails_closed() {
    let dir = temp_dir("fallback-fails");
    let (conn, _) = database(&dir, 6);
    let tmp = dir.join("t.db.bak-v6.tmp-1-2-3");
    snapshot_into(&conn, &tmp).unwrap();
    let no_links = |_: &Path, _: &Path| Err(std::io::Error::from(ErrorKind::Unsupported));
    let unreachable = dir.join("missing-dir").join("t.db.bak-v6");
    let err = publish_with(&tmp, &unreachable, &no_links).unwrap_err();
    assert!(err.contains("cannot publish"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_link_that_reports_an_existing_file_is_not_an_error() {
    let dir = temp_dir("exists-error");
    let (conn, path) = database(&dir, 6);
    let tmp = dir.join("t.db.bak-v6.tmp-1-2-3");
    snapshot_into(&conn, &tmp).unwrap();
    let taken = |_: &Path, _: &Path| Err(std::io::Error::from(ErrorKind::AlreadyExists));
    assert_eq!(publish_with(&tmp, &backup_path(&path, 6), &taken), Ok(()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn temporary_names_never_repeat_inside_one_process() {
    let bak = Path::new("/tmp/x/t.db.bak-v6");
    let names: std::collections::HashSet<PathBuf> = (0..2000).map(|_| temp_path(bak)).collect();
    assert_eq!(names.len(), 2000);
}

#[cfg(unix)]
#[test]
fn a_snapshot_target_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let dir = temp_dir("non-utf8");
    let (conn, _) = database(&dir, 6);
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"snap\xff.db"));
    let err = snapshot_into(&conn, &odd).unwrap_err();
    assert!(err.contains("UTF-8"), "{err}");
    assert!(!odd.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn temp_with_age(dir: &Path, name: &str, age_secs: u64) {
    let file = std::fs::File::create(dir.join(name)).unwrap();
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
    file.set_modified(when).unwrap();
}

#[test]
fn stale_temporary_snapshots_of_this_database_are_swept() {
    let dir = temp_dir("sweep");
    let (_conn, path) = database(&dir, 6);
    let old = 2 * 3600;
    temp_with_age(&dir, "t.db.bak-v6.tmp-111-222-3", old);
    temp_with_age(&dir, "t.db.bak-v2.tmp-111-222", old); // the older two-part form
    temp_with_age(&dir, "t.db.bak-v6.tmp-333-444-5", 60); // fresh: a live migration may own it
    temp_with_age(&dir, "t.db.bak-v6.tmp-abc", old); // not our pattern
    temp_with_age(&dir, "t.db.bak-v6", old); // a real backup is never swept
    temp_with_age(&dir, "other.db.bak-v6.tmp-1-2-3", old); // another database
    sweep_stale_temps(&path);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n != "t.db" && !n.starts_with("t.db-"))
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "other.db.bak-v6.tmp-1-2-3",
            "t.db.bak-v6",
            "t.db.bak-v6.tmp-333-444-5",
            "t.db.bak-v6.tmp-abc",
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}
