use super::*;

fn probe(bins: &'static [&'static str], dirs: &'static [&'static str]) -> Probe {
    Probe {
        on_path: Box::new(move |b| bins.contains(&b)),
        exists: Box::new(move |p| dirs.iter().any(|d| p == Path::new("/h").join(d))),
        home: PathBuf::from("/h"),
    }
}

fn flags(f: &[&str], tty: bool) -> Flags {
    Flags::from_args(&f.iter().map(|s| s.to_string()).collect::<Vec<_>>(), tty)
}

#[test]
fn detection_uses_path_or_config_dir() {
    assert_eq!(detected(&probe(&["claude"], &[])), [Id::Claude]);
    assert_eq!(detected(&probe(&[], &[".config/opencode"])), [Id::Opencode]);
    assert_eq!(
        detected(&probe(&["claude", "opencode"], &[])),
        [Id::Claude, Id::Opencode]
    );
    assert!(detected(&probe(&[], &[])).is_empty());
}

#[test]
fn coming_soon_targets_are_never_detected_as_installable() {
    let p = probe(&["codex", "cursor", "gemini", "kiro", "code"], &[]);
    assert!(detected(&p).is_empty());
    assert!(
        TARGETS
            .iter()
            .filter(|t| !t.ready)
            .all(|t| !t.installable())
    );
    assert_eq!(TARGETS.iter().filter(|t| t.installable()).count(), 2);
}

#[test]
fn labels_follow_the_screenshot() {
    let [claude, opencode, codex, ..] = &TARGETS;
    assert_eq!(claude.label(true), "Claude Code (detected) — global only");
    assert_eq!(opencode.label(false), "opencode (not found) — global only");
    assert_eq!(codex.label(true), "Codex CLI (coming soon)");
}

#[test]
fn flags_choose_targets_without_asking() {
    assert_eq!(
        plan(&flags(&["--claude"], true), &[]),
        Plan::Run(vec![Id::Claude])
    );
    assert_eq!(
        plan(&flags(&["--opencode"], true), &[Id::Claude]),
        Plan::Run(vec![Id::Opencode])
    );
    assert_eq!(
        plan(&flags(&["--claude", "--opencode"], true), &[]),
        Plan::Run(vec![Id::Opencode, Id::Claude])
    );
    assert_eq!(
        plan(&flags(&["--all"], true), &[]),
        Plan::Run(vec![Id::Claude, Id::Opencode])
    );
}

#[test]
fn update_keeps_refreshing_opencode_only() {
    assert_eq!(
        plan(&flags(&["--md-only"], true), &[Id::Claude, Id::Opencode]),
        Plan::Run(vec![Id::Opencode])
    );
    assert_eq!(
        plan(&flags(&["--md-only", "--claude"], true), &[]),
        Plan::Run(vec![Id::Claude])
    );
}

#[test]
fn picker_only_on_a_terminal_without_yes() {
    assert_eq!(plan(&flags(&[], true), &[Id::Claude]), Plan::Ask);
    assert_eq!(
        plan(&flags(&["--yes"], true), &[Id::Claude]),
        Plan::Run(vec![Id::Claude])
    );
    assert_eq!(
        plan(&flags(&[], false), &[Id::Claude, Id::Opencode]),
        Plan::Run(vec![Id::Claude, Id::Opencode])
    );
    assert_eq!(
        plan(&flags(&[], false), &[]),
        Plan::Run(vec![Id::Opencode]),
        "nothing detected keeps the old default"
    );
}
