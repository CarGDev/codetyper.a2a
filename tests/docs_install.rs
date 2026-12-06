//! The install guide stays true: it names every MCP server `init` registers, only real subcommands, the real Rust
//! version, and the README points at it.
use regex::Regex;
use std::collections::BTreeSet;
use std::path::Path;

fn read(file: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file))
        .unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn rust_version() -> String {
    let cargo = read("Cargo.toml");
    Regex::new(r#"(?m)^rust-version\s*=\s*"([^"]+)""#)
        .unwrap()
        .captures(&cargo)
        .expect("Cargo.toml has a rust-version")[1]
        .to_string()
}

/// The server names `default_mcp_servers` returns, read from its source.
fn mcp_servers() -> Vec<String> {
    let source = read("src/cli/mcp.rs");
    let body = source
        .split("fn default_mcp_servers")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .expect("default_mcp_servers exists");
    Regex::new(r#"(?m)^\s+"([a-z0-9]+)",\s*$"#)
        .unwrap()
        .captures_iter(body)
        .map(|c| c[1].to_string())
        .collect()
}

/// The subcommands `main` dispatches on.
fn subcommands() -> BTreeSet<String> {
    let main = read("src/main.rs");
    let arm = Regex::new(r#"Some\(((?:"[^"]+"\s*\|?\s*)+)\)\s*=>"#).unwrap();
    let name = Regex::new(r#""([^"]+)""#).unwrap();
    arm.captures_iter(&main)
        .flat_map(|c| {
            name.captures_iter(&c[1])
                .map(|n| n[1].to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_readme_links_to_the_install_guide_and_keeps_its_install_heading() {
    let readme = read("README.md");
    assert!(readme.contains("docs/INSTALL.md"), "README lacks the link");
    assert!(readme.contains("\n## Install\n"));
}

#[test]
fn the_guide_names_every_mcp_server_init_registers() {
    let servers = mcp_servers();
    assert_eq!(servers.len(), 4, "{servers:?}");
    let guide = read("docs/INSTALL.md");
    for server in servers.iter().map(String::as_str).chain(["a2a"]) {
        assert!(guide.contains(server), "INSTALL.md lacks {server}");
    }
}

#[test]
fn every_subcommand_the_guide_mentions_exists() {
    let real = subcommands();
    assert!(real.contains("init") && real.contains("doctor"), "{real:?}");
    let guide = read("docs/INSTALL.md");
    let mention = Regex::new(r"codetypera2a ([a-z][a-z0-9-]*)").unwrap();
    let mut seen = 0;
    for c in mention.captures_iter(&guide) {
        seen += 1;
        assert!(
            real.contains(&c[1]),
            "INSTALL.md mentions `codetypera2a {}`",
            &c[1]
        );
    }
    assert!(seen >= 5, "the guide should show its commands");
}

#[test]
fn the_rust_version_matches_cargo_toml_in_the_guide_and_the_readme() {
    let want = format!("Rust {}", rust_version());
    for file in ["README.md", "docs/INSTALL.md"] {
        let text = read(file);
        assert!(text.contains(&want), "{file} lacks {want}");
        assert!(!text.contains("1.85"), "{file} still says 1.85");
    }
}

#[test]
fn the_lease_default_is_sixty_seconds_never_six_hundred() {
    for file in ["README.md", "docs/INSTALL.md"] {
        assert!(!read(file).contains("default 600"), "{file}");
    }
    assert!(read("docs/INSTALL.md").contains("DISPATCH_LEASE_SECS"));
}

#[test]
fn the_guide_has_its_twelve_sections_in_order_and_stays_short() {
    let guide = read("docs/INSTALL.md");
    let numbers: Vec<u32> = Regex::new(r"(?m)^## (\d+)\. ")
        .unwrap()
        .captures_iter(&guide)
        .map(|c| c[1].parse().unwrap())
        .collect();
    assert_eq!(numbers, (1..=12).collect::<Vec<_>>());
    assert!(
        guide.lines().count() < 500,
        "{} lines",
        guide.lines().count()
    );
}

#[test]
fn section_ten_shows_the_real_vscode_commands_and_the_readme_mentions_them() {
    let guide = read("docs/INSTALL.md");
    let section = guide
        .split("## 10. ")
        .nth(1)
        .and_then(|rest| rest.split("\n## 11.").next())
        .expect("section 10");
    for needed in [
        "codetypera2a init --vscode",
        "--yes",
        "--mcp-workspace",
        "--workspace",
        "codetypera2a uninstall --vscode",
        "chat.mcp.workspaceRootConfig.enabled",
        "not woken",
        "on its own",
        "CURRENT binary",
        "codetypera2a inbox --agent",
        "nverified",
    ] {
        assert!(section.contains(needed), "section 10 lacks {needed}");
    }
    assert!(read("README.md").contains("init --vscode"));
}
