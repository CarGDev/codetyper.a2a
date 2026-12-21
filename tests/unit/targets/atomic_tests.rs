use super::*;

#[test]
fn a_file_already_at_the_temp_name_is_never_deleted() {
    let dir = std::env::temp_dir().join(format!("a2a-atomic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("config.json");
    std::fs::write(&target, "old").unwrap();
    let squatter = temp_name(&target);
    std::fs::write(&squatter, "not ours").unwrap();
    let err = write_atomic(&target, b"new", 0o600, &|a, b| std::fs::rename(a, b)).unwrap_err();
    assert!(err.contains("config.json"), "{err}");
    assert_eq!(std::fs::read_to_string(&squatter).unwrap(), "not ours");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    let _ = std::fs::remove_dir_all(&dir);
}
