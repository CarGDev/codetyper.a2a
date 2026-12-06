//! Hardening of the policy migration: which file is the hub's (relative paths included), a bounded backup listing and
//! the unusual entries it skips.
use std::path::PathBuf;
use std::process::{Command, Stdio};

const RELEASE: &str = include_str!("../model-policy.json");

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root =
            std::env::temp_dir().join(format!("a2a-policyhard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cfg/a2a")).unwrap();
        Rig {
            root: root.canonicalize().unwrap(),
        }
    }

    fn run(&self, hub: Option<&str>, args: &[&str]) -> (i32, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codetypera2a"));
        cmd.args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("A2A_DB", self.root.join("hub.db"))
            .env("CODETYPERA2A_HOME", self.root.join("rt"))
            .env("A2A_NO_LINK", "1")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null());
        if let Some(hub) = hub {
            cmd.env("A2A_POLICY", hub);
        }
        let out = cmd.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    fn a2a(&self) -> PathBuf {
        self.root.join("cfg/a2a")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_relative_dir_with_a_missing_file_is_still_recognised_as_the_hub_file() {
    let rig = Rig::new("relative");
    let hub = rig.a2a().join("model-policy.json").display().to_string();
    let (code, text) = rig.run(Some(&hub), &["init", "--policy-migrate", "--dir", "cfg"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("this is the policy the hub reads") && !text.contains("WARNING"),
        "{text}"
    );
    let (_, text) = rig.run(
        Some(&hub),
        &["init", "--policy-migrate", "--dir", "./cfg/../cfg"],
    );
    assert!(!text.contains("WARNING"), "{text}");
    let (_, text) = rig.run(
        Some("/somewhere/else.json"),
        &["init", "--policy-migrate", "--dir", "cfg"],
    );
    assert!(text.contains("WARNING: the hub reads"), "{text}");
}

#[test]
fn more_than_ten_thousand_entries_stop_the_pruning_and_delete_nothing() {
    let rig = Rig::new("many");
    let mut v: serde_json::Value = serde_json::from_str(RELEASE).unwrap();
    v.as_object_mut().unwrap().remove("smallDefault");
    std::fs::write(rig.a2a().join("model-policy.json"), v.to_string()).unwrap();
    for n in 0..25 {
        std::fs::write(
            rig.a2a()
                .join(format!("model-policy.json.bak-20200101T0000{n:02}Z")),
            "old",
        )
        .unwrap();
    }
    for n in 0..10_001 {
        std::fs::write(rig.a2a().join(format!("unrelated-{n}")), "").unwrap();
    }
    let (code, text) = rig.run(None, &["init", "--policy-migrate", "--yes", "--dir", "cfg"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("too many files in the policy folder, backups not pruned"),
        "{text}"
    );
    let kept = std::fs::read_dir(rig.a2a())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("model-policy.json.bak-")
        })
        .count();
    assert_eq!(kept, 26, "nothing was deleted");
    let (code, text) = rig.run(
        None,
        &["init", "--policy-rollback", "--yes", "--dir", "cfg"],
    );
    assert_eq!(
        code, 1,
        "an incomplete listing cannot pick the newest backup: {text}"
    );
    assert!(
        text.contains("too many files in the policy folder"),
        "{text}"
    );
}

#[test]
fn symlinks_and_folders_named_like_backups_are_counted_and_never_chosen() {
    let rig = Rig::new("unusual");
    std::fs::write(rig.a2a().join("model-policy.json"), RELEASE).unwrap();
    std::fs::write(
        rig.a2a().join("model-policy.json.bak-20200101T000000Z"),
        "real",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        "/etc/hosts",
        rig.a2a().join("model-policy.json.bak-29990101T000000Z"),
    )
    .unwrap();
    std::fs::create_dir(rig.a2a().join("model-policy.json.bak-29990101T000001Z")).unwrap();
    let (code, text) = rig.run(None, &["init", "--policy-rollback", "--dir", "cfg"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("2 unusual entries ignored"), "{text}");
    assert!(
        text.contains("would restore model-policy.json.bak-20200101T000000Z"),
        "{text}"
    );
}
