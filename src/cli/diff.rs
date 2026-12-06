//! `init --diff`: a preview of what `init` would change, built read-only from the same rules (and, for the MCP config,
//! the same merge functions) as the install, so it can never drift from it. It never writes, creates a folder, runs a
//! program or opens the hub. What the install does that this cannot predict is listed as "not previewed".
use super::diff_config::{Host, config_item, symlink_reason};
use super::diff_text::{clean, unified};
use super::{
    AGENTS, CLAUDE_MOD_DIR, COMMANDS, PLUGINS, POLICY, PROTOCOL, config_dir, embedded_files,
};
use crate::stale::{FileState, classify};
use crate::targets::claude::{self, Manifest};
use crate::targets::{self, Id, Plan};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: codetypera2a init --diff [--opencode] [--claude] [--all] [--vscode [--workspace <dir>] [--mcp-user | --mcp-workspace]] [--dir <path>] [--claude-dir <path>] [--no-default-agent] [--force]";
/// Flags with no value that `--diff` accepts (the last two only so a copied `init` command line still works).
const FLAGS: [&str; 11] = [
    "--diff",
    "--opencode",
    "--claude",
    "--all",
    "--vscode",
    "--force",
    "--no-default-agent",
    "--mcp-user",
    "--mcp-workspace",
    "--no-link",
    "--no-models",
];
const VALUE_FLAGS: [&str; 3] = ["--dir", "--claude-dir", "--workspace"];

#[derive(Clone, PartialEq)]
pub(super) enum Act {
    Create,
    Update,
    KeepEdited,
    Unchanged,
    Refuse(String),
}

pub(super) enum Body {
    Nothing,
    Lines(Vec<String>),
}

pub(super) struct Item {
    pub(super) path: PathBuf,
    pub(super) act: Act,
    pub(super) body: Body,
}

pub(super) struct Preview {
    title: String,
    items: Vec<Item>,
    not_previewed: Vec<&'static str>,
}

#[derive(Clone, Copy)]
enum Rule {
    /// opencode keeps no manifest: an existing file that differs is kept, except managed plugin files.
    Opencode { managed: bool },
    /// Claude Code: the manifest tells a stale file (replaced) from an edited one (kept).
    Claude,
}

fn size_line(old: Option<usize>, new: usize) -> Body {
    Body::Lines(vec![match old {
        Some(old) => format!("{old} -> {new} bytes"),
        None => format!("new file, {new} bytes"),
    }])
}

fn file_item(
    root: &Path,
    rel: &str,
    release: &[u8],
    manifest: &Manifest,
    rule: Rule,
    force: bool,
) -> Item {
    let path = root.join(rel);
    let item = |act, body| Item {
        path: path.clone(),
        act,
        body,
    };
    if let Some(why) = symlink_reason(&path, root) {
        return item(Act::Refuse(why), Body::Nothing);
    }
    let replace = |recorded: bool| match rule {
        Rule::Opencode { managed } => force || managed,
        Rule::Claude => force || !recorded,
    };
    match classify(root, rel, release, manifest) {
        FileState::Missing => item(Act::Create, size_line(None, release.len())),
        FileState::Unreadable => item(Act::Refuse("cannot be read".into()), Body::Nothing),
        FileState::Current => item(Act::Unchanged, Body::Nothing),
        state => {
            let act = if state == FileState::Stale || replace(manifest.recorded(rel).is_some()) {
                Act::Update
            } else {
                Act::KeepEdited
            };
            let Ok(old) = std::fs::read(&path) else {
                return item(Act::Refuse("cannot be read".into()), Body::Nothing);
            };
            let body = match (std::str::from_utf8(&old), std::str::from_utf8(release)) {
                (Ok(a), Ok(b)) if !rel.ends_with("model-policy.json") => Body::Lines(unified(a, b)),
                _ => size_line(Some(old.len()), release.len()),
            };
            item(act, body)
        }
    }
}

/// A Claude Code file made from a template: a template that does not convert is a refusal (plain `init` stops there).
pub(super) fn converted_item(
    root: &Path,
    rel: &str,
    converted: Result<String, String>,
    manifest: &Manifest,
    force: bool,
) -> Item {
    match converted {
        Ok(text) => file_item(root, rel, text.as_bytes(), manifest, Rule::Claude, force),
        Err(_) => Item {
            path: root.join(rel),
            act: Act::Refuse("the template cannot be converted for Claude Code".into()),
            body: Body::Nothing,
        },
    }
}

/// The text of an agent file with the model saved in `opencode.jsonc` applied, as `init` leaves it (`models` sync).
fn with_saved_model(raw: &[u8], saved: Option<&String>) -> Vec<u8> {
    match (saved, std::str::from_utf8(raw)) {
        (Some(model), Ok(text)) => crate::models::with_saved_model(text, model).into_bytes(),
        _ => raw.to_vec(),
    }
}

fn opencode_preview(root: &Path, exe: &Path, force: bool) -> Preview {
    let no_manifest = Manifest::default();
    let saved = crate::models::load_config(root)
        .map(|(cfg, _)| crate::models::current_models(&cfg))
        .unwrap_or_default();
    let mut items = Vec::new();
    let mut add = |rel: String, bytes: &[u8], managed: bool| {
        items.push(file_item(
            root,
            &rel,
            bytes,
            &no_manifest,
            Rule::Opencode { managed },
            force,
        ));
    };
    for f in AGENTS
        .files()
        .filter_map(|f| Some((f.path().file_name()?.to_str()?, f.contents())))
    {
        let name = f.0.trim_end_matches(".md");
        add(
            format!("agents/{}", f.0),
            &with_saved_model(f.1, saved.get(name)),
            false,
        );
    }
    for f in COMMANDS
        .files()
        .filter_map(|f| Some((f.path().file_name()?.to_str()?, f.contents())))
    {
        add(format!("commands/{}", f.0), f.1, false);
    }
    let mut plugins = Vec::new();
    embedded_files(&PLUGINS, &mut plugins);
    for (rel, bytes) in plugins
        .iter()
        .filter(|(rel, _)| !rel.starts_with(CLAUDE_MOD_DIR))
    {
        let managed = rel.starts_with("a2a");
        add(format!("plugins/{}", rel.display()), bytes, managed);
    }
    add("a2a/model-policy.json".into(), POLICY.as_bytes(), false);
    add("a2a/PROTOCOL.md".into(), PROTOCOL.as_bytes(), false);
    // init rewrites the path file on every run
    add(
        "a2a/codetypera2a.path".into(),
        exe.display().to_string().as_bytes(),
        true,
    );
    items.push(config_item(
        &root.join("opencode.jsonc"),
        Host::Opencode,
        exe,
        force,
    ));
    Preview {
        title: format!("opencode ({})", root.display()),
        items,
        not_previewed: vec![
            "skills (the rdd-review skill is synced by its own rules)",
            "agent models (the `models` screen is not run; models already saved in opencode.jsonc are applied)",
            "Ollama providers",
            "the `oc` link (init adds it next to the binary unless --no-link)",
            "the shell alias (--shell)",
            "tool setups (--tools)",
        ],
    }
}

fn claude_preview(dirs: &claude::Dirs, exe: &Path, force: bool) -> Preview {
    let manifest = Manifest::load(&dirs.root);
    let mut items = Vec::new();
    for file in AGENTS.files() {
        let Some(name) = file.path().file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        let converted = claude::current_agent_file(name)
            .ok_or_else(|| "the template does not convert".to_string());
        items.push(converted_item(
            &dirs.root,
            &format!("agents/{name}.md"),
            converted,
            &manifest,
            force,
        ));
    }
    for file in COMMANDS.files() {
        let Some(name) = file.path().file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let converted = file
            .contents_utf8()
            .ok_or_else(|| "not UTF-8".to_string())
            .and_then(crate::targets::convert::command);
        items.push(converted_item(
            &dirs.root,
            &format!("commands/{name}"),
            converted,
            &manifest,
            force,
        ));
    }
    items.push(config_item(&dirs.mcp_file, Host::Claude, exe, force));
    let mut not_previewed = vec![
        "CLAUDE.md and the rdd-review skill (guarded files)",
        "the pane mod files and the plugin registration (`claude plugin ...` is never run)",
        "settings.json keys (status line, hooks, the default agent)",
        "the install manifest",
        "a file without a manifest entry that differs is replaced after a copy to <file>.bak-a2a (legacy install): shown as update",
    ];
    if manifest.is_corrupt() {
        not_previewed.push("the manifest is damaged: edited files would be treated as legacy and replaced after a backup");
    }
    Preview {
        title: format!("Claude Code ({})", dirs.root.display()),
        items,
        not_previewed,
    }
}

fn shown(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

fn print(preview: &Preview, totals: &mut [usize; 5]) {
    println!("init --diff: {}", preview.title);
    for item in &preview.items {
        let (word, slot) = match &item.act {
            Act::Create => ("create", 0),
            Act::Update => ("update", 1),
            Act::KeepEdited => ("keep-edited", 2),
            Act::Unchanged => ("unchanged", 3),
            Act::Refuse(_) => ("refuse", 4),
        };
        totals[slot] += 1;
        let why = match &item.act {
            Act::Refuse(why) => format!(" ({why})"),
            _ => String::new(),
        };
        // a new file's size fits on its line; other bodies (diffs, key names) go below it
        match (&item.act, &item.body) {
            (Act::Create, Body::Lines(lines)) if lines.len() == 1 => {
                println!("  {word:<12}{} ({})", shown(&item.path), clean(&lines[0]));
            }
            (_, Body::Lines(lines)) => {
                println!("  {word:<12}{}{}", shown(&item.path), clean(&why));
                lines.iter().for_each(|l| println!("      {}", clean(l)));
            }
            _ => println!("  {word:<12}{}{}", shown(&item.path), clean(&why)),
        }
    }
    preview
        .not_previewed
        .iter()
        .for_each(|n| println!("  not previewed: {n}"));
}

/// Which flags are valid, checked before anything is read.
fn validate(args: &[String]) -> Result<(), String> {
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--yes" {
            return Err("init --diff never writes: drop --yes".into());
        }
        if VALUE_FLAGS.contains(&arg.as_str()) {
            it.next().ok_or_else(|| format!("{arg} needs a value"))?;
        } else if !FLAGS.contains(&arg.as_str()) {
            return Err(format!(
                "unknown option {arg} (init --diff takes no other options)"
            ));
        }
    }
    Ok(())
}

pub fn run(args: &[String]) -> i32 {
    let rest = args.to_vec();
    if let Err(why) = validate(&rest) {
        eprintln!("init --diff: {why}\n{USAGE}");
        return 2;
    }
    let has = |f: &str| rest.iter().any(|a| a == f);
    if has("--vscode") {
        if has("--opencode") || has("--claude") || has("--all") {
            eprintln!("init --diff: run --vscode on its own\n{USAGE}");
            return 2;
        }
        // `init --vscode` without --yes already is a dry run over the same plan
        let code = super::vscode::init_vscode(
            &rest
                .iter()
                .filter(|a| *a != "--diff")
                .cloned()
                .collect::<Vec<_>>(),
        );
        println!("init --diff: nothing was written");
        return code;
    }
    let flags = targets::Flags::from_args(&rest, false);
    let ids = match targets::plan(&flags, &targets::detected(&targets::Probe::system())) {
        Plan::Run(ids) => ids,
        Plan::Ask => {
            eprintln!("init --diff needs --opencode, --claude, --vscode or --all\n{USAGE}");
            return 2;
        }
    };
    let exe = super::stable_exe();
    let force = has("--force");
    let mut previews = Vec::new();
    if ids.contains(&Id::Opencode) {
        match config_dir(&rest) {
            Ok(root) => previews.push(opencode_preview(&root, &exe, force)),
            Err(e) => {
                eprintln!("init --diff: {e}");
                return 2;
            }
        }
    }
    if ids.contains(&Id::Claude) {
        match claude::dirs_from(&rest) {
            Ok(dirs) => previews.push(claude_preview(&dirs, &exe, force)),
            Err(e) => {
                eprintln!("init --diff: claude: {e}");
                return 2;
            }
        }
    }
    let mut totals = [0usize; 5];
    previews.iter().for_each(|p| print(p, &mut totals));
    println!(
        "init --diff: would create {}, update {}, keep {} edited, unchanged {}, refuse {}",
        totals[0], totals[1], totals[2], totals[3], totals[4]
    );
    println!("init --diff: nothing was written");
    i32::from(totals[4] > 0)
}
