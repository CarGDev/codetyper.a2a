use super::*;
use crate::targets::target::Template;
use std::collections::BTreeMap;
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
        let root = std::env::temp_dir().join(format!("a2a-vsc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ws")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        // canonical, so paths compare equal on macOS where the temp folder is behind a /var link
        let root = root.canonicalize().unwrap();
        let (ws, home) = (root.join("ws"), root.join("home"));
        Rig { root, ws, home }
    }

    fn plan(&self, which: McpTarget) -> Plan {
        plan(&self.ws, &self.home, Path::new(EXE), which, &TEMPLATES).unwrap()
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                let meta = std::fs::symlink_metadata(&p).unwrap();
                if meta.is_dir() {
                    walk(&p, out);
                } else {
                    out.insert(p.clone(), std::fs::read(&p).unwrap_or_default());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &mut out);
        out
    }

    fn agent(&self, name: &str) -> PathBuf {
        self.ws.join(format!(".github/agents/{name}.agent.md"))
    }

    fn user_mcp(&self) -> PathBuf {
        self.home.join(".copilot/mcp-config.json")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_plan_lists_agents_and_the_user_file_flagged_as_outside_the_workspace() {
    let rig = Rig::new("plan");
    let plan = rig.plan(McpTarget::User);
    assert_eq!(plan.items.len(), 3);
    assert!(plan.items.iter().all(|i| i.action == Action::Create));
    let mcp = plan.items.iter().find(|i| i.kind == Kind::Mcp).unwrap();
    assert!(mcp.outside_workspace && mcp.path == rig.user_mcp());
    assert!(
        plan.items
            .iter()
            .filter(|i| i.kind == Kind::Agent)
            .all(|i| !i.outside_workspace)
    );
    assert!(plan.notes.is_empty());
    let ws_plan = rig.plan(McpTarget::Workspace);
    let mcp = ws_plan.items.iter().find(|i| i.kind == Kind::Mcp).unwrap();
    assert!(!mcp.outside_workspace && mcp.path.ends_with(".mcp.json"));
    assert!(
        ws_plan
            .notes
            .iter()
            .any(|n| n.contains("chat.mcp.workspaceRootConfig.enabled"))
    );
}

#[test]
fn a_dry_run_writes_nothing() {
    let rig = Rig::new("dry");
    let before = rig.snapshot();
    let report = apply(&rig.plan(McpTarget::User), false, false).unwrap();
    assert_eq!(report.written, 0);
    assert_eq!(rig.snapshot(), before);
}

#[test]
fn apply_writes_agents_and_the_mcp_file_and_a_second_run_writes_nothing() {
    let rig = Rig::new("apply");
    let first = apply(&rig.plan(McpTarget::User), true, false).unwrap();
    assert_eq!(first.written, 3);
    assert!(rig.agent("build").is_file() && rig.agent("plan").is_file());
    let mcp = std::fs::read_to_string(rig.user_mcp()).unwrap();
    assert!(mcp.contains("\"a2a\"") && !mcp.contains('*'), "{mcp}");
    let after_first = rig.snapshot();
    let second_plan = rig.plan(McpTarget::User);
    assert!(
        second_plan
            .items
            .iter()
            .all(|i| i.action == Action::Unchanged)
    );
    assert_eq!(apply(&second_plan, true, false).unwrap().written, 0);
    assert_eq!(rig.snapshot(), after_first, "idempotent, manifest included");
}

#[cfg(unix)]
#[test]
fn modes_are_0644_for_agents_and_0600_for_the_user_mcp_file() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("mode");
    apply(&rig.plan(McpTarget::User), true, false).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&rig.agent("build")), 0o644);
    assert_eq!(mode(&rig.user_mcp()), 0o600);
}

#[test]
fn another_server_in_the_user_file_is_kept() {
    let rig = Rig::new("keep-server");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.user_mcp(), r#"{"mcpServers":{"mine":{"command":"x"}}}"#).unwrap();
    let plan = rig.plan(McpTarget::User);
    assert_eq!(
        plan.items
            .iter()
            .find(|i| i.kind == Kind::Mcp)
            .unwrap()
            .action,
        Action::Update
    );
    apply(&plan, true, false).unwrap();
    let text = std::fs::read_to_string(rig.user_mcp()).unwrap();
    assert!(
        text.contains("\"mine\"") && text.contains("\"a2a\""),
        "{text}"
    );
}

#[test]
fn an_invalid_mcp_file_is_refused_and_left_untouched() {
    let rig = Rig::new("invalid");
    std::fs::create_dir_all(rig.home.join(".copilot")).unwrap();
    std::fs::write(rig.user_mcp(), "{ not json").unwrap();
    let plan = rig.plan(McpTarget::User);
    assert!(matches!(
        plan.items
            .iter()
            .find(|i| i.kind == Kind::Mcp)
            .unwrap()
            .action,
        Action::Refused(_)
    ));
    let before = std::fs::read(rig.user_mcp()).unwrap();
    let report = apply(&plan, true, false).unwrap();
    assert_eq!(std::fs::read(rig.user_mcp()).unwrap(), before);
    assert_eq!(report.refused, 1);
    assert!(
        rig.agent("build").is_file(),
        "the agent files are independent of the mcp file"
    );
}

#[test]
fn an_edited_agent_file_is_kept_and_force_replaces_it_after_a_backup() {
    let rig = Rig::new("edited");
    apply(&rig.plan(McpTarget::User), true, false).unwrap();
    std::fs::write(rig.agent("build"), "my own agent").unwrap();
    let plan = rig.plan(McpTarget::User);
    let item = plan
        .items
        .iter()
        .find(|i| i.path == rig.agent("build"))
        .unwrap();
    assert!(matches!(item.action, Action::KeepEdited(_)));
    let kept = apply(&plan, true, false).unwrap();
    assert_eq!((kept.written, kept.kept), (0, 1));
    assert_eq!(
        std::fs::read_to_string(rig.agent("build")).unwrap(),
        "my own agent"
    );
    let forced = apply(&plan, true, true).unwrap();
    assert_eq!(forced.backups.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&forced.backups[0]).unwrap(),
        "my own agent"
    );
    assert!(
        forced.backups[0]
            .to_string_lossy()
            .contains(".agent.md.bak-")
    );
    assert!(
        std::fs::read_to_string(rig.agent("build"))
            .unwrap()
            .starts_with("---\nname: build")
    );
}

#[test]
fn an_older_release_we_wrote_is_updated_without_asking() {
    let rig = Rig::new("stale");
    apply(&rig.plan(McpTarget::User), true, false).unwrap();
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
    assert_eq!(apply(&plan, true, false).unwrap().backups.len(), 0);
}

#[cfg(unix)]
#[test]
fn a_symlink_at_a_target_or_on_its_path_is_refused() {
    let rig = Rig::new("symlink");
    let elsewhere = rig.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(rig.ws.join(".github/agents")).unwrap();
    std::fs::write(elsewhere.join("secret.md"), "do not touch").unwrap();
    std::os::unix::fs::symlink(elsewhere.join("secret.md"), rig.agent("build")).unwrap();
    let plan = rig.plan(McpTarget::User);
    let item = plan
        .items
        .iter()
        .find(|i| i.path == rig.agent("build"))
        .unwrap();
    assert!(
        matches!(item.action, Action::Refused(_)),
        "{:?}",
        item.action
    );
    apply(&plan, true, true).unwrap();
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("secret.md")).unwrap(),
        "do not touch"
    );

    let rig2 = Rig::new("symlink-dir");
    let target = rig2.root.join("target-dir");
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, rig2.ws.join(".github")).unwrap();
    let plan2 = rig2.plan(McpTarget::User);
    assert!(
        plan2
            .items
            .iter()
            .filter(|i| i.kind == Kind::Agent)
            .all(|i| matches!(i.action, Action::Refused(_)))
    );
    // a symlinked .github also stops the manifest from being written, so the whole apply is refused up front
    let stopped = apply(&plan2, true, true).unwrap_err();
    assert!(stopped.message.contains("symlink") && stopped.partial.written == 0);
    assert!(
        std::fs::read_dir(&target).unwrap().next().is_none(),
        "nothing written through the link"
    );

    let rig3 = Rig::new("symlink-mcp");
    std::fs::create_dir_all(rig3.root.join("real-copilot")).unwrap();
    std::os::unix::fs::symlink(rig3.root.join("real-copilot"), rig3.home.join(".copilot")).unwrap();
    let plan3 = rig3.plan(McpTarget::User);
    assert!(matches!(
        plan3
            .items
            .iter()
            .find(|i| i.kind == Kind::Mcp)
            .unwrap()
            .action,
        Action::Refused(_)
    ));
}

#[test]
fn a_workspace_that_is_not_a_directory_is_refused() {
    let rig = Rig::new("nows");
    let missing = rig.root.join("nope");
    assert!(
        plan(
            &missing,
            &rig.home,
            Path::new(EXE),
            McpTarget::User,
            &TEMPLATES
        )
        .is_err()
    );
    let file = rig.root.join("a-file");
    std::fs::write(&file, "x").unwrap();
    assert!(
        plan(
            &file,
            &rig.home,
            Path::new(EXE),
            McpTarget::User,
            &TEMPLATES
        )
        .is_err()
    );
    assert!(
        plan(
            &rig.ws,
            &rig.home,
            Path::new("relative/exe"),
            McpTarget::User,
            &TEMPLATES
        )
        .is_err()
    );
}

#[test]
fn path_traversal_in_a_template_name_is_refused() {
    let rig = Rig::new("traversal");
    let evil = [Template {
        name: "../../evil",
        raw: "---\ndescription: d\n---\nb\n",
    }];
    let plan = plan(&rig.ws, &rig.home, Path::new(EXE), McpTarget::User, &evil).unwrap();
    assert!(
        plan.items.iter().all(|i| i.kind == Kind::Mcp),
        "no agent file is planned for it"
    );
    apply(&plan, true, false).unwrap();
    assert!(!rig.root.join("evil.agent.md").exists());
}

#[test]
fn written_agent_files_are_recorded_and_only_unchanged_ones_are_removable() {
    let rig = Rig::new("manifest");
    apply(&rig.plan(McpTarget::User), true, false).unwrap();
    let manifest = crate::targets::claude::Manifest::load(&rig.ws.join(".github"));
    assert!(manifest.recorded("agents/build.agent.md").is_some());
    assert!(manifest.recorded("agents/plan.agent.md").is_some());
    let mut all = removable(&rig.ws);
    all.sort();
    assert_eq!(all, [rig.agent("build"), rig.agent("plan")]);
    std::fs::write(rig.agent("plan"), "edited").unwrap();
    assert_eq!(removable(&rig.ws), [rig.agent("build")]);
    std::fs::remove_file(rig.agent("build")).unwrap();
    assert!(removable(&rig.ws).is_empty());
}
