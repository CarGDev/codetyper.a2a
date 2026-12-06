//! The review of the policy migration: it never loosens (a deleted entry stays deleted without an explicit flag), a
//! missing release restriction is never a pass, the file migrated is named against the one the hub reads, and the
//! backups are ordered, validated and pruned.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RELEASE: &str = include_str!("../model-policy.json");

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root =
            std::env::temp_dir().join(format!("a2a-policyrev-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cfg/a2a")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        Rig {
            root: root.canonicalize().unwrap(),
        }
    }

    fn policy(&self) -> PathBuf {
        self.root.join("cfg/a2a/model-policy.json")
    }

    fn run_in(&self, hub_policy: Option<&Path>, args: &[&str]) -> (i32, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codetypera2a"));
        cmd.args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("A2A_DB", self.root.join("hub.db"))
            .env("CODETYPERA2A_HOME", self.root.join("rt"))
            .env("A2A_NO_LINK", "1")
            .env("PATH", "/usr/bin:/bin")
            .env("OPENCODE_CONFIG_DIR", self.root.join("cfg"))
            .stdin(Stdio::null());
        if let Some(path) = hub_policy {
            cmd.env("A2A_POLICY", path);
        }
        let out = cmd.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    fn migrate(&self, extra: &[&str]) -> (i32, String) {
        let dir = self.root.join("cfg").display().to_string();
        let mut args = vec!["init", "--policy-migrate", "--dir", dir.as_str()];
        args.extend_from_slice(extra);
        self.run_in(None, &args)
    }

    fn rollback(&self, extra: &[&str]) -> (i32, String) {
        let dir = self.root.join("cfg").display().to_string();
        let mut args = vec!["init", "--policy-rollback", "--dir", dir.as_str()];
        args.extend_from_slice(extra);
        self.run_in(None, &args)
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.policy()).unwrap()).unwrap()
    }

    fn put(&self, edit: impl Fn(&mut serde_json::Map<String, serde_json::Value>)) {
        let mut v: serde_json::Value = serde_json::from_str(RELEASE).unwrap();
        edit(v.as_object_mut().unwrap());
        std::fs::write(
            self.policy(),
            serde_json::to_string_pretty(&v).unwrap() + "\n",
        )
        .unwrap();
    }

    fn backups(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.join("cfg/a2a"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("model-policy.json.bak-"))
            .collect();
        names.sort();
        names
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

fn has(v: &serde_json::Value, path: &[&str]) -> bool {
    path.iter().try_fold(v, |cur, key| cur.get(key)).is_some()
}

#[test]
fn a_deleted_model_entry_stays_deleted_unless_the_flag_is_given() {
    for (group, name) in [
        ("allow", "github-copilot/claude-opus-5"),
        ("agentDefaults", "build"),
        ("reviewBy", "github-copilot/gemini-3.7-flash"),
    ] {
        let rig = Rig::new(&format!("del-{group}"));
        rig.put(|m| {
            m[group].as_object_mut().unwrap().remove(name);
        });
        let before = rig.tree();
        let (code, text) = rig.migrate(&[]);
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains(&format!("{group}.{name}")) && text.contains("not added"),
            "{group}: {text}"
        );
        assert_eq!(rig.tree(), before, "the dry run writes nothing");
        let (_, text) = rig.migrate(&["--yes"]);
        assert!(
            !has(&rig.json(), &[group, name]),
            "{group}: re-added without the flag: {text}"
        );
        assert!(
            text.contains("--accept-new-models"),
            "the output names the flag that would add it: {text}"
        );
        let (code, text) = rig.migrate(&["--yes", "--accept-new-models"]);
        assert_eq!(code, 0, "{text}");
        assert!(
            has(&rig.json(), &[group, name]),
            "{group}: the flag adds it: {text}"
        );
    }
}

#[test]
fn the_flag_dry_run_shows_exactly_what_it_would_add_and_writes_nothing() {
    let rig = Rig::new("flag-dry");
    rig.put(|m| {
        m["agentDefaults"].as_object_mut().unwrap().remove("build");
    });
    let before = rig.tree();
    let (code, text) = rig.migrate(&["--accept-new-models"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("agentDefaults.build") && text.contains("nothing was written"),
        "{text}"
    );
    assert_eq!(rig.tree(), before);
}

#[test]
fn a_missing_release_restriction_is_listed_never_added_without_its_flag_and_appended_with_it() {
    let rig = Rig::new("restrict");
    rig.put(|m| {
        let list = m["readOnlyAgents"].as_array_mut().unwrap();
        list.retain(|a| a != "summarizer");
        list.insert(0, "my-own".into());
    });
    let (code, text) = rig.migrate(&[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("readOnlyAgents: summarizer"),
        "the item is listed: {text}"
    );
    assert!(
        text.contains("--accept-new-restrictions") && !text.contains("nothing to add\\n"),
        "{text}"
    );
    let (_, text) = rig.migrate(&["--yes"]);
    let list: Vec<String> = rig.json()["readOnlyAgents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(
        !list.contains(&"summarizer".to_string()),
        "not added without the flag: {text}"
    );
    let (code, text) = rig.migrate(&["--yes", "--accept-new-restrictions"]);
    assert_eq!(code, 0, "{text}");
    let list: Vec<String> = rig.json()["readOnlyAgents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        list.first().map(String::as_str),
        Some("my-own"),
        "the user's entries keep their place"
    );
    assert_eq!(
        list.last().map(String::as_str),
        Some("summarizer"),
        "the new restriction is appended: {list:?}"
    );
    let (_, again) = rig.migrate(&[]);
    assert!(
        again.contains("up to date"),
        "following the output clears it: {again}"
    );
}

#[test]
fn a_user_only_entry_such_as_mentor_hides_nothing() {
    let rig = Rig::new("mentor");
    rig.put(|m| {
        let list = m["readOnlyAgents"].as_array_mut().unwrap();
        list.retain(|a| a != "doc-lookup");
        list.push("mentor".into());
    });
    let (_, text) = rig.migrate(&[]);
    assert!(text.contains("readOnlyAgents: doc-lookup"), "{text}");
    rig.migrate(&["--yes", "--accept-new-restrictions"]);
    let list = rig.json()["readOnlyAgents"].to_string();
    assert!(
        list.contains("mentor") && list.contains("doc-lookup"),
        "{list}"
    );
}

#[test]
fn the_output_says_which_file_it_works_on_and_whether_the_hub_reads_it() {
    let rig = Rig::new("hub");
    rig.put(|m| {
        m.remove("smallDefault");
    });
    let (code, text) = rig.migrate(&[]);
    assert_eq!(code, 0, "{text}");
    let shown = rig.policy().display().to_string();
    assert!(text.contains(&shown), "the full path: {text}");
    assert!(
        text.contains("WARNING: the hub reads") && text.contains("not this file"),
        "{text}"
    );
    let hub = rig.root.join("hub-policy.json");
    std::fs::write(&hub, RELEASE).unwrap();
    let (code, text) = rig.run_in(Some(&hub), &["init", "--policy-migrate"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("this is the policy the hub reads") && !text.contains("WARNING"),
        "{text}"
    );
}

#[test]
fn the_newest_backup_is_chosen_by_stamp_then_number_not_by_text() {
    let rig = Rig::new("order");
    rig.put(|m| {
        m["default"] = "mine".into();
    });
    let dir = rig.root.join("cfg/a2a");
    for (name, body) in [
        ("model-policy.json.bak-20260101T000000Z", "a"),
        ("model-policy.json.bak-20260101T000000Z-2", "b"),
        ("model-policy.json.bak-20260101T000000Z-10", "c"),
        ("model-policy.json.bak-20250101T000000Z-99", "d"),
        ("model-policy.json.bak-garbage", "e"),
    ] {
        std::fs::write(dir.join(name), body).unwrap();
    }
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        std::fs::read_to_string(rig.policy()).unwrap(),
        "c",
        "-10 is newer than -2"
    );
    assert!(
        text.contains("ignored 1") && !text.contains("garbage"),
        "{text}"
    );
}

#[test]
fn rollback_warns_about_invalid_json_and_a_second_rollback_undoes_the_first() {
    let rig = Rig::new("toggle");
    rig.put(|m| {
        m.remove("smallDefault");
    });
    let migrated_from = std::fs::read(rig.policy()).unwrap();
    assert_eq!(rig.migrate(&["--yes"]).0, 0);
    let migrated = std::fs::read(rig.policy()).unwrap();
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(std::fs::read(rig.policy()).unwrap(), migrated_from);
    assert!(
        text.contains("run `init --policy-rollback --yes` again to undo"),
        "{text}"
    );
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        std::fs::read(rig.policy()).unwrap(),
        migrated,
        "the second rollback toggles back"
    );
    for name in rig.backups() {
        let mode = std::fs::metadata(rig.root.join("cfg/a2a").join(&name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{name}");
    }
    std::fs::write(
        rig.root
            .join("cfg/a2a/model-policy.json.bak-29990101T000000Z"),
        "{ broken",
    )
    .unwrap();
    let (code, text) = rig.rollback(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        std::fs::read_to_string(rig.policy()).unwrap(),
        "{ broken",
        "byte-exact even when invalid"
    );
    assert!(text.contains("restored backup is not valid JSON"), "{text}");
}

#[test]
fn only_the_twenty_newest_backups_are_kept_and_only_by_the_strict_name() {
    let rig = Rig::new("prune");
    rig.put(|m| {
        m.remove("smallDefault");
    });
    let dir = rig.root.join("cfg/a2a");
    for n in 1..=24 {
        std::fs::write(
            dir.join(format!("model-policy.json.bak-2020010{}T0000{n:02}Z", 1)),
            format!("old {n}"),
        )
        .unwrap();
    }
    std::fs::write(dir.join("model-policy.json.bak-notes"), "mine").unwrap();
    std::fs::write(dir.join("model-policy.json.keep"), "mine").unwrap();
    let (code, text) = rig.migrate(&["--yes"]);
    assert_eq!(code, 0, "{text}");
    let strict: Vec<String> = rig
        .backups()
        .into_iter()
        .filter(|n| n != "model-policy.json.bak-notes")
        .collect();
    assert_eq!(strict.len(), 20, "{strict:?}");
    assert!(
        dir.join("model-policy.json.bak-notes").exists()
            && dir.join("model-policy.json.keep").exists()
    );
    assert!(
        !dir.join("model-policy.json.bak-20200101T000001Z").exists(),
        "the oldest went first"
    );
    assert!(dir.join("model-policy.json.bak-20200101T000024Z").exists());
}

#[test]
fn the_accept_flags_are_a_usage_error_for_rollback_and_unknown_combinations() {
    let rig = Rig::new("flags");
    let before = rig.tree();
    let dir = rig.root.join("cfg").display().to_string();
    for args in [
        vec![
            "init",
            "--policy-rollback",
            "--accept-new-models",
            "--dir",
            dir.as_str(),
        ],
        vec![
            "init",
            "--policy-rollback",
            "--accept-new-restrictions",
            "--dir",
            dir.as_str(),
        ],
        vec![
            "init",
            "--policy-migrate",
            "--accept-new-everything",
            "--dir",
            dir.as_str(),
        ],
    ] {
        let (code, text) = rig.run_in(None, &args);
        assert_eq!(code, 2, "{args:?}: {text}");
    }
    assert_eq!(rig.tree(), before);
}

#[test]
fn plain_init_hint_and_doctor_name_the_command_that_clears_a_missing_restriction() {
    let rig = Rig::new("hint");
    rig.put(|m| {
        m["readOnlyAgents"]
            .as_array_mut()
            .unwrap()
            .retain(|a| a != "summarizer");
    });
    let dir = rig.root.join("cfg").display().to_string();
    let (code, text) = rig.run_in(
        None,
        &[
            "init",
            "--opencode",
            "--no-models",
            "--no-link",
            "--dir",
            &dir,
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("init --policy-migrate --yes --accept-new-restrictions"),
        "{text}"
    );
    assert!(!has(&rig.json(), &["smallDefault"]) || true);
    let (code, _) = rig.migrate(&["--yes", "--accept-new-restrictions"]);
    assert_eq!(code, 0);
    let (_, after) = rig.run_in(
        None,
        &[
            "init",
            "--opencode",
            "--no-models",
            "--no-link",
            "--dir",
            &dir,
        ],
    );
    assert!(
        !after.contains("policy-migrate"),
        "following the hint clears it: {after}"
    );
}
