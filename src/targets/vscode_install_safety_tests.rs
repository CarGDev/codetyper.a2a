//! The review findings of the write engine: nothing unreadable is overwritten, symlinks are never followed, and a
//! failure part-way keeps what was written. Temp folders only.
use super::*;
use crate::targets::target::Template;
use std::path::{Path, PathBuf};

const TEMPLATES: [Template; 2] = [
    Template {
        name: "build",
        raw: "---\ndescription: Builds\n---\nBody of build, long enough to matter.\n",
    },
    Template {
        name: "plan",
        raw: "---\ndescription: Plans\n---\nBody of plan.\n",
    },
];
const EXE: &str = "/opt/bin/codetypera2a";

struct Rig {
    root: PathBuf,
    ws: PathBuf,
    home: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-vscs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ws")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        let root = root.canonicalize().unwrap();
        Rig {
            ws: root.join("ws"),
            home: root.join("home"),
            root,
        }
    }

    fn plan(&self) -> Plan {
        plan(
            &self.ws,
            &self.home,
            Path::new(EXE),
            McpTarget::User,
            &TEMPLATES,
        )
        .unwrap()
    }

    fn mcp(&self) -> PathBuf {
        self.home.join(".copilot/mcp-config.json")
    }

    fn agent(&self, name: &str) -> PathBuf {
        self.ws.join(format!(".github/agents/{name}.agent.md"))
    }

    fn mcp_action(&self) -> Action {
        self.plan()
            .items
            .into_iter()
            .find(|i| i.kind == Kind::Mcp)
            .unwrap()
            .action
    }

    fn install(&self) {
        apply(&self.plan(), true, false).unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // chmod 000 files must be removable again
        use std::os::unix::fs::PermissionsExt;
        for p in [self.mcp(), self.agent("build")] {
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn user_can_read_chmod_000(path: &Path) -> bool {
    std::fs::read(path).is_ok()
}

/// True (and says so on stderr) when the permission test cannot mean anything because the process can read a mode-000
/// file, as root can: the test then skips loudly instead of passing silently.
fn skip_as_root(path: &Path) -> bool {
    let readable = user_can_read_chmod_000(path);
    if readable {
        eprintln!(
            "SKIPPED: a chmod 000 file is readable here (running as root); the permission assertions did not run"
        );
    }
    readable
}

#[test]
fn a_non_utf8_mcp_file_is_refused_and_never_replaced() {
    let rig = Rig::new("nonutf8");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), [0xff, 0xfe, 0x00, 0x7b]).unwrap();
    assert!(
        matches!(rig.mcp_action(), Action::Refused(_)),
        "{:?}",
        rig.mcp_action()
    );
    apply(&rig.plan(), true, true).unwrap();
    assert_eq!(std::fs::read(rig.mcp()).unwrap(), [0xff, 0xfe, 0x00, 0x7b]);
    let leftovers: Vec<_> = std::fs::read_dir(rig.home.join(".copilot"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(leftovers.len(), 1, "no backup or temp file: {leftovers:?}");
}

#[test]
fn an_unreadable_mcp_file_is_refused_and_never_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("chmod");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), r#"{"mcpServers":{"mine":{"command":"x"}}}"#).unwrap();
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o000)).unwrap();
    if skip_as_root(&rig.mcp()) {
        return;
    }
    assert!(matches!(rig.mcp_action(), Action::Refused(_)));
    apply(&rig.plan(), true, true).unwrap();
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        std::fs::read_to_string(rig.mcp()).unwrap(),
        r#"{"mcpServers":{"mine":{"command":"x"}}}"#
    );
}

#[test]
fn an_unreadable_agent_file_is_refused_and_a_non_utf8_one_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("agentfiles");
    rig.install();
    let original_build = std::fs::read(rig.agent("build")).unwrap();
    std::fs::write(rig.agent("plan"), [0xff, 0x00, 0xfe]).unwrap();
    let kept = rig.plan();
    let plan_item = kept
        .items
        .iter()
        .find(|i| i.path == rig.agent("plan"))
        .unwrap();
    assert!(
        matches!(plan_item.action, Action::KeepEdited(_)),
        "{:?}",
        plan_item.action
    );
    std::fs::set_permissions(rig.agent("build"), std::fs::Permissions::from_mode(0o000)).unwrap();
    if skip_as_root(&rig.agent("build")) {
        return;
    }
    let refused = rig.plan();
    let item = refused
        .items
        .iter()
        .find(|i| i.path == rig.agent("build"))
        .unwrap();
    assert!(
        matches!(item.action, Action::Refused(_)),
        "{:?}",
        item.action
    );
    apply(&refused, true, false).unwrap();
    assert_eq!(
        std::fs::read(rig.agent("plan")).unwrap().len(),
        3,
        "kept, not replaced without force"
    );
    std::fs::set_permissions(rig.agent("build"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        std::fs::read(rig.agent("build")).unwrap(),
        original_build,
        "the refused agent file is byte-identical after the apply"
    );
}

#[test]
fn a_directory_where_the_mcp_file_should_be_is_refused() {
    let rig = Rig::new("dirmcp");
    std::fs::create_dir_all(rig.mcp()).unwrap();
    assert!(matches!(rig.mcp_action(), Action::Refused(_)));
}

#[cfg(unix)]
#[test]
fn removable_ignores_files_below_a_symlinked_agents_folder() {
    let rig = Rig::new("rm-link");
    rig.install();
    let outside = rig.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for name in ["build", "plan"] {
        std::fs::copy(rig.agent(name), outside.join(format!("{name}.agent.md"))).unwrap();
    }
    std::fs::remove_dir_all(rig.ws.join(".github/agents")).unwrap();
    std::os::unix::fs::symlink(&outside, rig.ws.join(".github/agents")).unwrap();
    assert!(removable(&rig.ws).is_empty(), "{:?}", removable(&rig.ws));
    let plan = rig.plan();
    assert!(
        plan.items
            .iter()
            .filter(|i| i.kind == Kind::Agent)
            .all(|i| matches!(i.action, Action::Refused(_)))
    );
    apply(&plan, true, true).unwrap();
    assert!(outside.join("build.agent.md").is_file());
}

#[test]
fn an_identical_mcp_file_with_a_wide_mode_is_tightened_without_rewriting_it() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("tighten");
    rig.install();
    let before = std::fs::read(rig.mcp()).unwrap();
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o644)).unwrap();
    apply(&rig.plan(), false, false).unwrap();
    assert_eq!(
        std::fs::metadata(rig.mcp()).unwrap().permissions().mode() & 0o777,
        0o644,
        "a dry run changes nothing"
    );
    let report = apply(&rig.plan(), true, false).unwrap();
    assert_eq!(report.written, 0);
    assert_eq!(
        std::fs::metadata(rig.mcp()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(rig.mcp()).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn a_non_utf8_exe_path_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let rig = Rig::new("exe");
    let exe = Path::new(std::ffi::OsStr::from_bytes(
        b"/opt/bin/\xff\xfe/codetypera2a",
    ));
    assert!(plan(&rig.ws, &rig.home, exe, McpTarget::User, &TEMPLATES).is_err());
}

#[test]
fn a_second_plan_is_all_unchanged_and_reading_it_changes_nothing() {
    let rig = Rig::new("silent");
    rig.install();
    let before = std::fs::read(rig.mcp()).unwrap();
    assert!(
        rig.plan()
            .items
            .iter()
            .all(|i| i.action == Action::Unchanged)
    );
    assert_eq!(std::fs::read(rig.mcp()).unwrap(), before);
}

fn seeded_mcp(rig: &Rig) -> &'static str {
    const OLD: &str = r#"{"mcpServers":{"mine":{"command":"x"}}}"#;
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), OLD).unwrap();
    OLD
}

fn all_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            out.extend(all_files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn a_failure_part_way_keeps_the_manifest_and_returns_what_was_written() {
    let rig = Rig::new("partial");
    let old = seeded_mcp(&rig);
    let only_mcp_fails = |from: &Path, to: &Path| {
        if to.to_string_lossy().ends_with("mcp-config.json") {
            Err(std::io::Error::other("disk gone"))
        } else {
            std::fs::rename(from, to)
        }
    };
    let err = apply_with(&rig.plan(), true, false, &only_mcp_fails).unwrap_err();
    assert!(err.message.contains("mcp-config.json"), "{}", err.message);
    assert_eq!(
        err.partial.written, 2,
        "both agent files were written before the mcp write failed"
    );
    assert_eq!(
        std::fs::read_to_string(rig.mcp()).unwrap(),
        old,
        "the old file is byte-identical"
    );
    let files = all_files(&rig.root);
    assert!(
        files
            .iter()
            .all(|p| !p.to_string_lossy().contains("a2a-tmp")),
        "{files:?}"
    );
    let manifest = crate::targets::claude::Manifest::load(&rig.ws.join(".github"));
    assert!(
        manifest.recorded("agents/build.agent.md").is_some()
            && manifest.recorded("agents/plan.agent.md").is_some()
    );
    assert!(
        rig.plan()
            .items
            .iter()
            .filter(|i| i.kind == Kind::Agent)
            .all(|i| i.action == Action::Unchanged)
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_manifest_stops_the_install_before_anything_is_written() {
    let rig = Rig::new("manifest-link");
    std::fs::create_dir_all(rig.ws.join(".github")).unwrap();
    let outside = rig.root.join("outside.json");
    std::fs::write(&outside, "KEEP").unwrap();
    std::os::unix::fs::symlink(&outside, rig.ws.join(".github/.a2a-manifest.json")).unwrap();
    let err = apply(&rig.plan(), true, false).unwrap_err();
    assert!(err.message.contains("symlink"), "{}", err.message);
    assert_eq!(err.partial.written, 0);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "KEEP");
    assert!(!rig.agent("build").exists() && !rig.mcp().exists());
}

#[test]
fn a_damaged_manifest_is_reported_files_are_kept_and_it_is_not_overwritten_without_force() {
    let rig = Rig::new("manifest-corrupt");
    rig.install();
    let manifest_path = rig.ws.join(".github/.a2a-manifest.json");
    std::fs::write(&manifest_path, "{ \"files\": {\"agents/build.agent").unwrap();
    let newer = [Template {
        name: "build",
        raw: "---\ndescription: Builds better\n---\nNew body.\n",
    }];
    let plan = plan(&rig.ws, &rig.home, Path::new(EXE), McpTarget::User, &newer).unwrap();
    assert!(
        plan.notes
            .iter()
            .any(|n| n.contains("manifest") && n.contains("damaged")),
        "{:?}",
        plan.notes
    );
    let item = plan
        .items
        .iter()
        .find(|i| i.path == rig.agent("build"))
        .unwrap();
    assert!(
        matches!(&item.action, Action::KeepEdited(why) if why.contains("manifest")),
        "{:?}",
        item.action
    );
    let before = std::fs::read(rig.agent("build")).unwrap();
    apply(&plan, true, false).unwrap();
    assert_eq!(
        std::fs::read(&manifest_path).unwrap(),
        b"{ \"files\": {\"agents/build.agent"
    );
    assert_eq!(std::fs::read(rig.agent("build")).unwrap(), before);
}

#[test]
fn a_backup_never_overwrites_an_older_one_with_the_same_name() {
    let rig = Rig::new("backup");
    let file = rig.ws.join("x.agent.md");
    std::fs::write(&file, "mine").unwrap();
    let first = crate::targets::atomic::backup_stamped(&file, "20260101T000000Z").unwrap();
    std::fs::write(&file, "changed").unwrap();
    let second = crate::targets::atomic::backup_stamped(&file, "20260101T000000Z").unwrap();
    assert_ne!(first, second);
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "changed");
}

#[test]
fn a_path_outside_its_root_is_blocked_not_waved_through() {
    assert!(blocked(Path::new("/a/root"), Path::new("/b/elsewhere/x"), true).is_some());
    assert!(blocked(Path::new("/a/root"), Path::new("/a/root/../x"), true).is_some());
    assert!(blocked(Path::new("/a/root"), Path::new("/a/root-sibling/x"), true).is_some());
    assert!(
        blocked(
            Path::new("/a/root"),
            Path::new("/a/root/not/there/yet"),
            true
        )
        .is_none()
    );
}

#[test]
fn a_file_changed_between_the_plan_and_the_apply_is_refused_not_overwritten() {
    let rig = Rig::new("drift");
    rig.install();
    let newer = [Template {
        name: "build",
        raw: "---\ndescription: Builds better\n---\nNew body.\n",
    }];
    let plan = plan(&rig.ws, &rig.home, Path::new(EXE), McpTarget::User, &newer).unwrap();
    let item = plan
        .items
        .iter()
        .find(|i| i.path == rig.agent("build"))
        .unwrap();
    assert_eq!(item.action, Action::Update);
    std::fs::write(rig.agent("build"), "typed after the plan was made").unwrap();
    let report = apply(&plan, true, true).unwrap();
    assert_eq!(
        std::fs::read_to_string(rig.agent("build")).unwrap(),
        "typed after the plan was made"
    );
    assert_eq!(report.written, 0);
    assert!(
        report.refused >= 1 && report.backups.is_empty(),
        "{report:?}"
    );

    // the mcp file changing in between is refused the same way
    let rig = Rig::new("drift-mcp");
    let old = seeded_mcp(&rig);
    let plan = rig.plan();
    std::fs::write(
        rig.mcp(),
        r#"{"mcpServers":{"mine":{"command":"changed"}}}"#,
    )
    .unwrap();
    let report = apply(&plan, true, false).unwrap();
    assert_ne!(old, "");
    assert_eq!(
        std::fs::read_to_string(rig.mcp()).unwrap(),
        r#"{"mcpServers":{"mine":{"command":"changed"}}}"#
    );
    assert!(report.refused >= 1, "{report:?}");
}

#[test]
fn a_file_that_became_unreadable_between_plan_and_apply_is_not_written() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("drift-chmod");
    let plan = rig.plan();
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.mcp(), "{}").unwrap();
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let skipped = skip_as_root(&rig.mcp());
    let report = apply(&plan, true, true).unwrap();
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o600)).unwrap();
    if !skipped {
        assert_eq!(std::fs::read_to_string(rig.mcp()).unwrap(), "{}");
        assert!(report.refused >= 1);
    }
}
