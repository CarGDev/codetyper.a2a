//! What `init --vscode` and `uninstall --vscode` share: strict argument parsing, the workspace sanity check and how
//! paths are shown.
use crate::targets::vscode_install::McpTarget;
use std::path::{Path, PathBuf};

pub(super) const USAGE: &str = "usage: codetypera2a init --vscode [--workspace <dir>] [--mcp-user | --mcp-workspace] [--force] [--yes]\n       codetypera2a uninstall --vscode [--workspace <dir>] [--yes]";

pub(super) struct Opts {
    pub workspace: PathBuf,
    pub mcp: McpTarget,
    pub force: bool,
    pub yes: bool,
}

/// Parse the arguments. `own` are the extra flags of the calling command; anything else that starts with `-` is a
/// usage error, so a typo can never let a different command run. `--workspace` may be given once.
pub(super) fn parse(args: &[String], cwd: &Path, own: &[&str]) -> Result<Opts, String> {
    let mut opts = Opts {
        workspace: cwd.to_path_buf(),
        mcp: McpTarget::User,
        force: false,
        yes: false,
    };
    let (mut user, mut workspace, mut dir_given, mut vscode_given) = (false, false, false, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--workspace" => {
                if dir_given {
                    return Err("--workspace may be given only once".to_string());
                }
                dir_given = true;
                opts.workspace = cwd.join(it.next().ok_or("--workspace needs a folder")?);
            }
            "--vscode" => {
                if vscode_given {
                    return Err("--vscode may be given only once".to_string());
                }
                vscode_given = true;
            }
            "--yes" => opts.yes = true,
            "--force" if own.contains(&"--force") => opts.force = true,
            "--mcp-user" if own.contains(&"--mcp-user") => user = true,
            "--mcp-workspace" if own.contains(&"--mcp-workspace") => workspace = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if user && workspace {
        return Err("--mcp-user and --mcp-workspace exclude each other".to_string());
    }
    if workspace {
        opts.mcp = McpTarget::Workspace;
    }
    Ok(opts)
}

/// A workspace is a project folder: never the filesystem root and never the home folder itself, even when the home
/// folder happens to be a git repository. `workspace` is already canonical.
pub(super) fn check_workspace(workspace: &Path, home: &Path) -> Result<(), String> {
    if workspace.parent().is_none() {
        return Err("the workspace is the filesystem root; pick a project folder".to_string());
    }
    if same_folder(home, workspace) || home == workspace {
        return Err("the workspace is your home folder; pick a project folder".to_string());
    }
    Ok(())
}

/// Whether two paths are the same folder. Comparing (device, inode) survives a differently-cased spelling on a
/// case-insensitive filesystem and symlinked spellings; where either cannot be read the paths themselves are compared.
fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => a == b,
    }
}

/// `./rel` inside the workspace, `~/rel` inside the home, the full path otherwise.
pub(super) fn display(path: &Path, ws: &Path, home: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(ws) {
        return format!("./{}", rel.display());
    }
    let canonical = home.canonicalize().ok();
    for base in [Some(home.to_path_buf()), canonical].into_iter().flatten() {
        if let Ok(rel) = path.strip_prefix(&base) {
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}

pub(super) fn exe_ok(exe: &Path) -> Result<(), String> {
    if exe.is_absolute() && exe.is_file() {
        Ok(())
    } else {
        Err(format!(
            "the running binary path {} is not an absolute path to a file",
            exe.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_relative_or_missing_binary_is_refused() {
        assert!(exe_ok(Path::new("codetypera2a")).is_err());
        assert!(exe_ok(Path::new("/definitely/not/here/codetypera2a")).is_err());
        assert!(exe_ok(&std::env::current_exe().unwrap()).is_ok());
    }

    #[test]
    fn options_are_parsed_strictly() {
        let own = ["--force", "--mcp-user", "--mcp-workspace"];
        let cwd = Path::new("/w");
        for bad in [
            &["--vscode", "--bogus"][..],
            &["--vscode", "--workspace"],
            &["--vscode", "--mcp-user", "--mcp-workspace"],
            &["--vscode", "--shell"],
            &["--vscode", "--claude"],
            &["--vscode", "--workspace", "a", "--workspace", "b"],
        ] {
            assert!(parse(&a(bad), cwd, &own).is_err(), "{bad:?}");
        }
        let ok = parse(
            &a(&["--vscode", "--workspace", "x", "--mcp-workspace", "--yes"]),
            cwd,
            &own,
        )
        .unwrap();
        assert_eq!(
            (ok.workspace, ok.mcp, ok.yes, ok.force),
            (PathBuf::from("/w/x"), McpTarget::Workspace, true, false)
        );
        assert!(
            parse(&a(&["--vscode", "--force"]), cwd, &[]).is_err(),
            "uninstall takes no --force"
        );
    }

    #[test]
    fn the_root_and_the_home_folder_are_not_workspaces() {
        let home = std::env::temp_dir().canonicalize().unwrap();
        assert!(check_workspace(Path::new("/"), &home).is_err());
        assert!(check_workspace(&home, &home).is_err());
        assert!(check_workspace(&home.join("project"), &home).is_ok());
    }

    #[test]
    fn paths_are_shown_relative_to_the_workspace_or_as_tilde() {
        let (ws, home) = (Path::new("/w"), Path::new("/h"));
        assert_eq!(display(Path::new("/w/.github/a"), ws, home), "./.github/a");
        assert_eq!(
            display(Path::new("/h/.copilot/m.json"), ws, home),
            "~/.copilot/m.json"
        );
        assert_eq!(display(Path::new("/x/y"), ws, home), "/x/y");
    }
}
