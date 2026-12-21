//! Meta updates do not lose each other, and a finished turn keeps its pid file until its meta is written.
use super::*;
use serde_json::json;
use std::sync::Arc;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-meta-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn simultaneous_updates_of_one_session_are_all_kept() {
    let runs = Arc::new(scratch("race"));
    write(&runs, "s", &json!({"n": 0})).unwrap();
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let runs = Arc::clone(&runs);
            std::thread::spawn(move || {
                for _ in 0..40 {
                    update(&runs, "s", |m| m["n"] = json!(m["n"].as_i64().unwrap() + 1)).unwrap();
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    assert_eq!(read(&runs, "s").unwrap()["n"], 320, "no update was lost");
    let _ = std::fs::remove_dir_all(&*runs);
}

#[test]
fn the_pid_file_stays_until_the_meta_of_the_finished_turn_is_written() {
    let runs = scratch("order");
    let pid = runs.join("s.pid");
    std::fs::write(&pid, "1").unwrap();
    let seen_pid = std::cell::Cell::new(false);
    finish_turn(&runs, "s", &pid, |m| {
        seen_pid.set(pid.exists());
        m["started"] = json!(true);
    });
    assert!(
        seen_pid.get(),
        "a wake sees the run as busy while its meta is still being written"
    );
    assert!(!pid.exists());
    assert_eq!(read(&runs, "s").unwrap()["started"], true);
    let _ = std::fs::remove_dir_all(&runs);
}

#[test]
fn a_lock_that_cannot_be_taken_fails_closed_and_nothing_is_changed() {
    let base = scratch("closed");
    let not_a_folder = base.join("runs");
    std::fs::write(&not_a_folder, "a file where the folder should be").unwrap();
    assert!(read(&not_a_folder, "s").is_err(), "no unlocked read");
    let ran = std::cell::Cell::new(false);
    assert!(update(&not_a_folder, "s", |_| ran.set(true)).is_err());
    assert!(!ran.get(), "the change never runs without the lock");
    assert!(write(&not_a_folder, "s", &json!({})).is_err());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_failed_meta_update_still_lets_go_of_the_pid_file() {
    let base = scratch("closed-pid");
    let not_a_folder = base.join("runs");
    std::fs::write(&not_a_folder, "x").unwrap();
    let pid = base.join("s.pid");
    std::fs::write(&pid, "1").unwrap();
    finish_turn(&not_a_folder, "s", &pid, |_| {});
    assert!(!pid.exists(), "a run must never stay busy for ever");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_reader_never_sees_a_half_written_meta() {
    let runs = Arc::new(scratch("atomic"));
    let big = "x".repeat(200_000);
    write(&runs, "s", &json!({"big": big})).unwrap();
    let reader = {
        let runs = Arc::clone(&runs);
        std::thread::spawn(move || {
            for _ in 0..400 {
                let text = std::fs::read_to_string(meta_file(&runs, "s")).unwrap();
                assert!(
                    serde_json::from_str::<Value>(&text).is_ok(),
                    "saw {} bytes of a torn write",
                    text.len()
                );
            }
        })
    };
    for n in 0..200 {
        write(&runs, "s", &json!({"big": big, "n": n})).unwrap();
    }
    reader.join().unwrap();
    let leftovers = std::fs::read_dir(&*runs)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
        .count();
    assert_eq!(leftovers, 0);
    let _ = std::fs::remove_dir_all(&*runs);
}

fn age(path: &Path, days: u64) {
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn lock_files_of_sessions_that_are_gone_or_old_are_removed_on_write() {
    let runs = scratch("locks");
    for name in ["gone", "old", "live", "s"] {
        std::fs::write(runs.join(format!("{name}.lock")), "").unwrap();
    }
    std::fs::write(runs.join("old.json"), "{}").unwrap();
    std::fs::write(runs.join("live.json"), "{}").unwrap();
    age(&runs.join("old.json"), 8);
    update(&runs, "s", |m| m["n"] = json!(1)).unwrap();
    assert!(
        !runs.join("gone.lock").exists(),
        "no meta: the session is gone"
    );
    assert!(!runs.join("old.lock").exists(), "meta older than 7 days");
    assert!(
        runs.join("live.lock").exists(),
        "a recent session keeps its lock"
    );
    assert!(
        runs.join("s.lock").exists(),
        "the lock in use is never removed"
    );
    let _ = std::fs::remove_dir_all(&runs);
}
