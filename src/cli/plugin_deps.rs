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
#[path = "../../tests/unit/cli/plugin_deps_tests.rs"]
mod tests;
