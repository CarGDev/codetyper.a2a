//! `codetypera2a usage` through the real binary: read-only by default, the settings file, `--set`, the JSON shape and a
//! busy ledger. Everything runs in a temp runtime home with a fixed clock (`A2A_USAGE_NOW`) and `TZ=UTC`.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const NOW: &str = "2026-12-10T12:00:00Z";
const DISCLAIMER: &str = "counts tokens reported by opencode for provider github-copilot; these are not Copilot billing credits";
type Case<'a> = (&'a str, &'a [(&'a str, u64)], &'a str, &'a str);
const OFF: &str = "usage meter is off (enable with: codetypera2a usage --set enabled=true)";

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        Rig {
            root: root.canonicalize().unwrap(),
        }
    }

    fn rt(&self) -> PathBuf {
        self.root.join("rt")
    }

    fn config(&self) -> PathBuf {
        self.rt().join("usage.json")
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
            .arg("usage")
            .args(args)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("CODETYPERA2A_HOME", self.rt())
            .env("A2A_USAGE_NOW", NOW)
            .env("TZ", "UTC")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn write_config(&self, text: &str) {
        std::fs::create_dir_all(self.rt()).unwrap();
        std::fs::write(self.config(), text).unwrap();
    }

    fn seed(&self, tokens: &[(&str, u64)]) {
        let dir = self.rt().join("usage");
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = String::new();
        for (n, (provider, input)) in tokens.iter().enumerate() {
            text.push_str(&format!(
                "{{\"seq\":{},\"ts\":\"2026-12-05T00:00:00Z\",\"session\":\"s\",\"provider\":\"{provider}\",\"model\":\"gpt-5\",\"input\":{input},\"output\":0,\"reasoning\":0,\"cache_read\":0,\"cache_write\":0,\"cost\":null}}\n",
                n + 1
            ));
        }
        std::fs::write(dir.join("ledger.jsonl"), text).unwrap();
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

#[test]
fn by_default_it_is_read_only_and_says_the_meter_is_off() {
    let rig = Rig::new("off");
    let before = rig.tree();
    let (code, out, err) = rig.run(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out.trim(), OFF);
    assert_eq!(
        rig.tree(),
        before,
        "nothing, not even a folder, was created"
    );
    assert!(!rig.rt().exists());
}

#[test]
fn reading_an_existing_ledger_changes_nothing() {
    let rig = Rig::new("readonly");
    rig.write_config(r#"{"enabled":true,"budget_tokens":30000}"#);
    rig.seed(&[("github-copilot", 100)]);
    std::fs::write(rig.rt().join("usage/ledger.lock"), "").unwrap();
    let before = rig.tree();
    let (code, out, err) = rig.run(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(rig.tree(), before);
}

#[test]
fn the_text_shows_the_line_the_level_and_the_disclaimer() {
    let cases: [Case; 5] = [
        (
            r#"{"enabled":true}"#,
            &[],
            "no usage yet this cycle",
            "normal",
        ),
        (
            r#"{"enabled":true}"#,
            &[("github-copilot", 1_234_567)],
            "1,234,567 tokens this cycle · resets Jan 1",
            "normal",
        ),
        (
            r#"{"enabled":true,"budget_tokens":30000}"#,
            &[("github-copilot", 22_798), ("openai", 9_999)],
            "22,798 / 30,000 tokens · resets Jan 1",
            "normal",
        ),
        (
            r#"{"enabled":true,"budget_tokens":30000}"#,
            &[("github-copilot", 24_000)],
            "24,000 / 30,000 tokens · resets Jan 1",
            "warn",
        ),
        (
            r#"{"enabled":true,"budget_tokens":30000}"#,
            &[("github-copilot", 45_000)],
            "45,000 / 30,000 tokens · resets Jan 1",
            "alert",
        ),
    ];
    for (n, (config, rows, line, level)) in cases.iter().enumerate() {
        let rig = Rig::new(&format!("text{n}"));
        rig.write_config(config);
        if !rows.is_empty() {
            rig.seed(rows);
        }
        let (code, out, err) = rig.run(&[]);
        assert_eq!(code, 0, "{out}{err}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines,
            [*line, &format!("level: {level}"), DISCLAIMER],
            "case {n}"
        );
        for l in out.lines().filter(|l| *l != DISCLAIMER) {
            assert!(!l.to_lowercase().contains("credit"), "{l}");
        }
    }
}

#[test]
fn json_has_a_stable_object_in_a_fixed_key_order() {
    let rig = Rig::new("json");
    rig.write_config(r#"{"enabled":true,"budget_tokens":30000}"#);
    rig.seed(&[("github-copilot", 22_798)]);
    let (code, out, err) = rig.run(&["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "enabled",
            "provider",
            "budgetTokens",
            "resetDay",
            "warnAt",
            "alertAt",
            "cycleStart",
            "nextReset",
            "usedTokens",
            "level",
            "text",
            "hidden",
            "warn",
            "error"
        ]
    );
    let want = serde_json::json!({
        "enabled": true, "provider": "github-copilot", "budgetTokens": 30000, "resetDay": 1, "warnAt": 0.8, "alertAt": 0.95,
        "cycleStart": "2026-12-01T00:00:00Z", "nextReset": "2027-01-01T00:00:00Z", "usedTokens": 22798, "level": "normal",
        "text": "22,798 / 30,000 tokens · resets Jan 1", "hidden": false, "warn": null, "error": null
    });
    assert_eq!(v, want);
    assert!(!out.contains("credit"), "{out}");
    let off = Rig::new("json-off");
    let (code, out, _) = off.run(&["--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (
            v["enabled"].clone(),
            v["hidden"].clone(),
            v["text"].clone(),
            v["usedTokens"].clone()
        ),
        (false.into(), true.into(), serde_json::Value::Null, 0.into())
    );
}

#[test]
fn set_writes_the_file_atomically_private_and_keeps_a_backup_of_the_old_one() {
    let rig = Rig::new("set");
    let (code, out, err) = rig.run(&[
        "--set",
        "enabled=true",
        "--set",
        "budget=500",
        "--set",
        "reset_day=15",
        "--set",
        "warn_at=0.5",
        "--set",
        "alert_at=0.9",
        "--set",
        "provider=openai",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let mode = std::fs::metadata(rig.config())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(rig.config()).unwrap()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"enabled": true, "provider": "openai", "budget_tokens": 500, "reset_day": 15, "warn_at": 0.5, "alert_at": 0.9})
    );
    assert!(
        out.contains("budget=500") && out.contains("provider=openai"),
        "{out}"
    );
    let (_, again, _) = rig.run(&["--json"]);
    assert!(again.contains("\"budgetTokens\": 500"), "{again}");
    let old = std::fs::read(rig.config()).unwrap();
    assert_eq!(rig.run(&["--set", "budget=900"]).0, 0);
    let backups: Vec<_> = std::fs::read_dir(rig.rt())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("usage.json.bak-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(backups[0].path()).unwrap(), old);
    let (_, same, _) = rig.run(&["--set", "budget=900"]);
    assert!(!same.is_empty());
    let count = std::fs::read_dir(rig.rt())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("usage.json.bak-")
        })
        .count();
    assert_eq!(count, 1, "an unchanged file is not backed up again");
}

#[test]
fn an_invalid_or_repeated_set_is_a_usage_error_and_writes_nothing() {
    let rig = Rig::new("badset");
    rig.write_config(r#"{"enabled":true}"#);
    let before = rig.tree();
    let cases: [&[&str]; 14] = [
        &["--set", "budget=0"],
        &["--set", "budget=-5"],
        &["--set", "budget=abc"],
        &["--set", "reset_day=29"],
        &["--set", "reset_day=0"],
        &["--set", "warn_at=0.9", "--set", "alert_at=0.8"],
        &["--set", "provider=a/b"],
        &["--set", "provider=a\u{7}b"],
        &["--set", "enabled=maybe"],
        &["--set", "budget=1", "--set", "budget=2"],
        &["--set", "colour=red"],
        &["--set"],
        &["--set", "budget"],
        &["--bogus"],
    ];
    for args in cases {
        let (code, out, err) = rig.run(args);
        assert_eq!(code, 2, "{args:?}: {out}{err}");
    }
    assert_eq!(rig.tree(), before);
}

#[test]
fn a_bad_settings_file_is_an_error_naming_the_problem_and_json_mode_still_answers() {
    let long = format!(
        "{{\"enabled\":true,\"provider\":\"{}\"}}",
        "x".repeat(70_000)
    );
    let cases: [(&str, String, &str); 6] = [
        (
            "unknown",
            r#"{"enabled":true,"colour":"red"}"#.into(),
            "colour",
        ),
        (
            "dup",
            r#"{"enabled":true,"enabled":false}"#.into(),
            "repeats a key",
        ),
        ("big", long, "too large"),
        ("type", r#"{"enabled":"yes"}"#.into(), "enabled"),
        (
            "range",
            r#"{"enabled":true,"reset_day":31}"#.into(),
            "reset_day",
        ),
        ("syntax", "{ nope".into(), "not valid JSON"),
    ];
    for (name, text, needle) in cases {
        let rig = Rig::new(&format!("bad-{name}"));
        rig.write_config(&text);
        let (code, out, err) = rig.run(&[]);
        assert_eq!(code, 1, "{name}: {out}{err}");
        assert!(err.contains(needle), "{name}: {err}");
        let (code, out, _) = rig.run(&["--json"]);
        assert_eq!(code, 1, "{name}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(
            v["error"].as_str().is_some_and(|e| e.contains(needle)),
            "{name}: {out}"
        );
        assert_eq!(
            (v["hidden"].clone(), v["text"].clone()),
            (true.into(), serde_json::Value::Null)
        );
        let before = rig.tree();
        assert_eq!(
            rig.run(&["--set", "budget=5"]).0,
            1,
            "{name}: --set does not overwrite a file it cannot read"
        );
        assert_eq!(rig.tree(), before);
    }
}

#[test]
fn a_symlinked_settings_file_is_refused() {
    let rig = Rig::new("link");
    std::fs::create_dir_all(rig.rt()).unwrap();
    let real = rig.root.join("real.json");
    std::fs::write(&real, r#"{"enabled":true}"#).unwrap();
    std::os::unix::fs::symlink(&real, rig.config()).unwrap();
    let (code, _, err) = rig.run(&[]);
    assert_eq!(code, 1);
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(rig.run(&["--set", "budget=5"]).0, 1);
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        r#"{"enabled":true}"#
    );
}

#[test]
fn a_busy_ledger_is_reported_within_a_bounded_time_not_waited_for() {
    let rig = Rig::new("busy");
    rig.write_config(r#"{"enabled":true}"#);
    rig.seed(&[("github-copilot", 1)]);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(rig.rt().join("usage/ledger.lock"))
        .unwrap();
    lock.lock().unwrap();
    let started = std::time::Instant::now();
    let (code, out, err) = rig.run(&[]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("ledger is busy, try again"), "{err}");
    drop(lock);
    assert_eq!(rig.run(&[]).0, 0, "free again");
}

#[test]
fn help_lists_the_command_and_says_tokens_not_credits() {
    let rig = Rig::new("help");
    let out = Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .arg("help")
        .env("HOME", &rig.root)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("usage [--json] [--set key=value]"), "{text}");
    assert!(text.contains("not Copilot billing credits"), "{text}");
}
