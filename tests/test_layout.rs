//! Test cases live under `tests/`, never in `src/`. Unit tests that need private items sit in `tests/unit/`, mirroring
//! the `src/` layout, and are wired in from their module with `#[cfg(test)] #[path = "…/tests/unit/…"] mod tests;`.
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
    found.sort();
    found
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn is_test_attribute(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("#[") && line.ends_with("test]") && !line.contains('(') && !line.contains('=')
}

#[test]
fn no_test_case_is_written_inside_src() {
    let offenders: Vec<String> = rust_files(&root().join("src"))
        .into_iter()
        .flat_map(|file| {
            let text = std::fs::read_to_string(&file).unwrap();
            text.lines()
                .enumerate()
                .filter(|(_, line)| is_test_attribute(line))
                .map(|(n, _)| format!("{}:{}", file.display(), n + 1))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "move these tests to tests/unit/ (see AGENTS.md):\n{}",
        offenders.join("\n")
    );
}

#[test]
fn no_test_file_is_kept_inside_src() {
    let offenders: Vec<PathBuf> = rust_files(&root().join("src"))
        .into_iter()
        .filter(|file| {
            let name = file.file_stem().unwrap().to_string_lossy();
            name == "tests"
                || name.ends_with("_tests")
                || name.starts_with("tests_")
                || name.contains("test_support")
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "move these files to tests/unit/: {offenders:?}"
    );
}

#[test]
fn every_unit_test_file_is_wired_in_from_src() {
    let mut wired = Vec::new();
    for file in rust_files(&root().join("src")) {
        let dir = file.parent().unwrap().to_path_buf();
        for line in std::fs::read_to_string(&file).unwrap().lines() {
            let line = line.trim();
            if let Some(target) = line
                .strip_prefix("#[path = \"")
                .and_then(|rest| rest.strip_suffix("\"]"))
            {
                wired.push(normalize(&dir.join(target)));
            }
        }
    }
    let unit = root().join("tests").join("unit");
    let orphans: Vec<PathBuf> = rust_files(&unit)
        .into_iter()
        .map(|f| normalize(&f))
        .filter(|f| !wired.contains(f))
        .collect();
    assert!(
        orphans.is_empty(),
        "these unit test files are never compiled; add a #[cfg(test)] #[path] mod for each: {orphans:?}"
    );
}
