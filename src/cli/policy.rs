//! `init --policy-migrate` and `init --policy-rollback`: bring an installed `model-policy.json` up to date with this
//! release, or put the previous one back. Both are a dry run unless `--yes`. The policy is a security control, so the
//! migration adds only keys the guard does not read; model entries and restrictions the release has and the file lacks
//! are listed, and added only with `--accept-new-models` / `--accept-new-restrictions`. A write first backs up the
//! current file (`model-policy.json.bak-<UTC>`, never over an older backup), replaces it atomically with its own mode,
//! keeps at most 20 backups, and nothing is read or written through a symlink.
use super::policy_backups::{BACKUP_MARK, list, prune};
const TOO_MANY_SHORT: &str = "too many files in the policy folder";
use crate::policy_migrate::{Accept, Plan, PolicyState, RELEASE, classify_text, merge};
use crate::targets::atomic::{backup, write_atomic};
use crate::targets::mcp_merge::parse_strict;
use crate::targets::vscode_install::blocked;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: codetypera2a init --policy-migrate [--accept-new-models] [--accept-new-restrictions] | --policy-rollback [--dir <path>] [--yes]";
const FILE: &str = "model-policy.json";
const DEFAULT_MODE: u32 = 0o644;
const ROLLBACK_AGAIN: &str = "run `init --policy-rollback --yes` again to undo";

enum Which {
    Migrate,
    Rollback,
}

struct Opts {
    which: Which,
    dir: Option<PathBuf>,
    yes: bool,
    accept: Accept,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let (mut migrate, mut rollback, mut yes, mut dir) = (false, false, false, None);
    let mut accept = Accept::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--policy-migrate" => migrate = true,
            "--policy-rollback" => rollback = true,
            "--yes" => yes = true,
            "--accept-new-models" => accept.models = true,
            "--accept-new-restrictions" => accept.restrictions = true,
            "--dir" => dir = Some(PathBuf::from(it.next().ok_or("--dir needs a path")?)),
            other => {
                return Err(format!(
                    "unknown option {other} (it cannot be combined with other init options)"
                ));
            }
        }
    }
    let which = match (migrate, rollback) {
        (true, false) => Which::Migrate,
        (false, true) if !accept.models && !accept.restrictions => Which::Rollback,
        (false, true) => return Err("--accept-new-* belongs to --policy-migrate".to_string()),
        _ => return Err("give exactly one of --policy-migrate and --policy-rollback".to_string()),
    };
    Ok(Opts {
        which,
        dir,
        yes,
        accept,
    })
}

/// `<dir>/a2a/model-policy.json` (where `init` installs it) with `--dir`, else the file the hub reads.
fn policy_path(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(dir) => dir.join("a2a").join(FILE),
        None => crate::paths::policy_path(),
    }
}

/// The folder every symlink check starts from: the policy's folder and the one above it are both checked.
fn check_root(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or(path);
    parent.parent().unwrap_or(parent).to_path_buf()
}

fn shown(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

/// A path made comparable even when the file is missing: the real path of the file, else of its folder (or the
/// current folder) joined with the file name, else the absolute spelling.
fn resolved(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = path.canonicalize() {
        return Some(real);
    }
    let name = path.file_name()?;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match folder.canonicalize() {
        Ok(real) => Some(real.join(name)),
        Err(_) => std::path::absolute(path).ok(),
    }
}

/// Which file this works on, and whether it is the one the hub reads.
fn announce(path: &Path) {
    let hub = crate::paths::policy_path();
    let same = resolved(path)
        .zip(resolved(&hub))
        .is_some_and(|(a, b)| a == b);
    println!("init: policy: file {}", shown(path));
    if same {
        println!("init: policy: this is the policy the hub reads");
    } else {
        println!(
            "init: policy: WARNING: the hub reads {}, not this file",
            shown(&hub)
        );
    }
}

pub fn run(args: &[String]) -> i32 {
    let rest: Vec<String> = args.iter().filter(|a| *a != "init").cloned().collect();
    let opts = match parse(&rest) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("init: policy: {e}\n{USAGE}");
            return 2;
        }
    };
    let path = policy_path(opts.dir.as_deref());
    announce(&path);
    if let Some(why) = blocked(&check_root(&path), &path, true) {
        eprintln!("init: policy: refused ({why})");
        return 1;
    }
    match opts.which {
        Which::Migrate => migrate(&path, opts.yes, opts.accept),
        Which::Rollback => rollback(&path, opts.yes),
    }
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mode = std::fs::metadata(path).map_or(DEFAULT_MODE, |m| m.permissions().mode() & 0o777);
    write_atomic(path, bytes, mode, &|from, to| std::fs::rename(from, to))
}

fn list_line(label: &str, list: &[String]) {
    if !list.is_empty() {
        println!("init: policy: {label}: {}", list.join(", "));
    }
}

/// One category the user must opt into: listed, and said to be added (or not) with the flag that does it.
fn opt_in(label: &str, list: &[String], on: bool, yes: bool, flag: &str) {
    if list.is_empty() {
        return;
    }
    let state = match (on, yes) {
        (true, true) => "adding".to_string(),
        (true, false) => format!("would be added with --yes, {flag} given"),
        (false, _) => format!("not added: {} need {flag}", list.len()),
    };
    println!("init: policy: {label} ({state}): {}", list.join(", "));
}

fn report(plan: &Plan, accept: Accept, yes: bool) {
    list_line(
        "added automatically (keys the guard does not read)",
        &plan.auto_added,
    );
    opt_in(
        "new in this release, not in your policy",
        &plan.new_models,
        accept.models,
        yes,
        "--accept-new-models",
    );
    opt_in(
        "restrictions of this release your policy lacks",
        &plan.restrictions,
        accept.restrictions,
        yes,
        "--accept-new-restrictions",
    );
    if !plan.restrictions.is_empty() {
        println!(
            "init: policy: these are release defaults; you may keep your own choice (the doctor warning then stays)"
        );
    }
    list_line(
        "your values that differ from the release (kept)",
        &plan.conflicts,
    );
}

fn migrate(path: &Path, yes: bool, accept: Accept) -> i32 {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("init: policy: no model-policy.json here; plain `init` installs one");
            return 0;
        }
        Err(_) => {
            eprintln!("init: policy: refused (the file cannot be read); nothing was written");
            return 1;
        }
    };
    if matches!(classify_text(&text, RELEASE), PolicyState::Invalid) {
        eprintln!(
            "init: policy: refused (not valid JSON, or it repeats a key); nothing was written"
        );
        return 1;
    }
    let Ok((merged, plan)) = merge(&text, RELEASE, accept) else {
        return 1;
    };
    if plan == Plan::default() {
        println!("init: policy: up to date; nothing was written");
        return 0;
    }
    report(&plan, accept, yes);
    if plan.auto_added.is_empty() && plan.new_models.is_empty() && plan.restrictions.is_empty() {
        println!(
            "init: policy: up to date (only your own differences remain); nothing was written"
        );
        return 0;
    }
    if merged == text {
        let mut needs = Vec::new();
        if !accept.models && !plan.new_models.is_empty() {
            needs.push(format!(
                "{} model entries need --accept-new-models",
                plan.new_models.len()
            ));
        }
        if !accept.restrictions && !plan.restrictions.is_empty() {
            needs.push(format!(
                "{} restrictions need --accept-new-restrictions",
                plan.restrictions.len()
            ));
        }
        let needs = if needs.is_empty() {
            String::new()
        } else {
            format!(", {}", needs.join(", "))
        };
        println!("init: policy: nothing to add automatically{needs}; nothing was written");
        return 0;
    }
    if !yes {
        println!(
            "init: policy: dry run, nothing was written (add --yes to apply; a backup is made first)"
        );
        return 0;
    }
    match backup(path).and_then(|bak| replace(path, merged.as_bytes()).map(|()| bak)) {
        Ok(bak) => {
            if let Some(why) = prune(path, &bak) {
                println!("init: policy: {why}");
            }
            let name = bak
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            println!(
                "init: policy: wrote the changes; backup {name} (`init --policy-rollback --yes` restores it)"
            );
            0
        }
        Err(e) => {
            eprintln!("init: policy: {e}");
            1
        }
    }
}

fn rollback(path: &Path, yes: bool) -> i32 {
    let found = list(path);
    if found.truncated {
        eprintln!("init: policy: {TOO_MANY_SHORT}; nothing was written");
        return 1;
    }
    let (backups, ignored) = (found.backups, found.ignored);
    if found.unusual > 0 {
        println!(
            "init: policy: {} unusual entries ignored (symlinks or folders named like backups)",
            found.unusual
        );
    }
    if ignored > 0 {
        println!(
            "init: policy: ignored {ignored} file(s) named like backups that are not {BACKUP_MARK}<stamp>[-N]"
        );
    }
    let Some(newest) = backups.last() else {
        eprintln!("init: policy: no backup ({BACKUP_MARK}*) to restore; nothing was written");
        return 1;
    };
    let name = newest
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !yes {
        println!("init: policy: would restore {name}; the current file is backed up first");
        println!("init: policy: dry run, nothing was written (add --yes to apply)");
        return 0;
    }
    let Ok(bytes) = std::fs::read(&newest.path) else {
        eprintln!("init: policy: refused (the backup cannot be read); nothing was written");
        return 1;
    };
    let before = if path.exists() {
        backup(path).map(Some)
    } else {
        Ok(None)
    };
    let done = before.and_then(|made| replace(path, &bytes).map(|()| made));
    match done {
        Ok(made) => {
            let valid = std::str::from_utf8(&bytes).is_ok_and(|t| parse_strict(t).is_ok());
            if !valid {
                println!(
                    "init: policy: WARNING: the restored backup is not valid JSON (the hub will not load it); it was restored byte for byte"
                );
            }
            println!("init: policy: rolled back to {name}; {ROLLBACK_AGAIN}");
            if let Some(why) = prune(path, made.as_deref().unwrap_or(&newest.path)) {
                println!("init: policy: {why}");
            }
            0
        }
        Err(e) => {
            eprintln!("init: policy: {e}");
            1
        }
    }
}
