//! Closing findings of the V4b re-check: what happens when the disk changes between the plan and the write, a
//! symlinked manifest, the same-folder test, a repeated `--vscode` and the empty-path case of `blocked`.
use super::super::vscode_common::{check_workspace, parse};
use super::super::vscode_uninstall::run_uninstall_with;
use super::run_init_with;
use crate::targets::vscode_install::blocked;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

struct Rig {
    root: PathBuf,
    home: PathBuf,
    ws: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-v4c-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        let root = root.canonicalize().unwrap();
        Rig {
            home: root.join("home"),
            ws: root.join("ws"),
            root,
        }
    }

    fn args(&self, extra: &[&str]) -> Vec<String> {
        let mut args = vec!["--vscode".to_string(), "--workspace".to_string()];
        args.push(self.ws.display().to_string());
        args.extend(extra.iter().map(|s| s.to_string()));
        args
    }

    fn init(&self, extra: &[&str], hook: &dyn Fn()) -> i32 {
        let exe = std::env::current_exe().unwrap();
        run_init_with(&self.args(extra), &self.ws, Some(&self.home), &exe, hook)
    }

    fn uninstall(&self, extra: &[&str], hook: &dyn Fn()) -> i32 {
        let exe = std::env::current_exe().unwrap();
        run_uninstall_with(&self.args(extra), &self.ws, Some(&self.home), &exe, hook)
    }

    fn mcp(&self) -> PathBuf {
        self.home.join(".copilot/mcp-config.json")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn an_item_that_changes_between_the_plan_and_the_write_makes_init_exit_1() {
    let rig = Rig::new("drift");
    let agent = rig.ws.join(".github/agents/build.agent.md");
    let drift = || {
        std::fs::create_dir_all(agent.parent().unwrap()).unwrap();
        std::fs::write(&agent, "written by someone else").unwrap();
    };
    assert_eq!(rig.init(&["--yes"], &drift), 1);
    assert_eq!(
        std::fs::read_to_string(&agent).unwrap(),
        "written by someone else",
        "the changed file is not overwritten"
    );
}

#[test]
fn a_copilot_symlink_created_after_the_plan_is_refused_at_write_time() {
    let rig = Rig::new("swap");
    let elsewhere = rig.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let swap = || symlink(&elsewhere, rig.home.join(".copilot")).unwrap();
    assert_eq!(rig.init(&["--yes"], &swap), 1);
    assert!(!elsewhere.join("mcp-config.json").exists());
}

#[test]
fn a_copilot_symlink_created_after_the_plan_is_not_tightened_through() {
    let rig = Rig::new("swap-tighten");
    assert_eq!(rig.init(&["--yes"], &|| {}), 0);
    std::fs::set_permissions(rig.mcp(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let copy = rig.root.join("copy");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(rig.mcp(), copy.join("mcp-config.json")).unwrap();
    std::fs::set_permissions(
        copy.join("mcp-config.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let swap = || {
        std::fs::remove_dir_all(rig.home.join(".copilot")).unwrap();
        symlink(&copy, rig.home.join(".copilot")).unwrap();
    };
    rig.init(&["--yes"], &swap);
    let mode = std::fs::metadata(copy.join("mcp-config.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o777,
        0o644,
        "the file behind the symlink was chmodded"
    );
}

#[test]
fn a_symlinked_manifest_stops_uninstall_before_anything_is_removed() {
    let rig = Rig::new("manifest-link");
    assert_eq!(rig.init(&["--yes"], &|| {}), 0);
    let manifest = rig.ws.join(".github/.a2a-manifest.json");
    let real = rig.root.join("real-manifest.json");
    std::fs::rename(&manifest, &real).unwrap();
    symlink(&real, &manifest).unwrap();
    let files = |dir: &Path| std::fs::read_dir(dir).unwrap().count();
    let (agents, mcp) = (
        files(&rig.ws.join(".github/agents")),
        std::fs::read(rig.mcp()).unwrap(),
    );
    for extra in [&[][..], &["--yes"][..]] {
        assert_eq!(rig.uninstall(extra, &|| {}), 1, "{extra:?}");
        assert_eq!(files(&rig.ws.join(".github/agents")), agents);
        assert_eq!(std::fs::read(rig.mcp()).unwrap(), mcp);
    }
}

#[test]
fn an_mcp_file_that_changes_before_the_uninstall_rewrites_it_is_left_alone() {
    let rig = Rig::new("mcp-drift");
    assert_eq!(rig.init(&["--yes"], &|| {}), 0);
    let late = || {
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(rig.mcp()).unwrap()).unwrap();
        v["mcpServers"]["late"] = serde_json::json!({ "command": "x" });
        std::fs::write(rig.mcp(), v.to_string()).unwrap();
    };
    assert_eq!(rig.uninstall(&["--yes"], &late), 1);
    let text = std::fs::read_to_string(rig.mcp()).unwrap();
    assert!(text.contains("late") && text.contains("a2a"), "{text}");
}

#[test]
fn the_folder_itself_is_not_a_writable_target() {
    let root = Path::new("/a/root");
    assert!(blocked(root, root, true).is_some());
    assert!(blocked(root, root, false).is_some());
}

#[test]
fn a_repeated_vscode_flag_is_a_usage_error() {
    let args: Vec<String> = ["--vscode", "--vscode"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert!(parse(&args, Path::new("/w"), &[]).is_err());
    let rig = Rig::new("twice");
    let both = rig.args(&["--vscode"]);
    let exe = std::env::current_exe().unwrap();
    assert_eq!(
        run_init_with(&both, &rig.ws, Some(&rig.home), &exe, &|| {}),
        2
    );
    assert_eq!(
        run_uninstall_with(&both, &rig.ws, Some(&rig.home), &exe, &|| {}),
        2
    );
}

#[test]
fn the_home_folder_is_found_by_device_and_inode_not_by_spelling() {
    let rig = Rig::new("home");
    let alias = rig.root.join("alias");
    symlink(&rig.home, &alias).unwrap();
    assert!(
        check_workspace(&rig.home, &alias).is_err(),
        "a symlinked spelling of the home"
    );
    let shouting = PathBuf::from(rig.home.display().to_string().to_uppercase());
    if shouting.exists() && shouting != rig.home {
        assert!(
            check_workspace(&rig.home, &shouting).is_err(),
            "differently-cased spelling"
        );
    } else {
        println!(
            "case-sensitive filesystem: the differently-cased spelling does not exist, skipped"
        );
    }
    assert!(check_workspace(&rig.ws, &rig.home).is_ok());
}
