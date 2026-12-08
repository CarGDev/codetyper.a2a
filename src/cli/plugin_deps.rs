//! Installs the runtime dependencies of the agent-capabilities opencode plugin next to its written files.
//! The package manager is a fixed program with fixed arguments and no shell; the directory is the only input.
use super::plugin_register::register_plugin;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Plugin directory under `<config>/plugins/`.
pub(crate) const PLUGIN_DIR: &str = "agent-capabilities";
const MANIFEST_FILE: &str = "package.json";
const NODE_MODULES_DIR: &str = "node_modules";

/// One package-manager attempt: a fixed program and its fixed arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InstallStep {
    pub(crate) program: &'static str,
    pub(crate) args: &'static [&'static str],
}

/// Result of the dependency step. `Installed` names the package manager that succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallOutcome {
    Present,
    Installed(&'static str),
    Failed { manual: String },
}

/// Runs one package-manager step in `dir`. Injected so tests never start a real package manager.
pub(crate) trait CommandRunner {
    fn run(&self, dir: &Path, step: InstallStep) -> Result<(), String>;
}

/// Runs the step with `std::process::Command`: no shell, inherited stdio so progress is visible.
pub(crate) struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, dir: &Path, step: InstallStep) -> Result<(), String> {
        let status = std::process::Command::new(step.program)
            .args(step.args)
            .current_dir(dir)
            .status()
            .map_err(|e| format!("cannot run {}: {e}", step.program))?;
        if status.success() {
            return Ok(());
        }
        Err(format!("{} exited with {status}", step.program))
    }
}

/// Lock-file install first; the bun fallback runs only when npm fails or leaves the packages missing.
pub(crate) fn install_plan() -> [InstallStep; 2] {
    [
        InstallStep {
            program: "npm",
            args: &["ci", "--omit=dev"],
        },
        InstallStep {
            program: "bun",
            args: &["install", "--frozen-lockfile", "--production"],
        },
    ]
}

/// The command a user can run by hand when every install step failed.
pub(crate) fn manual_command(dir: &Path) -> String {
    format!(
        "cd {} && npm ci --omit=dev",
        shell_quote(&dir.display().to_string())
    )
}

/// Single-quotes `value` for a POSIX shell so a path with spaces or metacharacters stays one argument.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Every `dependencies` entry of a plugin manifest: the packages the plugin imports at runtime. Reading them from
/// `package.json` keeps the install check in step with the manifest, so a new dependency cannot be forgotten.
pub(crate) fn parse_runtime_packages(manifest: &str) -> Result<Vec<String>, String> {
    let value: Value =
        serde_json::from_str(manifest).map_err(|e| format!("invalid {MANIFEST_FILE}: {e}"))?;
    let dependencies = value
        .get("dependencies")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{MANIFEST_FILE} has no dependencies object"))?;
    let names: Vec<String> = dependencies.keys().cloned().collect();
    if let Some(unsafe_name) = names.iter().find(|name| !is_safe_package_name(name)) {
        return Err(format!(
            "unsafe dependency name in {MANIFEST_FILE}: {unsafe_name:?}"
        ));
    }
    Ok(names)
}

/// A package name that stays inside `node_modules` when joined to it: `name` or `@scope/name`, no `.`/`..`.
fn is_safe_package_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    let shape_is_valid = match parts.as_slice() {
        [single] => !single.starts_with('@'),
        [scope, _] => scope.starts_with('@') && scope.len() > 1,
        _ => false,
    };
    shape_is_valid && parts.iter().all(|part| is_plain_segment(part))
}

fn is_plain_segment(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && !part.contains('\\')
}

/// The runtime packages listed by the manifest in `plugin_dir`.
pub(crate) fn runtime_packages(plugin_dir: &Path) -> Result<Vec<String>, String> {
    let manifest = std::fs::read_to_string(plugin_dir.join(MANIFEST_FILE))
        .map_err(|e| format!("cannot read {MANIFEST_FILE}: {e}"))?;
    parse_runtime_packages(&manifest)
}

/// A package counts as installed only with its own manifest file, so a directory left half-written by an
/// interrupted install does not pass.
fn package_installed(plugin_dir: &Path, package: &str) -> bool {
    plugin_dir
        .join(NODE_MODULES_DIR)
        .join(package)
        .join(MANIFEST_FILE)
        .is_file()
}

/// Runtime packages of `plugin_dir` that are not fully on disk.
pub(crate) fn missing_packages(plugin_dir: &Path) -> Result<Vec<String>, String> {
    Ok(runtime_packages(plugin_dir)?
        .into_iter()
        .filter(|package| !package_installed(plugin_dir, package))
        .collect())
}

/// True when the manifest is readable and every runtime package is fully on disk.
pub(crate) fn are_deps_installed(plugin_dir: &Path) -> bool {
    matches!(missing_packages(plugin_dir), Ok(missing) if missing.is_empty())
}

/// Installs the dependencies in `dir` unless `is_installed` already reports them. A package-manager step
/// counts as successful only when it exits cleanly and `is_installed` then confirms every package.
pub(crate) fn install_plugin_deps(
    dir: &Path,
    runner: &dyn CommandRunner,
    is_installed: &dyn Fn(&Path) -> bool,
) -> InstallOutcome {
    if is_installed(dir) {
        return InstallOutcome::Present;
    }
    for step in install_plan() {
        if step_succeeded(dir, step, runner, is_installed) {
            return InstallOutcome::Installed(step.program);
        }
    }
    InstallOutcome::Failed {
        manual: manual_command(dir),
    }
}

fn step_succeeded(
    dir: &Path,
    step: InstallStep,
    runner: &dyn CommandRunner,
    is_installed: &dyn Fn(&Path) -> bool,
) -> bool {
    runner.run(dir, step).is_ok() && is_installed(dir)
}

/// The plugin directory under `root`, made absolute so opencode can load it from any working directory.
pub(crate) fn plugin_dir_in(root: &Path) -> PathBuf {
    let dir = root.join("plugins").join(PLUGIN_DIR);
    std::path::absolute(&dir).unwrap_or(dir)
}

/// Installs the dependencies, then registers the plugin only when all of them are present (a plugin whose
/// imports are missing would fail to load). Returns the status lines; `Err` is a hard write failure of the config.
pub(crate) fn setup_agent_capabilities(
    root: &Path,
    runner: &dyn CommandRunner,
) -> Result<Vec<String>, String> {
    let plugin_dir = plugin_dir_in(root);
    let outcome = install_plugin_deps(&plugin_dir, runner, &are_deps_installed);
    let install_line = match &outcome {
        InstallOutcome::Present => "agent-capabilities: dependencies already installed".to_string(),
        InstallOutcome::Installed(program) => {
            format!("agent-capabilities: dependencies installed with {program}")
        }
        InstallOutcome::Failed { manual } => {
            return Ok(vec![format!(
                "agent-capabilities: dependencies not installed, plugin not registered. \
                 Run `{manual}` and then `codetypera2a init` again"
            )]);
        }
    };
    let registered = register_plugin(root, &plugin_dir)?;
    Ok(vec![install_line, registered])
}

#[cfg(test)]
mod tests {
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
        let dir =
            std::env::temp_dir().join(format!("a2a-plugin-deps-{name}-{}", std::process::id()));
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
        let runner =
            ScriptedRunner::new(vec![("npm", true, CORE_ONLY), ("bun", true, ALL_PACKAGES)]);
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
        let root =
            std::env::temp_dir().join(format!("a2a-plugin-deps-retry-{}", std::process::id()));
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
}
