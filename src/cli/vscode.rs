//! `init --vscode` and `uninstall --vscode`: the command line over the VS Code write engine
//! (`targets::vscode_install`). Dry run unless `--yes`. Only counts, paths and action words are printed, never file
//! content, environment values or the MCP entry itself.
use super::vscode_common::{USAGE, check_workspace, display, exe_ok, parse};
use crate::targets::target::Template;
use crate::targets::vscode_install::{Action, Plan, apply, plan};
use std::path::{Path, PathBuf};

const WAKE_NOTE: &str = "VS Code agents are not woken: they poll the hub inbox and heartbeat their own lease. The first use may ask you to trust the a2a MCP server (what VS Code does there is unverified).";

fn templates() -> Vec<Template<'static>> {
    super::AGENTS
        .files()
        .filter_map(|f| {
            Some(Template {
                name: f.path().file_stem()?.to_str()?,
                raw: f.contents_utf8()?,
            })
        })
        .collect()
}

fn describe(action: &Action) -> String {
    match action {
        Action::Create => "create".to_string(),
        Action::Update => "update".to_string(),
        Action::Unchanged => "unchanged".to_string(),
        Action::KeepEdited(why) => format!("kept ({why})"),
        Action::Refused(why) => format!("refused ({why})"),
    }
}

fn print_plan(plan: &Plan, home: &Path) {
    for item in &plan.items {
        let outside = if item.outside_workspace {
            " (outside the workspace)"
        } else {
            ""
        };
        println!(
            "init: vscode: {} {}{outside}",
            describe(&item.action),
            display(&item.path, &plan.workspace, home)
        );
    }
}

pub fn init_vscode(args: &[String]) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    run_init(args, &cwd, home.as_deref(), &super::stable_exe())
}

fn run_init(args: &[String], cwd: &Path, home: Option<&Path>, exe: &Path) -> i32 {
    run_init_with(args, cwd, home, exe, &|| {})
}

/// `between_plan_and_apply` runs after the plan is shown and before anything is written, so a test can change the
/// disk the way a user or another program could in that gap.
pub(super) fn run_init_with(
    args: &[String],
    cwd: &Path,
    home: Option<&Path>,
    exe: &Path,
    between_plan_and_apply: &dyn Fn(),
) -> i32 {
    let own = ["--force", "--mcp-user", "--mcp-workspace"];
    let opts = match parse(args, cwd, &own) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("init: vscode: {e}\n{USAGE}");
            return 2;
        }
    };
    let Some(home) = home else {
        eprintln!("init: vscode: HOME is not set");
        return 1;
    };
    if let Err(e) = exe_ok(exe) {
        eprintln!("init: vscode: {e}");
        return 1;
    }
    let workspace = match opts.workspace.canonicalize() {
        Ok(ws) => ws,
        Err(_) => {
            eprintln!("init: vscode: the workspace is not an existing folder");
            return 1;
        }
    };
    if let Err(e) = check_workspace(&workspace, home) {
        eprintln!("init: vscode: {e}");
        return 1;
    }
    let planned = match plan(&workspace, home, exe, opts.mcp, &templates()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("init: vscode: {e}");
            return 1;
        }
    };
    if !opts.yes {
        println!("init: vscode: dry run, nothing is written (add --yes to apply)");
    }
    print_plan(&planned, home);
    let count = |f: fn(&Action) -> bool| planned.items.iter().filter(|i| f(&i.action)).count();
    let refused = count(|a| matches!(a, Action::Refused(_)));
    let unchanged = count(|a| matches!(a, Action::Unchanged));
    let kept = count(|a| matches!(a, Action::KeepEdited(_)));
    let mut code = i32::from(refused > 0);
    if opts.yes {
        between_plan_and_apply();
        match apply(&planned, true, opts.force) {
            Ok(report) => {
                println!(
                    "init: vscode: wrote {}, kept {} edited, unchanged {unchanged}, refused {}, backed up {}",
                    report.written,
                    report.kept,
                    report.refused,
                    report.backups.len()
                );
                // an item refused at apply time (it changed after the plan) is a failure just like a planned refusal
                if report.refused > 0 {
                    code = 1;
                }
            }
            Err(e) => {
                eprintln!(
                    "init: vscode: {} (wrote {} before it stopped, backed up {})",
                    e.message,
                    e.partial.written,
                    e.partial.backups.len()
                );
                code = 1;
            }
        }
    } else {
        println!(
            "init: vscode: would write {}, keep {kept} edited, unchanged {unchanged}, refused {refused}",
            planned.items.len() - kept - unchanged - refused
        );
    }
    planned
        .notes
        .iter()
        .for_each(|n| println!("init: vscode: note: {n}"));
    println!("init: vscode: note: {WAKE_NOTE}");
    code
}

#[cfg(test)]
#[path = "../../tests/unit/cli/vscode_v4c_tests.rs"]
mod v4c_tests;
