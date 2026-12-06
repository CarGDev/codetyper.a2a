//! `uninstall --vscode`: removes only what `init --vscode` wrote and left unchanged. A dry run unless `--yes`. Every write
//! and every delete first checks that no symlink is on the way (`vscode_install::blocked`, which also fails closed for a
//! path outside its root); a refusal is reported and the other items go on. A damaged manifest stops everything.
use super::vscode_common::{USAGE, check_workspace, display, parse};
use crate::targets::atomic::write_atomic;
use crate::targets::claude::{MANIFEST, Manifest};
use crate::targets::mcp_merge;
use crate::targets::vscode_install::{blocked, removable};
use serde_json::Value;
use std::path::{Path, PathBuf};

const DAMAGED: &str = "uninstall: vscode: manifest is damaged: kept, nothing removed (fix or delete it yourself, or run init --vscode --force)";

pub fn uninstall_vscode(args: &[String]) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    run_uninstall(args, &cwd, home.as_deref(), &super::stable_exe())
}

pub(super) fn run_uninstall(args: &[String], cwd: &Path, home: Option<&Path>, exe: &Path) -> i32 {
    run_uninstall_with(args, cwd, home, exe, &|| {})
}

/// What `mcp_merge` writes for our entry, as a value to compare with.
fn our_entry(exe: &Path) -> Option<Value> {
    let text = mcp_merge::merge(None, exe.to_str()?).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()?
        .pointer("/mcpServers/a2a")
        .cloned()
}

enum EntryState {
    Absent,
    Ours(Value),
    Different(&'static str),
}

/// Is the `a2a` entry of the MCP file exactly what this binary would write? The file is parsed the strict way of
/// `mcp_merge` (no comments, no repeated key), so a file the install would refuse is never rewritten here either.
fn entry_state(path: &Path, exe: &Path) -> EntryState {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return EntryState::Absent,
        Err(_) => return EntryState::Different("cannot be read as text"),
    };
    let Ok(root) = mcp_merge::parse_strict(&text) else {
        return EntryState::Different("not valid JSON, or it repeats a key");
    };
    match root.pointer("/mcpServers/a2a") {
        None => EntryState::Absent,
        Some(entry) if Some(entry) == our_entry(exe).as_ref() => EntryState::Ours(root),
        Some(_) => EntryState::Different(
            "not exactly what this binary writes; an older release or another exe path is kept",
        ),
    }
}

fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0o600)
}

/// What the uninstall did, for the summary and the exit code.
#[derive(Default)]
struct Tally {
    gone: usize,
    kept: usize,
    refused: usize,
    failed: bool,
}

/// `before_mcp_write` runs after an MCP file was read and before it is rewritten (a test changes the file there).
pub(super) fn run_uninstall_with(
    args: &[String],
    cwd: &Path,
    home: Option<&Path>,
    exe: &Path,
    before_mcp_write: &dyn Fn(),
) -> i32 {
    let opts = match parse(args, cwd, &[]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("uninstall: vscode: {e}\n{USAGE}");
            return 2;
        }
    };
    let (Some(home), Ok(ws)) = (home, opts.workspace.canonicalize()) else {
        eprintln!("uninstall: vscode: the workspace is not an existing folder, or HOME is not set");
        return 1;
    };
    if let Err(e) = check_workspace(&ws, home) {
        eprintln!("uninstall: vscode: {e}");
        return 1;
    }
    let github = ws.join(".github");
    // before anything is read or deleted: a symlinked manifest (or .github) would be read through, and the files it
    // lists deleted, before the save could be refused
    let manifest_path = github.join(MANIFEST);
    if let Some(why) = blocked(&ws, &manifest_path, true) {
        eprintln!(
            "uninstall: vscode: refused {} ({why}); nothing was removed",
            display(&manifest_path, &ws, home)
        );
        return 1;
    }
    let mut manifest = Manifest::load(&github);
    if manifest.is_corrupt() {
        eprintln!("{DAMAGED}");
        return 1;
    }
    let show = |p: &Path| display(p, &ws, home);
    let verb = if opts.yes { "removed" } else { "would remove" };
    let mut tally = Tally::default();
    remove_agents(&ws, &github, &mut manifest, opts.yes, &show, &mut tally);
    if opts.yes {
        finish_manifest(&ws, &github, &manifest, &show, &mut tally);
    }
    let ctx = EntryCtx {
        exe,
        yes: opts.yes,
        verb,
        show: &show,
        before_write: before_mcp_write,
    };
    for (file, root) in [
        (home.join(".copilot/mcp-config.json"), home),
        (ws.join(".mcp.json"), ws.as_path()),
    ] {
        remove_entry(&file, root, &ctx, &mut tally);
    }
    if !opts.yes {
        println!("uninstall: vscode: dry run, nothing is removed (add --yes to apply)");
    }
    println!(
        "uninstall: vscode: {} {}, {} kept, {} refused",
        tally.gone,
        if opts.yes { "removed" } else { "to remove" },
        tally.kept,
        tally.refused
    );
    i32::from(tally.refused > 0 || tally.failed)
}

fn remove_agents(
    ws: &Path,
    github: &Path,
    manifest: &mut Manifest,
    yes: bool,
    show: &dyn Fn(&Path) -> String,
    tally: &mut Tally,
) {
    let removable_files = removable(ws);
    let recorded: Vec<String> = manifest.paths().map(String::from).collect();
    for rel in recorded {
        let path = github.join(&rel);
        if let Some(why) = blocked(ws, &path, true) {
            println!("uninstall: vscode: refused {} ({why})", show(&path));
            tally.refused += 1;
        } else if removable_files.contains(&path) {
            if yes {
                if let Err(e) = std::fs::remove_file(&path) {
                    eprintln!("uninstall: vscode: cannot remove {}: {e}", show(&path));
                    tally.failed = true;
                    continue;
                }
                manifest.forget(&rel);
            }
            println!(
                "uninstall: vscode: {} {}",
                if yes { "removed" } else { "would remove" },
                show(&path)
            );
            tally.gone += 1;
        } else if path.exists() {
            println!(
                "uninstall: vscode: kept {} (edited, or not what init wrote)",
                show(&path)
            );
            tally.kept += 1;
        } else if yes {
            manifest.forget(&rel);
        }
    }
}

/// Save or delete the manifest and drop the folders we created if they are empty; a failure is reported, not hidden.
fn finish_manifest(
    ws: &Path,
    github: &Path,
    manifest: &Manifest,
    show: &dyn Fn(&Path) -> String,
    tally: &mut Tally,
) {
    let path = github.join(MANIFEST);
    if let Some(why) = blocked(ws, &path, true) {
        println!("uninstall: vscode: refused {} ({why})", show(&path));
        tally.refused += 1;
        return;
    }
    let result = if manifest.is_empty() {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    } else {
        manifest.save(github)
    };
    if let Err(e) = result {
        eprintln!("uninstall: vscode: cannot update the manifest: {e}");
        tally.failed = true;
    }
    // only empty folders go: remove_dir refuses a folder that still holds anything
    for dir in [github.join("agents"), github.to_path_buf()] {
        if blocked(ws, &dir, false).is_none() {
            let _ = std::fs::remove_dir(&dir);
        }
    }
}

/// What `remove_entry` needs besides the file: kept together so the argument list stays short.
struct EntryCtx<'a> {
    exe: &'a Path,
    yes: bool,
    verb: &'a str,
    show: &'a dyn Fn(&Path) -> String,
    before_write: &'a dyn Fn(),
}

fn remove_entry(file: &Path, root: &Path, ctx: &EntryCtx, tally: &mut Tally) {
    let (exe, yes, verb, show) = (ctx.exe, ctx.yes, ctx.verb, ctx.show);
    if let Some(why) = blocked(root, file, true) {
        println!(
            "uninstall: vscode: refused the a2a entry in {} ({why})",
            show(file)
        );
        tally.refused += 1;
        return;
    }
    match entry_state(file, exe) {
        EntryState::Absent => {}
        EntryState::Different(why) => {
            println!(
                "uninstall: vscode: kept the a2a entry in {} ({why})",
                show(file)
            );
            tally.kept += 1;
        }
        EntryState::Ours(mut config) => {
            if yes {
                (ctx.before_write)();
                // the file may have changed since it was read: write only over exactly what was checked
                let unchanged = blocked(root, file, true).is_none()
                    && matches!(entry_state(file, exe), EntryState::Ours(now) if now == config);
                if !unchanged {
                    println!(
                        "uninstall: vscode: refused the a2a entry in {} (the file changed while it was being checked)",
                        show(file)
                    );
                    tally.refused += 1;
                    return;
                }
                if let Some(servers) = config.get_mut("mcpServers").and_then(Value::as_object_mut) {
                    servers.remove("a2a");
                }
                let text = serde_json::to_string_pretty(&config).unwrap_or_default() + "\n";
                let written = write_atomic(file, text.as_bytes(), file_mode(file), &|from, to| {
                    std::fs::rename(from, to)
                });
                if let Err(e) = written {
                    eprintln!("uninstall: vscode: {e}");
                    tally.failed = true;
                    return;
                }
            }
            println!(
                "uninstall: vscode: {verb} the a2a entry from {}",
                show(file)
            );
            tally.gone += 1;
        }
    }
}
