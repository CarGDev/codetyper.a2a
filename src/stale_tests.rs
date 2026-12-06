use super::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-stale-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn recorded(rel: &str, content: &str) -> Manifest {
    let mut m = Manifest::default();
    m.record(rel, hash(content.as_bytes()));
    m
}

#[test]
fn a_file_that_is_not_there_is_missing() {
    let dir = tmp("missing");
    assert_eq!(
        classify(&dir, "a.md", b"v1", &Manifest::default()),
        FileState::Missing
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_equal_to_the_release_is_current_with_or_without_a_manifest() {
    let dir = tmp("current");
    std::fs::write(dir.join("a.md"), "v1").unwrap();
    assert_eq!(
        classify(&dir, "a.md", b"v1", &Manifest::default()),
        FileState::Current
    );
    assert_eq!(
        classify(&dir, "a.md", b"v1", &recorded("a.md", "v0")),
        FileState::Current
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_still_as_init_wrote_it_but_older_than_the_release_is_stale() {
    let dir = tmp("stale");
    std::fs::write(dir.join("a.md"), "v1").unwrap();
    assert_eq!(
        classify(&dir, "a.md", b"v2", &recorded("a.md", "v1")),
        FileState::Stale
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_the_user_changed_or_that_has_no_manifest_entry_is_edited() {
    let dir = tmp("edited");
    std::fs::write(dir.join("a.md"), "mine").unwrap();
    assert_eq!(
        classify(&dir, "a.md", b"v2", &recorded("a.md", "v1")),
        FileState::Edited
    );
    assert_eq!(
        classify(&dir, "a.md", b"v2", &Manifest::default()),
        FileState::Edited
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn classifying_never_writes_anything() {
    let dir = tmp("readonly");
    std::fs::write(dir.join("a.md"), "mine").unwrap();
    let before = std::fs::read_dir(&dir).unwrap().count();
    classify(&dir, "a.md", b"v2", &Manifest::default());
    classify(&dir, "gone.md", b"v2", &Manifest::default());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "mine");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_cannot_be_read_is_unreadable_never_missing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("unreadable");
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    assert_eq!(
        classify(&dir, "folder", b"v1", &Manifest::default()),
        FileState::Unreadable
    );
    std::fs::write(dir.join("locked.md"), "x").unwrap();
    std::fs::set_permissions(
        dir.join("locked.md"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    if std::fs::read(dir.join("locked.md")).is_err() {
        assert_eq!(
            classify(&dir, "locked.md", b"v1", &Manifest::default()),
            FileState::Unreadable
        );
    }
    assert_eq!(
        classify(&dir, "absent.md", b"v1", &Manifest::default()),
        FileState::Missing
    );
    let _ = std::fs::set_permissions(
        dir.join("locked.md"),
        std::fs::Permissions::from_mode(0o600),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
