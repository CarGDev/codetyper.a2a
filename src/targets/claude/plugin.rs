//! The pane mod: marketplace folder, `claude plugin ...` steps and the embedded files.
use super::*;
/// Marketplace name and plugin name the pane is registered under (`claude plugin install a2a-pane@codetypera2a`).
pub(super) const MARKETPLACE: &str = "codetypera2a";
pub(super) const MOD_NAME: &str = "a2a-pane";

/// A local marketplace folder inside the Claude config dir that holds the pane mod; Claude Code reads a
/// plugin whose marketplace is a folder from that folder itself (`claude plugin marketplace add <dir>`).
pub fn marketplace_dir(dirs: &Dirs) -> PathBuf {
    dirs.root.join("a2a-marketplace")
}

/// The install arguments with the binary path the mod calls (`userConfig.exe`); also what `init` prints
/// when it could not run the step itself.
pub fn install_command(exe: &Path) -> String {
    format!(
        "{MOD_NAME}@{MARKETPLACE} --scope user --config exe='{}'",
        exe.display()
    )
}

/// What a `claude` child printed and whether it exited 0.
pub struct Ran {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

/// Runs `claude <args>`; injected so tests never start the real binary.
pub type Runner<'a> = &'a dyn Fn(&[String]) -> Result<Ran, String>;

/// The real runner: `CLAUDE_BIN` (default `claude`), with `CLAUDE_CONFIG_DIR` pointed at the dir `init`
/// writes to unless that is the default `~/.claude` (which Claude Code finds on its own).
pub fn real_runner(dirs: &Dirs) -> impl Fn(&[String]) -> Result<Ran, String> {
    let bin = std::env::var("CLAUDE_BIN")
        .ok()
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "claude".into());
    let scoped = dirs.mcp_file.parent() == Some(dirs.root.as_path());
    let root = dirs.root.clone();
    move |args| {
        let mut cmd = std::process::Command::new(&bin);
        cmd.args(args).stdin(std::process::Stdio::null());
        if scoped {
            cmd.env("CLAUDE_CONFIG_DIR", &root);
        }
        let out = cmd.output().map_err(|e| format!("cannot run {bin}: {e}"))?;
        Ok(Ran {
            ok: out.status.success(),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

pub(super) fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

pub(super) fn call(run: Runner, args: &[&str]) -> Result<String, String> {
    let ran = run(&strings(args))?;
    if ran.ok {
        return Ok(ran.out);
    }
    let why = [&ran.err, &ran.out]
        .into_iter()
        .flat_map(|t| t.lines())
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no output");
    Err(format!("`claude {}` failed: {why}", args.join(" ")))
}

pub(super) fn json_of(run: Runner, args: &[&str]) -> Result<Value, String> {
    let out = call(run, args)?;
    serde_json::from_str(out.trim())
        .map_err(|e| format!("`claude {}` printed no JSON ({e})", args.join(" ")))
}

/// The version `plugin.json` declares, in the file on disk or in the embedded copy.
pub(super) fn plugin_version(text: &str) -> Option<String> {
    serde_json::from_str::<Value>(text).ok()?["version"]
        .as_str()
        .map(String::from)
}

pub(super) const PLUGIN_JSON: &str = ".claude-plugin/plugin.json";

pub(super) fn installed_version(dirs: &Dirs) -> Option<String> {
    plugin_version(
        &std::fs::read_to_string(marketplace_dir(dirs).join(MOD_NAME).join(PLUGIN_JSON)).ok()?,
    )
}

pub(super) fn embedded_version() -> Option<String> {
    plugin_version(CLAUDE_MOD.get_file(PLUGIN_JSON)?.contents_utf8()?)
}

pub(super) fn setup_steps(dirs: &Dirs, exe: &Path, run: Runner) -> Result<Vec<String>, String> {
    let market = marketplace_dir(dirs).display().to_string();
    let id = format!("{MOD_NAME}@{MARKETPLACE}");
    let mut lines = Vec::new();
    let markets = json_of(run, &["plugin", "marketplace", "list", "--json"])?;
    if !markets
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| m["name"] == MARKETPLACE)
    {
        call(run, &["plugin", "marketplace", "add", &market])?;
        lines.push(format!("pane: marketplace {MARKETPLACE} added ({market})"));
    }
    let plugins = json_of(run, &["plugin", "list", "--json"])?;
    let current = plugins
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == id.as_str());
    let want = installed_version(dirs);
    let installed = current.and_then(|p| p["version"].as_str().map(String::from));
    let Some(have) = installed else {
        let config = format!("exe={}", exe.display());
        call(
            run,
            &[
                "plugin", "install", &id, "--scope", "user", "--config", &config,
            ],
        )?;
        lines.push(format!(
            "pane: {id} installed and enabled (restart Claude Code to see it)"
        ));
        return Ok(lines);
    };
    if want.is_none_or(|w| w == have) {
        lines.push(format!("pane: {id} already installed ({have})"));
        return Ok(lines);
    }
    call(run, &["plugin", "marketplace", "update", MARKETPLACE])?;
    call(run, &["plugin", "update", &id, "--scope", "user"])?;
    lines.push(format!(
        "pane: {id} updated from {have} (restart Claude Code to apply)"
    ));
    Ok(lines)
}

/// Add the marketplace and install the pane through `claude plugin ...`, each step only when it is not
/// already done. A failure is a line for the user with the manual commands, never an error: the rest of
/// `init` stands without it.
pub fn setup_plugin(dirs: &Dirs, exe: &Path, run: Runner) -> Vec<String> {
    setup_steps(dirs, exe, run).unwrap_or_else(|why| {
        vec![format!("pane NOT enabled: {why}; run `claude plugin marketplace add {}` then `claude plugin install {}`", marketplace_dir(dirs).display(), install_command(exe))]
    })
}

pub(super) fn marketplace_json() -> String {
    let doc = json!({
        "name": MARKETPLACE,
        "owner": { "name": "codetypera2a" },
        "plugins": [{ "name": MOD_NAME, "source": format!("./{MOD_NAME}") }],
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n"
}

/// Write the embedded pane mod (tests excluded) and its marketplace file under `a2a-marketplace/`,
/// by the same rules as `install_markdown`.
pub fn install_pane(dirs: &Dirs, manifest: &mut Manifest, force: bool) -> Result<Synced, String> {
    let base = PathBuf::from("a2a-marketplace");
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    collect(&CLAUDE_MOD, &base.join(MOD_NAME), &mut files);
    files.push((
        base.join(".claude-plugin/marketplace.json"),
        marketplace_json().into_bytes(),
    ));
    let items = files
        .into_iter()
        .map(|(rel, bytes)| (rel.display().to_string(), bytes))
        .collect();
    sync_all(&dirs.root, items, manifest, force)
}

pub(super) fn collect(dir: &include_dir::Dir, to: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let is_test = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains(".test."))
    };
    out.extend(dir.files().filter(|f| !is_test(f.path())).map(|f| {
        (
            to.join(f.path().file_name().unwrap_or_default()),
            f.contents().to_vec(),
        )
    }));
    for sub in dir.dirs() {
        collect(
            sub,
            &to.join(sub.path().file_name().unwrap_or_default()),
            out,
        );
    }
}
