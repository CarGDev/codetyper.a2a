//! Unit tests of the Claude Code target.
use super::*;

pub(super) fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-claude-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn read(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn the_pane_is_installed_once_without_tests_and_edits_survive() {
    let dir = tmp("pane");
    let dirs = Dirs {
        root: dir.clone(),
        mcp_file: dir.join(".claude.json"),
    };
    let mut m = Manifest::default();
    let first = install_pane(&dirs, &mut m, false).unwrap();
    assert!(
        first.written >= 5 && first.current == 0 && first.kept.is_empty(),
        "{first:?}"
    );
    let plugin = dir.join("a2a-marketplace/a2a-pane");
    assert!(
        plugin.join(".claude-plugin/plugin.json").exists()
            && plugin.join("hooks/register.tsx").exists()
    );
    assert!(
        !plugin.join("a2a-pane.test.tsx").exists(),
        "tests are not shipped"
    );
    let market = read(&dir.join("a2a-marketplace/.claude-plugin/marketplace.json"));
    assert_eq!(market["plugins"][0]["source"], "./a2a-pane");
    assert_eq!(
        install_pane(&dirs, &mut m, false).unwrap().written,
        0,
        "an up-to-date install writes nothing"
    );
    std::fs::write(plugin.join("hooks/register.tsx"), "mine").unwrap();
    let again = install_pane(&dirs, &mut m, false).unwrap();
    assert_eq!((again.written, again.kept.len()), (0, 1), "{again:?}");
    assert_eq!(
        std::fs::read_to_string(plugin.join("hooks/register.tsx")).unwrap(),
        "mine"
    );
    assert_eq!(
        install_pane(&dirs, &mut m, true).unwrap().written,
        1,
        "--force restores"
    );
    assert_ne!(
        std::fs::read_to_string(plugin.join("hooks/register.tsx")).unwrap(),
        "mine"
    );
    assert_eq!(
        install_command(Path::new("/x/oc")),
        "a2a-pane@codetypera2a --scope user --config exe='/x/oc'"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn files_we_wrote_are_refreshed_edited_or_unknown_ones_are_kept() {
    let dir = tmp("sync");
    let mut m = Manifest::default();
    let w = |m: &mut Manifest, rel: &str, c: &str, force: bool| {
        sync_file(&dir, rel, c.as_bytes(), m, force).unwrap()
    };
    assert_eq!(w(&mut m, "a.md", "v1", false).written, 1);
    assert_eq!(w(&mut m, "a.md", "v1", false).current, 1);
    assert_eq!(
        w(&mut m, "a.md", "v2", false).written,
        1,
        "unedited since we wrote it: the new release replaces it"
    );
    std::fs::write(dir.join("a.md"), "mine").unwrap();
    assert_eq!(
        w(&mut m, "a.md", "v3", false).kept,
        ["a.md"],
        "edited: kept"
    );
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "mine");
    std::fs::write(dir.join("old.md"), "from before the manifest").unwrap();
    assert_eq!(
        w(&mut m, "old.md", "v1", false).written,
        1,
        "no manifest entry and different: replaced"
    );
    let copy = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("old.md.bak-"))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(copy.path()).unwrap(),
        "from before the manifest",
        "the old copy is kept"
    );
    m.save(&dir).unwrap();
    let again = Manifest::load(&dir);
    assert_eq!(
        w(&mut { again }, "old.md", "v1", false).current,
        1,
        "the manifest survives a save/load"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn no_claude(_: &[String]) -> Result<Ran, String> {
    Err("cannot run claude: not installed".into())
}

/// A scripted `claude`: records every call and answers the two list commands from the given state.
struct Fake {
    calls: std::cell::RefCell<Vec<String>>,
    markets: &'static str,
    plugins: std::cell::RefCell<String>,
    fail_on: Option<&'static str>,
}

impl Fake {
    fn new(markets: &'static str, plugins: &str) -> Fake {
        Fake {
            calls: Default::default(),
            markets,
            plugins: plugins.to_string().into(),
            fail_on: None,
        }
    }

    fn run(&self, args: &[String]) -> Result<Ran, String> {
        let line = args.join(" ");
        self.calls.borrow_mut().push(line.clone());
        let ran = |ok: bool, out: &str, err: &str| {
            Ok(Ran {
                ok,
                out: out.into(),
                err: err.into(),
            })
        };
        if self.fail_on.is_some_and(|f| line.starts_with(f)) {
            return ran(false, "", "boom\nsecond line");
        }
        match line.as_str() {
            "plugin marketplace list --json" => ran(true, self.markets, ""),
            "plugin list --json" => ran(true, &self.plugins.borrow(), ""),
            _ => ran(true, "ok", ""),
        }
    }

    fn mutations(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .filter(|c| !c.ends_with("list --json"))
            .cloned()
            .collect()
    }
}

fn pane_dirs(name: &str) -> Dirs {
    let dir = tmp(name);
    let dirs = Dirs {
        root: dir.clone(),
        mcp_file: dir.join(".claude.json"),
    };
    install_pane(&dirs, &mut Manifest::default(), false).unwrap();
    dirs
}

#[test]
fn a_fresh_config_gets_the_marketplace_added_and_the_pane_installed() {
    let dirs = pane_dirs("setup-fresh");
    let fake = Fake::new("[]", "[]");
    let lines = setup_plugin(&dirs, Path::new("/x/my bin/codetypera2a"), &|a| fake.run(a));
    let market = marketplace_dir(&dirs).display().to_string();
    assert_eq!(
        fake.mutations(),
        [
            format!("plugin marketplace add {market}"),
            "plugin install a2a-pane@codetypera2a --scope user --config exe=/x/my bin/codetypera2a"
                .to_string()
        ]
    );
    assert!(
        lines.len() == 2 && lines[0].contains("added") && lines[1].contains("installed"),
        "{lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dirs.root);
}

#[test]
fn a_second_run_only_reads_state() {
    let dirs = pane_dirs("setup-again");
    let version = installed_version(&dirs).unwrap();
    let plugins =
        format!(r#"[{{"id":"a2a-pane@codetypera2a","version":"{version}","enabled":true}}]"#);
    let fake = Fake::new(r#"[{"name":"codetypera2a"}]"#, &plugins);
    let lines = setup_plugin(&dirs, Path::new("/x/a"), &|a| fake.run(a));
    assert!(fake.mutations().is_empty(), "{:?}", fake.calls);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("already installed"), "{lines:?}");
    let _ = std::fs::remove_dir_all(&dirs.root);
}

#[test]
fn a_changed_plugin_version_updates_instead_of_reinstalling() {
    let dirs = pane_dirs("setup-update");
    let fake = Fake::new(
        r#"[{"name":"codetypera2a"}]"#,
        r#"[{"id":"a2a-pane@codetypera2a","version":"0.0.1"}]"#,
    );
    let lines = setup_plugin(&dirs, Path::new("/x/a"), &|a| fake.run(a));
    assert_eq!(
        fake.mutations(),
        [
            "plugin marketplace update codetypera2a",
            "plugin update a2a-pane@codetypera2a --scope user"
        ]
    );
    assert!(lines[0].contains("updated from 0.0.1"), "{lines:?}");
    let _ = std::fs::remove_dir_all(&dirs.root);
}

#[test]
fn a_failing_step_is_a_line_with_the_manual_commands_not_an_error() {
    let dirs = pane_dirs("setup-fail");
    let mut fake = Fake::new("[]", "[]");
    fake.fail_on = Some("plugin install");
    let lines = setup_plugin(&dirs, Path::new("/x/a"), &|a| fake.run(a));
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("NOT enabled")
            && lines[0].contains("failed: boom")
            && !lines[0].contains("second line"),
        "{lines:?}"
    );
    assert!(
        lines[0].contains("claude plugin marketplace add")
            && lines[0].contains("claude plugin install a2a-pane@codetypera2a"),
        "{lines:?}"
    );
    let missing = setup_plugin(&dirs, Path::new("/x/a"), &no_claude);
    assert!(missing[0].contains("cannot run claude"), "{missing:?}");
    let _ = std::fs::remove_dir_all(&dirs.root);
}

#[test]
fn an_older_release_of_the_pane_is_replaced_and_then_updated_in_claude() {
    let dir = tmp("setup-stale");
    let dirs = Dirs {
        root: dir.clone(),
        mcp_file: dir.join(".claude.json"),
    };
    let mut m = Manifest::default();
    install_pane(&dirs, &mut m, false).unwrap();
    let manifest = marketplace_dir(&dirs).join("a2a-pane").join(PLUGIN_JSON);
    let old = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace(&embedded_version().unwrap(), "0.0.1");
    std::fs::write(&manifest, &old).unwrap();
    m.files.insert(
        format!("a2a-marketplace/a2a-pane/{PLUGIN_JSON}"),
        hash(old.as_bytes()),
    );
    m.save(&dir).unwrap();
    let fake = Fake::new(
        r#"[{"name":"codetypera2a"}]"#,
        r#"[{"id":"a2a-pane@codetypera2a","version":"0.0.1"}]"#,
    );
    let lines = run(
        &dirs,
        Path::new("/x/a"),
        &Opts {
            force: false,
            md_only: false,
            default_agent: false,
        },
        &|a| fake.run(a),
    )
    .unwrap();
    assert_eq!(
        installed_version(&dirs),
        embedded_version(),
        "the new files replaced the old ones"
    );
    assert!(
        fake.mutations()
            .iter()
            .any(|c| c.starts_with("plugin update a2a-pane@codetypera2a")),
        "{:?}",
        fake.calls
    );
    assert!(
        lines.iter().any(|l| l.contains("updated from 0.0.1")),
        "{lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_manifest_is_written_atomically_with_mode_0644_and_never_through_a_symlink() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("manifest-save");
    let mut m = Manifest::default();
    m.record("a.md", "h1".into());
    m.save(&dir).unwrap();
    let mode = std::fs::metadata(dir.join(MANIFEST))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644);
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [MANIFEST], "no temp file is left behind");
    assert!(!Manifest::load(&dir).is_corrupt());

    let linked = tmp("manifest-link");
    let target = linked.join("elsewhere.json");
    std::fs::write(&target, "KEEP").unwrap();
    std::os::unix::fs::symlink(&target, linked.join(MANIFEST)).unwrap();
    assert!(m.save(&linked).is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "KEEP");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&linked);
}

#[test]
fn a_missing_manifest_is_empty_and_a_damaged_one_is_reported() {
    let dir = tmp("manifest-corrupt");
    let missing = Manifest::load(&dir);
    assert!(missing.is_empty() && !missing.is_corrupt());
    for bad in ["{ \"files\": {\"a.md\": \"h", "[]", "{\"files\": 3}", ""] {
        std::fs::write(dir.join(MANIFEST), bad).unwrap();
        let m = Manifest::load(&dir);
        assert!(m.is_empty() && m.is_corrupt(), "{bad:?}");
    }
    std::fs::write(dir.join(MANIFEST), "{\"files\":{\"a.md\":\"h1\"}}").unwrap();
    let ok = Manifest::load(&dir);
    assert_eq!(ok.recorded("a.md"), Some("h1"));
    assert!(!ok.is_corrupt());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreadable_installed_file_is_kept_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("sync-unreadable");
    std::fs::create_dir_all(dir.join("locked.md")).unwrap();
    let mut m = Manifest::default();
    let out = sync_file(&dir, "locked.md", b"new", &mut m, true).unwrap_or_default();
    assert!(
        dir.join("locked.md").is_dir(),
        "a folder is never replaced by a file"
    );
    assert_eq!(out.written, 0);
    std::fs::write(dir.join("denied.md"), "mine").unwrap();
    std::fs::set_permissions(
        dir.join("denied.md"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    if std::fs::read(dir.join("denied.md")).is_err() {
        let out = sync_file(&dir, "denied.md", b"new", &mut m, false).unwrap();
        assert_eq!((out.written, out.kept), (0, vec!["denied.md".to_string()]));
    }
    let _ = std::fs::set_permissions(
        dir.join("denied.md"),
        std::fs::Permissions::from_mode(0o600),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
