//! The footer token meter's plugin files: present, wired, embedded for `init`, and free of network and credential reads.
use std::fs;

fn read(p: &str) -> String {
    fs::read_to_string(format!("{}/{p}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn the_logic_file_exists_and_panels_use_it() {
    assert!(read("plugins/a2a/src/panels.tsx").contains("./usage-logic.ts"));
    assert!(read("plugins/a2a/src/panels.tsx").contains("\"usage\", \"--json\""));
}

#[test]
fn the_plugin_folder_is_embedded_whole_so_init_and_uninstall_see_the_new_file() {
    let cli = read("src/cli/mod.rs");
    assert!(cli.contains("include_dir!(\"$CARGO_MANIFEST_DIR/plugins\")"));
    assert!(
        !read("src/cleanup/templates.rs").contains("panel-logic"),
        "no explicit file list to extend"
    );
}

#[test]
fn the_meter_logic_makes_no_network_call_and_reads_no_credentials() {
    let src = read("plugins/a2a/src/usage-logic.ts");
    for bad in ["fetch(", "http", "auth.json", "node:fs", "child_process"] {
        assert!(!src.contains(bad), "{bad}");
    }
    assert!(!read("plugins/a2a/src/panels.tsx").contains("auth.json"));
}
