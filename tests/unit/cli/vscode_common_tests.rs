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
