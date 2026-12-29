use std::path::PathBuf;

/// Fresh per-test scratch directory under the temporary directory.
pub(crate) fn scratch(namespace: &str, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-annotate-{namespace}-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
