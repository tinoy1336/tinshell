//! Shared path completion and inline Tab cycling re-export.

pub use tinshell_ui::path_autofill::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-media-path-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("pictures")).unwrap();
        fs::create_dir_all(dir.join("Documents")).unwrap();
        fs::write(dir.join("pictures/a.png"), b"x").unwrap();
        fs::write(dir.join("pictures/b.gif"), b"x").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        dir
    }

    #[test]
    fn path_shapes_expand_and_complete() {
        let home = fixture("complete");
        assert!(is_path_shaped("/tmp"));
        assert!(is_path_shaped("~/x"));
        assert!(is_path_shaped("./x"));
        assert!(is_path_shaped("../x"));
        assert!(!is_path_shaped("music"));
        assert_eq!(expand_path("", &home), home.to_string_lossy());
        assert_eq!(expand_path("~", &home), home.to_string_lossy());
        assert_eq!(
            expand_path("~/pictures/./a.png", &home),
            format!("{}/pictures/a.png", home.display())
        );

        let suggestions = complete_path("~/", &home, 12);
        assert_eq!(suggestions.len(), 2);
        assert_eq!(suggestions[0].name, "Documents");
        assert!(suggestions[0].is_dir);
        assert!(!suggestions.iter().any(|s| s.name == ".hidden"));
        let hidden = complete_path("~/.", &home, 12);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].name, ".hidden");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn glob_and_tab_cycling_fill_ghost_text() {
        let home = fixture("autofill");
        let mut autofill = PathAutofill::new(home.clone());
        let typed = "~/pictures/";
        let first = autofill.on_tab(typed, false).unwrap();
        assert_eq!(first.text, "~/pictures/a.png");
        assert_eq!(first.committed_len, typed.chars().count());
        autofill.on_input(&first.text);
        let second = autofill.on_tab(&first.text, false).unwrap();
        assert_eq!(second.text, "~/pictures/b.gif");
        autofill.on_input(&second.text);
        let accepted = autofill.on_accept(&second.text).unwrap();
        assert_eq!(accepted.text, "~/pictures/b.gif");
        assert_eq!(accepted.committed_len, accepted.text.chars().count());

        let glob = glob_path("~/pictures/*.png", &home, 50);
        assert_eq!(glob.suggestions.len(), 1);
        assert_eq!(glob.suggestions[0].name, "a.png");
        let _ = fs::remove_dir_all(home);
    }
}
