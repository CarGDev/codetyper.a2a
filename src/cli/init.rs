//! `init`: shell alias, the `oc` link and the opencode / Claude Code install flows.
use super::plugin_deps::{CommandRunner, SystemRunner, setup_agent_capabilities};
use super::plugin_embed::retain_embeddable;
use super::*;
pub(super) const ALIAS_BEGIN: &str = "# >>> a2a (codetypera2a) >>>";

/// Append `alias opencode='oc'` to a shell rc file, between markers. `Ok(false)` = already there.
pub(super) fn append_alias(rc: &Path) -> Result<bool, String> {
    let text = std::fs::read_to_string(rc).unwrap_or_default();
    if text.contains(ALIAS_BEGIN) {
        return Ok(false);
    }
    let block = format!(
        "\n{ALIAS_BEGIN}\n# typing `opencode` runs `oc`: opencode here + the A2A dispatcher and live status\nalias opencode='oc'\n# <<< a2a (codetypera2a) <<<\n"
    );
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(rc)
        .map_err(|e| format!("cannot open {}: {e}", rc.display()))?;
    std::io::Write::write_all(&mut f, block.as_bytes()).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The rc file of the user's login shell (zsh or bash).
pub(super) fn shell_rc() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set")?;
    let shell = std::env::var("SHELL").unwrap_or_default();
    if shell.ends_with("zsh") {
        let dir = std::env::var_os("ZDOTDIR")
            .map(PathBuf::from)
            .unwrap_or(home);
        Ok(dir.join(".zshrc"))
    } else if shell.ends_with("bash") {
        Ok(home.join(".bashrc"))
    } else {
        Err(format!(
            "unsupported shell {shell:?}; add this yourself: alias opencode='oc'"
        ))
    }
}

/// Put an `oc` symlink next to the binary so `oc` works from the shell.
pub(super) fn link_oc(exe: &Path) -> String {
    let Some(dir) = exe.parent() else {
        return "oc link skipped".into();
    };
    let link = dir.join("oc");
    if link.exists() || link.symlink_metadata().is_ok() {
        return format!("oc already present at {}", link.display());
    }
    match std::os::unix::fs::symlink(exe, &link) {
        Ok(()) => format!("oc -> {} linked at {}", exe.display(), link.display()),
        Err(e) => format!(
            "could not link oc ({e}); run: ln -s {} <dir-on-PATH>/oc",
            exe.display()
        ),
    }
}

/// `init`: set up the chosen targets (the screen, the flags, or what is detected). The exit code is the worst one.
/// `--vscode` stands alone: it needs a workspace and is a dry run unless `--yes`, which the other targets are not, so
/// it cannot be mixed with `--opencode`, `--claude` or `--all` (exit 2, nothing is written).
pub fn init(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--identity") {
        return crate::identity::init_identity(args);
    }
    if args
        .iter()
        .any(|a| a == "--policy-migrate" || a == "--policy-rollback")
    {
        return super::policy::run(args);
    }
    if args.iter().any(|a| a == "--diff") {
        return super::diff::run(args);
    }
    if !args.iter().any(|a| a == "--vscode") {
        return init_targets(args);
    }
    let mixed = ["--opencode", "--claude", "--all"]
        .iter()
        .any(|f| args.iter().any(|a| a == f));
    if mixed {
        eprintln!("init: run init --vscode on its own; it is a dry run unless --yes");
        return 2;
    }
    super::vscode::init_vscode(args)
}

fn init_targets(args: &[String]) -> i32 {
    use crate::targets::{self, Id, Plan, picker};
    use std::io::IsTerminal;
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let probe = targets::Probe::system();
    let ids = match targets::plan(
        &targets::Flags::from_args(args, tty),
        &targets::detected(&probe),
    ) {
        Plan::Run(ids) => ids,
        Plan::Ask => match picker::pick(&probe) {
            Ok(Some(ids)) => ids,
            Ok(None) => {
                println!("init: cancelled, nothing installed");
                return 0;
            }
            Err(e) => {
                eprintln!("init: {e}");
                return 1;
            }
        },
    };
    if ids.is_empty() {
        println!("init: nothing selected, nothing installed");
        return 0;
    }
    type Setup = fn(&[String]) -> i32;
    let runs: [(Id, Setup); 2] = [(Id::Opencode, init_opencode), (Id::Claude, init_claude)];
    runs.iter()
        .filter(|(id, _)| ids.contains(id))
        .map(|(_, run)| run(args))
        .max()
        .unwrap_or(0)
}

/// The Claude Code half of `init`: converted agents and commands, plus the MCP servers.
pub(super) fn init_claude(args: &[String]) -> i32 {
    use crate::targets::claude;
    let dirs = match claude::dirs_from(args) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("init: claude: {e}");
            return 2;
        }
    };
    let opts = claude::Opts {
        force: args.iter().any(|a| a == "--force"),
        md_only: args.iter().any(|a| a == "--md-only"),
        default_agent: !args.iter().any(|a| a == "--no-default-agent"),
    };
    match claude::run(&dirs, &stable_exe(), &opts, &claude::real_runner(&dirs)) {
        Ok(lines) => lines.iter().for_each(|l| println!("init: claude: {l}")),
        Err(e) => {
            eprintln!("init: claude: {e}");
            return 1;
        }
    }
    let custom_dir =
        args.iter().any(|a| a == "--claude-dir") && std::env::var_os("CLAUDE_CONFIG_DIR").is_none();
    if custom_dir {
        println!(
            "init: claude: Claude Code only reads {} when you start it with CLAUDE_CONFIG_DIR={}",
            dirs.root.display(),
            dirs.root.display()
        );
    }
    let start = if opts.default_agent {
        "Claude Code starts on the orchestrator (`claude --agent <name>` picks another)"
    } else {
        "talk to an agent with `claude --agent orchestrator`"
    };
    println!(
        "init: claude: restart Claude Code; {start}; commands: /plan-new, /plan-continue, /plan-status, /a2a-answer, /a2a-continue, /a2a-cancel"
    );
    println!(
        "init: claude: the dispatcher does not wake Claude Code sessions yet, so agents that wait for another agent's result need opencode for now"
    );
    0
}

pub(super) fn init_opencode(args: &[String]) -> i32 {
    init_opencode_with(args, &SystemRunner)
}

/// `init` with the package-manager runner injected (tests pass a fake).
pub(super) fn init_opencode_with(args: &[String], runner: &dyn CommandRunner) -> i32 {
    let md_only = args.iter().any(|a| a == "--md-only");
    let force = md_only || args.iter().any(|a| a == "--force");
    let root = match config_dir(args) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("init: {e}");
            return 2;
        }
    };
    let exe = stable_exe();
    // The opencode plugin reads this to find the binary (it may not be on opencode's PATH).
    let path_file = root.join("a2a").join("codetypera2a.path");
    if let Err(e) = std::fs::create_dir_all(root.join("a2a")).and_then(|_| {
        (!md_only)
            .then(|| std::fs::write(&path_file, exe.display().to_string()))
            .unwrap_or(Ok(()))
    }) {
        eprintln!("init: cannot write {}: {e}", path_file.display());
    }
    let mut items: Vec<(PathBuf, &[u8])> = AGENTS
        .files()
        .filter_map(|f| {
            Some((
                root.join("agents").join(f.path().file_name()?),
                f.contents(),
            ))
        })
        .collect();
    items.extend(COMMANDS.files().filter_map(|f| {
        Some((
            root.join("commands").join(f.path().file_name()?),
            f.contents(),
        ))
    }));
    let mut plugin_files = Vec::new();
    embedded_files(&PLUGINS, &mut plugin_files);
    plugin_files.retain(|(rel, _)| !rel.starts_with(CLAUDE_MOD_DIR));
    retain_embeddable(&mut plugin_files);
    items.extend(
        plugin_files
            .into_iter()
            .map(|(rel, bytes)| (root.join("plugins").join(rel), bytes)),
    );
    items.push((
        root.join("a2a").join("model-policy.json"),
        POLICY.as_bytes(),
    ));
    items.push((root.join("a2a").join("PROTOCOL.md"), PROTOCOL.as_bytes()));
    if md_only {
        let docs = [root.join("agents"), root.join("commands")];
        items.retain(|(t, _)| {
            t.extension().is_some_and(|e| e == "md")
                && (docs.iter().any(|d| t.starts_with(d)) || t.ends_with("PROTOCOL.md"))
        });
    }
    let (mut written, mut skipped) = (0, 0);
    for (target, contents) in items {
        // Managed plugin files must refresh on every init so an older installed TUI cannot keep
        // reading the pre-canonical tabs path. User-authored agents/commands remain opt-in force.
        let managed_plugin = target.starts_with(root.join("plugins").join("a2a"));
        match install(&target, contents, force || managed_plugin) {
            Ok(true) => written += 1,
            Ok(false) => skipped += 1,
            Err(e) => {
                eprintln!("init: {e}");
                return 1;
            }
        }
    }
    println!(
        "init: {written} file(s) installed, {skipped} skipped (exist; use --force) -> {}",
        root.display()
    );
    // an existing policy is kept, never migrated here: say which command applies what the release has and it lacks
    let policy = root.join("a2a").join("model-policy.json");
    if let crate::policy_migrate::PolicyState::PreRelease(plan)
    | crate::policy_migrate::PolicyState::MissingRestrictions(plan) =
        crate::policy_migrate::read_state(&policy)
    {
        println!(
            "init: model-policy.json lacks entries of this release and was kept: review with `codetypera2a init --policy-migrate`, apply with `codetypera2a {}`",
            plan.hint()
        );
    }
    let explicit_force = args.iter().any(|a| a == "--force");
    for line in crate::targets::guarded::sync_skills_without_manifest(&root, explicit_force) {
        println!("init: {line}");
    }
    if md_only {
        // the files carry the template models again: put back the ones saved in opencode.jsonc
        let kept = crate::models::load_config(&root).map_or(0, |(cfg, _)| {
            crate::models::sync_agent_files(&root, &crate::models::current_models(&cfg))
        });
        println!(
            "init: --md-only: only markdown refreshed; {kept} agent file(s) set back to the models saved in opencode.jsonc"
        );
        return 0;
    }
    if args.iter().any(|a| a == "--tools") {
        run_tool_setups();
    }
    match register_mcp(&root, &exe, force) {
        Ok(msg) => println!("init: {msg}"),
        Err(e) => {
            eprintln!("init: {e}");
            return 1;
        }
    }
    match setup_agent_capabilities(&root, runner) {
        Ok(lines) => lines.iter().for_each(|line| println!("init: {line}")),
        Err(e) => {
            eprintln!("init: {e}");
            return 1;
        }
    }
    crate::ollama::setup(&root, args)
        .iter()
        .for_each(|l| println!("init: {l}"));
    if !args.iter().any(|a| a == "--no-link") {
        println!("init: {}", link_oc(&exe));
    }
    // --force put the template models back into the agent files: reapply the ones chosen before
    if let Ok((cfg, _)) = crate::models::load_config(&root) {
        let n = crate::models::sync_agent_files(&root, &crate::models::current_models(&cfg));
        if n > 0 {
            println!("init: {n} agent file(s) set to the models saved in opencode.jsonc");
        }
    }
    if !args.iter().any(|a| a == "--no-models") {
        match crate::opencode::models() {
            Ok(available) => crate::models::repaired_files(
                &root,
                &available,
                "init",
                &crate::models::deep_effective(),
            )
            .iter()
            .for_each(|line| println!("{line}")),
            Err(_) => {
                if let Some(note) = crate::models::availability_note(&root) {
                    println!("init: note: {note}");
                }
            }
        }
        // choose each agent's model from what opencode has (a terminal screen; skipped without a terminal)
        if let Err(e) = crate::models::configure(&root, false, false, true) {
            eprintln!("init: models: {e}");
        }
    }
    for step in tool_next_steps() {
        println!("init: next: {step}");
    }
    if args.iter().any(|a| a == "--shell") {
        match shell_rc().and_then(|rc| append_alias(&rc).map(|new| (rc, new))) {
            Ok((rc, true)) => println!(
                "init: alias opencode='oc' added to {} (open a new terminal or: source {})",
                rc.display(),
                rc.display()
            ),
            Ok((rc, false)) => println!("init: alias already present in {}", rc.display()),
            Err(e) => eprintln!("init: {e}"),
        }
    } else {
        println!(
            "init: tip: run `codetypera2a init --shell` so typing `opencode` runs `oc` (optional: the opencode plugin already starts the dispatcher and, in tmux, the status tab)"
        );
    }
    println!(
        "init: restart opencode (or run `opencode reload`); it opens on the orchestrator and the a2a MCP server starts the dispatcher by itself. `oc` is optional."
    );
    0
}
