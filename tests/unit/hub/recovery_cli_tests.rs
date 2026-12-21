use super::*;
use crate::hub::db::open;

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-dr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn agents(db: &Path) -> i64 {
    open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM agents", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_backup_is_a_checked_snapshot_and_a_restore_brings_it_back_keeping_what_it_replaces() {
    let dir = home("roundtrip");
    let db = dir.join("hub.db");
    crate::hub::db::ensure_agent(&open(&db).unwrap(), "before").unwrap();
    let snapshot = backup_to(&db, &dir.join("backups")).unwrap();
    assert_eq!(inspect(&snapshot).unwrap(), (true, SCHEMA_VERSION));
    crate::hub::db::ensure_agent(&open(&db).unwrap(), "after").unwrap();
    assert_eq!(agents(&db), 2);
    assert!(
        plan_restore(&db, &snapshot, 1)
            .unwrap_err()
            .contains("stop them"),
        "never under a running dispatcher"
    );
    assert!(
        plan_restore(&db, &snapshot, 0)
            .unwrap()
            .contains("schema v")
    );
    let kept = restore(&db, &snapshot).unwrap();
    assert_eq!(agents(&db), 1, "the state of the snapshot is back");
    assert_eq!(
        agents(&kept),
        2,
        "what was replaced is still there to go back to"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_is_not_a_sound_database_or_is_from_a_newer_build_is_never_restored() {
    let dir = home("refuse");
    let db = dir.join("hub.db");
    drop(open(&db).unwrap());
    let junk = dir.join("junk.db");
    std::fs::write(&junk, b"this is not a database").unwrap();
    assert!(plan_restore(&db, &junk, 0).is_err());
    let newer = backup_to(&db, &dir).unwrap();
    Connection::open(&newer)
        .unwrap()
        .execute_batch("PRAGMA user_version = 9999")
        .unwrap();
    assert!(
        plan_restore(&db, &newer, 0)
            .unwrap_err()
            .contains("this build knows")
    );
    assert!(
        backup_to(&dir.join("missing.db"), &dir)
            .unwrap_err()
            .contains("no hub database")
    );
    let _ = std::fs::remove_dir_all(&dir);
}
