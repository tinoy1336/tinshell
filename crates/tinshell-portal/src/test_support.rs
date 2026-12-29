use std::path::Path;

pub(crate) fn dev_env(dir: &Path) -> tinshell_app::AppEnv {
    std::fs::create_dir_all(dir.join("home")).unwrap();
    tinshell_app::AppEnv {
        identity: tinshell_app::AppIdentity::development("portal", "portal"),
        paths: tinshell_test_support::paths_at(dir),
    }
}
