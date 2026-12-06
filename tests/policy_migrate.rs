//! `init --policy-migrate` and `init --policy-rollback` through the real binary on a temp config folder. The default is
//! a dry run; `--yes` backs up first, writes atomically and never overwrites what the user set.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RELEASE: &str = include_str!("../model-policy.json");
const SECRET: &str = "sk-live-planted-SECRET";

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cfg/a2a")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        Rig {
            root: root.canonicalize().unwrap(),
        }
    }

    fn dir(&self) -> String {
        self.root.join("cfg").display().to_string()
    }

    fn policy(&self) -> PathBuf {
        self.root.join("cfg/a2a/model-policy.json")
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
            .args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("A2A_DB", self.root.join("hub.db"))
            .env("CODETYPERA2A_HOME", self.root.join("rt"))
            .env("A2A_NO_LINK", "1")
            .env("PATH", "/usr/bin:/bin")
            .env("OPENCODE_CONFIG_DIR", self.root.join("cfg"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("cl"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    fn migrate(&self, extra: &[&str]) -> (i32, String) {
        let dir = self.dir();
        let mut args = vec!["init", "--policy-migrate", "--dir", dir.as_str()];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn rollback(&self, extra: &[&str]) -> (i32, String) {
        let dir = self.dir();
        let mut args = vec!["init", "--policy-rollback", "--dir", dir.as_str()];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn backups(&self) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.root.join("cfg/a2a"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().contains(".bak-"))
            .collect();
        found.sort();
        found
    }

    fn tree(&self) -> BTreeMap<PathBuf, String> {
        let mut out = BTreeMap::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let mode = meta.permissions().mode() & 0o7777;
                if meta.is_dir() {
                    out.insert(path.clone(), format!("dir {mode:o}"));
                    stack.push(path);
                } else if meta.file_type().is_symlink() {
                    out.insert(path, "symlink".to_string());
                } else {
                    out.insert(
                        path.clone(),
                        format!(
                            "file {mode:o} {:?}",
                            std::fs::read(&path).unwrap_or_default()
                        ),
                    );
                }
            }
        }
        out
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// An older policy: no `smallDefault`, one agent default missing, `mentor` read-only, and a value of the user's own.
fn old_policy() -> String {
    let mut v: serde_json::Value = serde_json::from_str(RELEASE).unwrap();
    let m = v.as_object_mut().unwrap();
    m.remove("smallDefault");
    m["agentDefaults"].as_object_mut().unwrap().remove("build");
    m["readOnlyAgents"]
        .as_array_mut()
        .unwrap()
        .push("mentor".into());
    m["default"] = "my/own-model".into();
    m.insert("notes".into(), serde_json::json!({ "token": SECRET }));
    serde_json::to_string_pretty(&v).unwrap() + "\n"
}

#[test]
fn the_default_is_a_dry_run_that_names_keys_and_conflicts_and_writes_nothing() {
    let rig = Rig::new("dry");
    std::fs::write(rig.policy(), old_policy()).unwrap();
    let before = rig.tree();
    let (code, text) = rig.migrate(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("smallDefault") && text.contains("agentDefaults.build"),
        "{text}"
    );
    assert!(
        text.contains("default") && text.contains("readOnlyAgents"),
        "conflicts are listed: {text}"
    );
    assert!(text.contains("nothing was written"), "{text}");
    assert!(
        !text.contains(SECRET) && !text.contains("my/own-model"),
        "names only: {text}"
    );
    assert_eq!(rig.tree(), before);
}

#[test]
fn yes_backs_up_first_writes_and_keeps_what_the_user_set() {
    let rig = Rig::new("yes");
    let old = old_policy();
    std::fs::write(rig.policy(), &old).unwrap();
    std::fs::set_permissions(rig.policy(), std::fs::Permissions::from_mode(0o640)).unwrap();
    let (code, text) = rig.migrate(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    let backups = rig.backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(
        std::fs::read_to_string(&backups[0]).unwrap(),
        old,
        "the backup is the old file"
    );
    let merged: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(rig.policy()).unwrap()).unwrap();
    assert_eq!(merged["default"], "my/own-model");
    assert_eq!(merged["notes"]["token"], SECRET);
    assert!(
        merged["smallDefault"].is_string(),
        "a key the guard does not read is added"
    );
    assert!(
        merged["agentDefaults"].get("build").is_none(),
        "a model entry is never added without the flag"
    );
    assert!(
        merged["readOnlyAgents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "mentor"),
        "user list untouched"
    );
    assert_eq!(
        std::fs::metadata(rig.policy())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
    assert!(!text.contains(SECRET), "{text}");
    let after = rig.tree();
    let (code, text) = rig.migrate(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("up to date") || text.contains("nothing to add"),
        "{text}"
    );
    assert_eq!(rig.tree(), after, "a second run writes nothing");
}

#[test]
fn rollback_restores_the_newest_backup_byte_for_byte_after_backing_up_the_current_file() {
    let rig = Rig::new("rollback");
    let old = old_policy();
    std::fs::write(rig.policy(), &old).unwrap();
    assert_eq!(rig.migrate(&["--yes"]).0, 0);
    let migrated = std::fs::read(rig.policy()).unwrap();
    std::fs::write(
        rig.root
            .join("cfg/a2a/model-policy.json.bak-20000101T000000Z"),
        "an ancient one",
    )
    .unwrap();
    let before = rig.tree();
    let (code, text) = rig.rollback(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("nothing was written"), "{text}");
    assert_eq!(rig.tree(), before, "the rollback dry run writes nothing");
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        std::fs::read_to_string(rig.policy()).unwrap(),
        old,
        "the newest backup, not the ancient one"
    );
    let pre: Vec<_> = rig
        .backups()
        .into_iter()
        .filter(|p| std::fs::read(p).unwrap() == migrated)
        .collect();
    assert_eq!(
        pre.len(),
        1,
        "the file before the rollback is itself backed up"
    );
}

#[test]
fn rollback_without_a_backup_and_with_a_symlink_is_refused() {
    let rig = Rig::new("refuse-rollback");
    std::fs::write(rig.policy(), RELEASE).unwrap();
    let before = rig.tree();
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("no backup"), "{text}");
    assert_eq!(rig.tree(), before);
    std::fs::write(
        rig.root
            .join("cfg/a2a/model-policy.json.bak-20200101T000000Z"),
        "x",
    )
    .unwrap();
    let real = rig.root.join("real-policy.json");
    std::fs::rename(rig.policy(), &real).unwrap();
    std::os::unix::fs::symlink(&real, rig.policy()).unwrap();
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 1, "{text}");
    assert_eq!(std::fs::read_to_string(&real).unwrap(), RELEASE);
}

#[test]
fn a_symlinked_policy_a_symlinked_folder_and_broken_json_are_refused_and_unchanged() {
    let rig = Rig::new("refuse");
    let real = rig.root.join("real-policy.json");
    std::fs::write(&real, old_policy()).unwrap();
    std::os::unix::fs::symlink(&real, rig.policy()).unwrap();
    let before = rig.tree();
    assert_eq!(rig.migrate(&["--yes"]).0, 1);
    std::fs::remove_file(rig.policy()).unwrap();
    std::fs::rename(rig.root.join("cfg/a2a"), rig.root.join("real-a2a")).unwrap();
    std::os::unix::fs::symlink(rig.root.join("real-a2a"), rig.root.join("cfg/a2a")).unwrap();
    std::fs::write(rig.root.join("real-a2a/model-policy.json"), old_policy()).unwrap();
    let linked = rig.tree();
    assert_eq!(rig.migrate(&["--yes"]).0, 1);
    assert_eq!(
        rig.tree(),
        linked,
        "nothing written through a symlinked folder"
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("real-a2a/model-policy.json")).unwrap(),
        old_policy(),
        "the file behind the symlinked folder is untouched"
    );
    assert_ne!(before.len(), 0);
    let rig = Rig::new("broken");
    std::fs::write(rig.policy(), "{ not json").unwrap();
    let before = rig.tree();
    let (code, text) = rig.migrate(&["--yes"]);
    assert_eq!(code, 1, "{text}");
    assert_eq!(rig.tree(), before);
    std::fs::write(rig.policy(), r#"{"default":"a","default":"b"}"#).unwrap();
    assert_eq!(rig.migrate(&["--yes"]).0, 1, "a repeated key is refused");
}

#[test]
fn usage_errors_exit_2_and_never_mix_with_other_init_options() {
    let rig = Rig::new("usage");
    let before = rig.tree();
    for args in [
        &["init", "--policy-migrate", "--diff"][..],
        &["init", "--policy-migrate", "--opencode"],
        &["init", "--policy-rollback", "--claude"],
        &["init", "--policy-migrate", "--policy-rollback"],
        &["init", "--policy-migrate", "--bogus"],
        &["init", "--policy-migrate", "--dir"],
        &["init", "--diff", "--policy-rollback"],
    ] {
        let (code, text) = rig.run(args);
        assert_eq!(code, 2, "{args:?}: {text}");
    }
    assert_eq!(rig.tree(), before);
}

#[test]
fn a_missing_policy_is_not_an_error_and_plain_init_points_at_the_command() {
    let rig = Rig::new("plain");
    let (code, text) = rig.migrate(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("no model-policy.json"), "{text}");
    std::fs::write(rig.policy(), old_policy()).unwrap();
    let dir = rig.dir();
    let (code, text) = rig.run(&[
        "init",
        "--opencode",
        "--no-models",
        "--no-link",
        "--dir",
        &dir,
    ]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("init --policy-migrate --yes --accept-new-models"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(rig.policy()).unwrap(),
        old_policy(),
        "plain init never migrates"
    );
}

#[test]
fn help_and_the_docs_name_the_commands() {
    let rig = Rig::new("help");
    let (_, help) = rig.run(&["help"]);
    assert!(
        help.contains("--policy-migrate") && help.contains("--policy-rollback"),
        "{help}"
    );
    let read =
        |p: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(p)).unwrap();
    for doc in ["README.md", "docs/INSTALL.md", "CHANGELOG.md"] {
        assert!(read(doc).contains("--policy-migrate"), "{doc}");
    }
}
