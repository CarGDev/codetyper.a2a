//! Compile-time guard for `include_dir!("plugins")`: that macro embeds every file under `plugins/`, including
//! installed `node_modules`. `init` skips those files when it writes, but the binary still carries them, so
//! release builds warn while any exist. Remove the directories and rebuild to clear the warning.
use std::path::{Path, PathBuf};

const PLUGINS_DIR: &str = "plugins";
const NODE_MODULES_DIR: &str = "node_modules";
const RELEASE_PROFILE: &str = "release";

fn main() {
    // A directory entry makes cargo compare the whole tree's timestamps, so creating or removing a
    // `node_modules` under `plugins/` reruns this script and the warning is reprinted or cleared.
    println!("cargo:rerun-if-changed={PLUGINS_DIR}");
    if std::env::var("PROFILE").as_deref() != Ok(RELEASE_PROFILE) {
        return;
    }
    let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") else {
        return;
    };
    for dir in installed_dependency_dirs(&Path::new(&manifest_dir).join(PLUGINS_DIR)) {
        println!(
            "cargo:warning=embedded dependency directory {} (remove it to shrink the binary)",
            dir.display()
        );
    }
}

/// `<plugins>/<plugin>/node_modules` directories that exist on disk.
fn installed_dependency_dirs(plugins_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path().join(NODE_MODULES_DIR))
        .filter(|modules| modules.is_dir())
        .collect()
}
