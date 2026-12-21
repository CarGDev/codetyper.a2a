//! Which embedded plugin files `init` writes. `include_dir!` embeds everything under `plugins/` at compile
//! time, so an installed `node_modules` still sits inside the binary; this filter only keeps those files out
//! of what `init` writes. `build.rs` warns in release builds while such a directory exists. `init` recreates
//! the dependencies with the package manager.
use std::path::{Component, Path, PathBuf};

const NODE_MODULES_DIR: &str = "node_modules";

/// False when any path component is `node_modules` (this also covers `node_modules/.bin`).
pub(crate) fn is_embeddable(rel: &Path) -> bool {
    !rel.components().any(is_node_modules_component)
}

fn is_node_modules_component(component: Component<'_>) -> bool {
    component.as_os_str() == NODE_MODULES_DIR
}

/// Drops every file whose relative path is not embeddable.
pub(crate) fn retain_embeddable<T>(files: &mut Vec<(PathBuf, T)>) {
    files.retain(|(rel, _)| is_embeddable(rel));
}

#[cfg(test)]
#[path = "../../tests/unit/cli/plugin_embed_tests.rs"]
mod tests;
