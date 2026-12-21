use super::*;
use std::cell::RefCell;

const MANIFEST: &str = r#"{"dependencies":{"@opencode/plugin":"2.4.5","@opentui/core":"0.9.17","@opentui/solid":"0.9.17","solid-js":"1.9.20"}}"#;
const ALL_PACKAGES: &[&str] = &[
    "@opencode/plugin",
    "@opentui/core",
    "@opentui/solid",
    "solid-js",
];
const CORE_ONLY: &[&str] = &["@opentui/core"];

/// Simulates a package manager: every run creates the `packages` it lists under `dir/node_modules`, each with
/// its manifest (a failing run may leave a partial tree, as an interrupted install does), then succeeds or fails.
struct ScriptedRunner {
    script: Vec<(&'static str, bool, &'static [&'static str])>,
    calls: RefCell<Vec<(PathBuf, InstallStep)>>,
}

impl ScriptedRunner {
    fn new(script: Vec<(&'static str, bool, &'static [&'static str])>) -> Self {
        Self {
            script,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl CommandRunner for ScriptedRunner {
    fn run(&self, dir: &Path, step: InstallStep) -> Result<(), String> {
        self.calls.borrow_mut().push((dir.to_path_buf(), step));
        let Some(entry) = self.script.iter().find(|entry| entry.0 == step.program) else {
            return Err(format!("{} is not installed", step.program));
        };
        for package in entry.2 {
            write_package(dir, package)?;
        }
        if entry.1 {
            return Ok(());
        }
        Err(format!("{} failed", step.program))
    }
}

fn write_package(plugin_dir: &Path, package: &str) -> Result<(), String> {
    let package_dir = plugin_dir.join(NODE_MODULES_DIR).join(package);
    std::fs::create_dir_all(&package_dir).map_err(|e| e.to_string())?;
    std::fs::write(
        package_dir.join(MANIFEST_FILE),
        serde_json::json!({ "name": package }).to_string(),
    )
    .map_err(|e| e.to_string())
}

/// An empty directory standing in for the plugin dir, with the real manifest in it.
fn temp_plugin_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-plugin-deps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), MANIFEST).unwrap();
    dir
}

#[test]
fn parses_every_dependency_of_the_manifest() {
    assert_eq!(
        parse_runtime_packages(MANIFEST).unwrap(),
        [
            "@opencode/plugin",
            "@opentui/core",
            "@opentui/solid",
            "solid-js"
        ]
    );
}

#[test]
fn a_manifest_without_dependencies_is_an_error() {
    assert!(parse_runtime_packages(r#"{"name":"x"}"#).is_err());
    assert!(parse_runtime_packages("not json").is_err());
}

#[test]
fn dependency_names_that_could_leave_node_modules_are_refused() {
    for unsafe_name in ["../evil", "a/b/c", "", "./x", "@scope", "a\\b", "@/x"] {
        let mut dependencies = serde_json::Map::new();
        dependencies.insert(unsafe_name.to_string(), serde_json::json!("1"));
        let manifest = serde_json::json!({ "dependencies": dependencies }).to_string();
        assert!(parse_runtime_packages(&manifest).is_err(), "{unsafe_name}");
    }
}

#[test]
fn a_scoped_and_a_plain_name_are_accepted() {
    let manifest = r#"{"dependencies":{"@scope/pkg":"1","plain":"1"}}"#;
    assert_eq!(
        parse_runtime_packages(manifest).unwrap(),
        ["@scope/pkg", "plain"]
    );
}

#[test]
fn a_missing_opencode_plugin_package_is_caught() {
    let dir = temp_plugin_dir("missing-opencode-plugin");
    for package in ["@opentui/core", "@opentui/solid", "solid-js"] {
        write_package(&dir, package).unwrap();
    }
    assert!(!are_deps_installed(&dir));
    assert_eq!(missing_packages(&dir).unwrap(), ["@opencode/plugin"]);
    write_package(&dir, "@opencode/plugin").unwrap();
    assert!(are_deps_installed(&dir));
}

#[test]
fn a_dependency_added_to_the_manifest_is_required_at_once() {
    let dir = temp_plugin_dir("new-dependency");
    for package in ALL_PACKAGES {
        write_package(&dir, package).unwrap();
    }
    std::fs::write(
        dir.join(MANIFEST_FILE),
        r#"{"dependencies":{"@opencode/plugin":"2","@opentui/core":"1","@opentui/solid":"1","solid-js":"1","left-pad":"1"}}"#,
    )
    .unwrap();
    assert_eq!(missing_packages(&dir).unwrap(), ["left-pad"]);
}

#[test]
fn a_package_directory_without_its_manifest_is_not_installed() {
    let dir = temp_plugin_dir("half-written");
    for package in ALL_PACKAGES {
        write_package(&dir, package).unwrap();
    }
    std::fs::remove_file(
        dir.join(NODE_MODULES_DIR)
            .join("@opentui/solid")
            .join(MANIFEST_FILE),
    )
    .unwrap();
    assert_eq!(missing_packages(&dir).unwrap(), ["@opentui/solid"]);
    assert!(!are_deps_installed(&dir));
}

#[test]
fn present_dependencies_run_nothing() {
    let dir = temp_plugin_dir("present");
    let runner = ScriptedRunner::new(vec![("npm", true, ALL_PACKAGES)]);
    runner.run(&dir, install_plan()[0]).unwrap();
    runner.calls.borrow_mut().clear();
    let outcome = install_plugin_deps(&dir, &runner, &are_deps_installed);
    assert_eq!(outcome, InstallOutcome::Present);
    assert!(runner.calls.borrow().is_empty());
}

#[test]
fn npm_ci_runs_in_the_plugin_dir() {
    let dir = temp_plugin_dir("npm");
    let runner = ScriptedRunner::new(vec![("npm", true, ALL_PACKAGES)]);
    let outcome = install_plugin_deps(&dir, &runner, &are_deps_installed);
    assert_eq!(outcome, InstallOutcome::Installed("npm"));
    let calls = runner.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, dir);
    assert_eq!(calls[0].1.program, "npm");
    assert_eq!(calls[0].1.args, ["ci", "--omit=dev"]);
}

#[test]
fn bun_is_the_fallback_when_npm_fails() {
    let dir = temp_plugin_dir("bun-fallback");
    let runner = ScriptedRunner::new(vec![("npm", false, &[]), ("bun", true, ALL_PACKAGES)]);
    let outcome = install_plugin_deps(&dir, &runner, &are_deps_installed);
    assert_eq!(outcome, InstallOutcome::Installed("bun"));
    assert_eq!(runner.calls.borrow().len(), 2);
}

#[test]
fn both_failing_reports_the_manual_command() {
    let dir = Path::new("/cfg/plugins/x");
    let runner = ScriptedRunner::new(vec![]);
    let outcome = install_plugin_deps(dir, &runner, &|_| false);
    assert_eq!(
        outcome,
        InstallOutcome::Failed {
            manual: "cd '/cfg/plugins/x' && npm ci --omit=dev".to_string()
        }
    );
}

#[test]
fn npm_exiting_cleanly_with_missing_packages_falls_through_to_bun() {
    let dir = temp_plugin_dir("partial-npm");
    let runner = ScriptedRunner::new(vec![("npm", true, CORE_ONLY), ("bun", true, ALL_PACKAGES)]);
    let outcome = install_plugin_deps(&dir, &runner, &are_deps_installed);
    assert_eq!(outcome, InstallOutcome::Installed("bun"));
    assert_eq!(runner.calls.borrow().len(), 2);
}

#[test]
fn every_step_leaving_packages_missing_is_a_failure() {
    let dir = temp_plugin_dir("never-complete");
    let runner = ScriptedRunner::new(vec![("npm", true, CORE_ONLY), ("bun", false, CORE_ONLY)]);
    let outcome = install_plugin_deps(&dir, &runner, &are_deps_installed);
    assert!(matches!(outcome, InstallOutcome::Failed { .. }));
    assert_eq!(
        missing_packages(&dir).unwrap(),
        ["@opencode/plugin", "@opentui/solid", "solid-js"]
    );
}

#[test]
fn partial_install_then_retry_registers_nothing_until_all_packages_are_present() {
    let root = std::env::temp_dir().join(format!("a2a-plugin-deps-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let plugin_dir = root.join("plugins").join(PLUGIN_DIR);
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join(MANIFEST_FILE), MANIFEST).unwrap();

    let broken = ScriptedRunner::new(vec![("npm", true, CORE_ONLY), ("bun", false, CORE_ONLY)]);
    let first = setup_agent_capabilities(&root, &broken).unwrap();
    assert!(first[0].contains("not registered"));
    assert!(!root.join("opencode.jsonc").exists());

    let repaired = ScriptedRunner::new(vec![("npm", true, ALL_PACKAGES)]);
    let second = setup_agent_capabilities(&root, &repaired).unwrap();
    assert!(second[1].starts_with("plugin registered"));
    let written = std::fs::read_to_string(root.join("opencode.jsonc")).unwrap();
    assert!(written.contains(PLUGIN_DIR));
}

#[test]
fn missing_packages_names_each_absent_required_package() {
    let dir = temp_plugin_dir("missing");
    assert_eq!(
        missing_packages(&dir).unwrap(),
        [
            "@opencode/plugin",
            "@opentui/core",
            "@opentui/solid",
            "solid-js"
        ]
    );
    let runner = ScriptedRunner::new(vec![("npm", true, CORE_ONLY)]);
    runner.run(&dir, install_plan()[0]).unwrap();
    assert_eq!(
        missing_packages(&dir).unwrap(),
        ["@opencode/plugin", "@opentui/solid", "solid-js"]
    );
}

#[test]
fn manual_command_quotes_paths_with_spaces_and_quotes() {
    assert_eq!(
        manual_command(Path::new("/a b/it's")),
        "cd '/a b/it'\\''s' && npm ci --omit=dev"
    );
}

#[test]
fn install_plan_uses_fixed_programs_and_arguments() {
    let plan = install_plan();
    assert_eq!(plan[0].program, "npm");
    assert_eq!(plan[1].program, "bun");
    assert!(plan.iter().all(|step| !step.program.contains(' ')));
}
