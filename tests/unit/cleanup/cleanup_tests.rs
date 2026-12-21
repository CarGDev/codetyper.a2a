use super::*;

#[test]
fn verify_covers_every_home_that_stop_covers() {
    let homes = verify_homes();
    assert!(homes.contains(&crate::paths::runtime_home()));
    assert!(homes.contains(&crate::paths::legacy_home()));
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_process_name_pattern_kill_remains_in_src() {
    let needles = [
        ["pk", "ill"].concat(),
        ["kill", "all"].concat(),
        ["[\"-", "f\""].concat(),
    ];
    let mut files = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(
        files.len() > 20,
        "the source scan found {} files",
        files.len()
    );
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for needle in &needles {
            assert!(
                !text.contains(needle.as_str()),
                "{} kills processes by name pattern ({needle})",
                file.display()
            );
        }
    }
}

#[test]
fn unknown_flags_are_refused_before_anything_happens() {
    assert_eq!(uninstall(&["--purge".into()]), 2);
    assert_eq!(reinstall(&["--keep-binary".into()]), 2);
    assert_eq!(unknown(&["--yes".into()], &["--yes"]), None);
}
