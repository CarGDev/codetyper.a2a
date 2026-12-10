//! The opencode half of the refresh: every shipped file is brought to this release, a differing one is copied to
//! `<file>.bak-<UTC>` first, and an agent file keeps the model chosen for it. `init --diff` shares the model rule.
use super::install;
use std::path::{Path, PathBuf};

/// The agent file `init` installs at `target`: the model saved in `opencode.jsonc`, else the installed file's.
pub(super) fn agent(release: &[u8], target: &Path, saved: Option<&String>) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(release) else {
        return release.to_vec();
    };
    match (saved, std::fs::read_to_string(target)) {
        (Some(model), _) => crate::models::with_saved_model(text, model),
        (None, Ok(installed)) => crate::models::keep_model(text, &installed),
        (None, Err(_)) => text.to_string(),
    }
    .into_bytes()
}

/// Writes the files that are missing or differ, printing every replacement and the totals.
pub(super) fn files(root: &Path, items: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let (mut written, mut current) = (0, 0);
    for (target, contents) in items {
        if std::fs::read(target).is_ok_and(|found| found == *contents) {
            current += 1;
            continue;
        }
        if target.exists() {
            let backup = crate::targets::atomic::backup(target)?;
            let name = backup.file_name().unwrap_or_default().to_string_lossy();
            println!("init: replaced {} (backup: {name})", target.display());
        }
        install(target, contents, true)?;
        written += 1;
    }
    println!(
        "init: {written} file(s) installed, {current} up to date -> {}",
        root.display()
    );
    Ok(())
}
