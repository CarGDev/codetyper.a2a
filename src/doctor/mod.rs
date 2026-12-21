//! `codetypera2a doctor [--json]`: read-only health checks with PASS/WARN/FAIL. It opens the hub database read-only,
//! never creates, migrates, signals or starts anything, and prints only counts, ages and ids, never task content.
//! The file and CLI checks only read: they never write, create or follow anything onto the network, and they print
//! counts, names and fixed reasons, never file contents, environment values or tokens.
use serde::Serialize;
use std::ffi::OsString;
use std::path::PathBuf;

mod checks_files;
mod checks_hosts;
mod checks_hub;
mod checks_identity;
mod checks_usage;
mod checks_vscode;
mod render;
#[cfg(test)]
#[path = "../../tests/unit/doctor/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "../../tests/unit/doctor/tests_files.rs"]
mod tests_files;
#[cfg(test)]
#[path = "../../tests/unit/doctor/tests_identity.rs"]
mod tests_identity;
#[cfg(test)]
#[path = "../../tests/unit/doctor/tests_vscode.rs"]
mod tests_vscode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

impl Check {
    pub fn new(
        id: &'static str,
        name: &'static str,
        status: Status,
        detail: impl Into<String>,
    ) -> Check {
        Check {
            id,
            name,
            status,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub pass: usize,
    pub warn: usize,
    pub fail: usize,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub version: String,
    pub checks: Vec<Check>,
    pub summary: Summary,
}

impl Report {
    fn new(checks: Vec<Check>) -> Report {
        let mut summary = Summary::default();
        for check in &checks {
            match check.status {
                Status::Pass => summary.pass += 1,
                Status::Warn => summary.warn += 1,
                Status::Fail => summary.fail += 1,
            }
        }
        Report {
            version: env!("CARGO_PKG_VERSION").to_string(),
            checks,
            summary,
        }
    }

    /// 1 when any check FAILs; WARN alone is still healthy enough to exit 0.
    pub fn exit_code(&self) -> i32 {
        i32::from(self.checks.iter().any(|c| c.status == Status::Fail))
    }
}

/// Everything the checks read from outside the database, so tests give their own and never touch the real home.
pub struct Env {
    pub db: PathBuf,
    pub pid_file: PathBuf,
    /// The raw `DISPATCH_LEASE_SECS` value, when set.
    pub lease_var: Option<String>,
    pub max_hops: i64,
    pub host: Host,
}

/// Where the host tools keep their files, resolved once so tests point every check at a temp folder.
pub struct Host {
    pub home: PathBuf,
    /// The runtime home (`CODETYPERA2A_HOME`, else `~/.codetypera2a`): where `auth/` lives.
    pub runtime_home: PathBuf,
    pub opencode_root: PathBuf,
    pub opencode_agents: PathBuf,
    pub claude_root: PathBuf,
    pub claude_mcp_file: PathBuf,
    pub policy: PathBuf,
    /// The token meter's settings file.
    pub usage_config: PathBuf,
    /// The `PATH` value programs are looked up in.
    pub path_var: Option<OsString>,
    /// What `init` would register as the hub command.
    pub exe: PathBuf,
    pub deep: crate::models::DeepList,
    /// The VS Code workspace to check, when the user passed one.
    pub workspace: Option<PathBuf>,
}

impl Host {
    fn from_process(workspace: Option<PathBuf>) -> Host {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        let claude_env = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let claude = crate::targets::claude::resolve_dirs(None, claude_env, &home);
        Host {
            opencode_root: crate::paths::config_dir(),
            opencode_agents: crate::paths::agent_dir(),
            claude_root: claude.root,
            claude_mcp_file: claude.mcp_file,
            policy: crate::paths::policy_path(),
            usage_config: crate::paths::usage_config_path(),
            path_var: std::env::var_os("PATH"),
            exe: crate::cli::stable_exe(),
            deep: crate::models::deep_effective(),
            workspace,
            home,
            runtime_home: crate::paths::runtime_home(),
        }
    }

    /// Every location under `base`, with `PATH` holding only `base/bin`: nothing outside it is read.
    #[cfg(test)]
    pub fn isolated(base: &std::path::Path) -> Host {
        Host {
            home: base.join("home"),
            runtime_home: base.join("runtime"),
            opencode_root: base.join("opencode"),
            opencode_agents: base.join("opencode/agents"),
            claude_root: base.join("claude"),
            claude_mcp_file: base.join("home/.claude.json"),
            policy: base.join("runtime/model-policy.json"),
            usage_config: base.join("runtime/usage.json"),
            path_var: Some(base.join("bin").into_os_string()),
            exe: PathBuf::from("/opt/a2a/codetypera2a"),
            deep: crate::models::DeepList::default(),
            workspace: None,
        }
    }
}

impl Env {
    fn from_process(workspace: Option<PathBuf>) -> Env {
        Env {
            db: crate::paths::db_path(),
            pid_file: crate::paths::dispatcher_pid_path(),
            lease_var: std::env::var(crate::hub::lease_ops::LEASE_SECS_VAR).ok(),
            max_hops: crate::paths::env_u64("DISPATCH_MAX_HOPS", 40) as i64,
            host: Host::from_process(workspace),
        }
    }
}

/// The VS Code checks, for the target's `doctor` hook.
pub fn vscode_checks(env: &Env) -> Vec<Check> {
    checks_vscode::run(env)
}

/// Every check, in a stable order: the hub ones first, then files and CLIs, then the targets' own (VS Code).
/// Each check added after the hub ones is at most a WARN: a missing or older optional piece never makes the
/// health check fail, so the exit code stays 1 only for a hub that cannot work.
pub fn run_checks(env: &Env) -> Report {
    use crate::targets::target::{ClaudeTarget, OpencodeTarget, Target, VscodeTarget};
    let mut checks = checks_hub::all(env);
    checks.extend(checks_hosts::all(env));
    checks.extend(checks_files::all(env));
    let targets: [&dyn Target; 3] = [&OpencodeTarget, &ClaudeTarget, &VscodeTarget];
    checks.extend(targets.iter().flat_map(|t| t.doctor(env)));
    checks.push(checks_usage::usage_meter(env));
    checks.push(checks_identity::identity(env));
    Report::new(checks)
}

const USAGE: &str = "usage: codetypera2a doctor [--json] [--workspace <dir>]";

struct Options {
    json: bool,
    workspace: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        json: false,
        workspace: None,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => options.json = true,
            "--workspace" => match rest.next() {
                Some(dir) if !dir.starts_with("--") => options.workspace = Some(dir.into()),
                _ => return Err("--workspace needs a folder".to_string()),
            },
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(options)
}

pub fn run(args: &[String]) -> i32 {
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("doctor: {why}\n{USAGE}");
            return 2;
        }
    };
    let json = options.json;
    let report = run_checks(&Env::from_process(options.workspace));
    if json {
        println!("{}", render::json(&report));
    } else {
        print!("{}", render::text(&report));
    }
    report.exit_code()
}
