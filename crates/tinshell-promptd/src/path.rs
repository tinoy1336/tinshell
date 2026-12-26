//! Shared path completion and inline Tab cycling re-export.

pub use tinshell_ui::path_autofill::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tinshell-promptd-path-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Alpha")).unwrap();
        fs::create_dir_all(root.join("beta")).unwrap();
        fs::write(root.join("apple.txt"), b"a").unwrap();
        fs::write(root.join("avocado.md"), b"b").unwrap();
        fs::write(root.join(".hidden"), b"c").unwrap();
        root
    }

    #[test]
    fn path_shape_and_glob_rules_match_the_launcher_contract() {
        assert!(is_path_shaped("/tmp"));
        assert!(is_path_shaped("~/dir"));
        assert!(is_path_shaped("./file"));
        assert!(is_path_shaped("../file"));
        assert!(!is_path_shaped("music"));
        assert!(is_glob_query("~/dir/*.txt"));
        assert!(is_glob_query("a?c"));
        assert!(!is_glob_query("~/dir/a/b"));
    }

    #[test]
    fn prefix_completion_orders_dirs_first_case_insensitive() {
        let root = fixture();
        let results = complete_path(&root.join("a").to_string_lossy(), &root, 12);
        let names: Vec<&str> = results.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "apple.txt", "avocado.md"]);
        let lower = complete_path(&root.join("al").to_string_lossy(), &root, 12);
        assert_eq!(lower[0].name, "Alpha");
        let all = complete_path(&format!("{}/", root.display()), &root, 12);
        assert!(all.iter().all(|entry| !entry.name.starts_with('.')));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn glob_completion_matches_and_hides_beyond_cap() {
        let root = fixture();
        let result = glob_path(&format!("{}/a*", root.display()), &root, 1);
        assert_eq!(result.suggestions.len(), 1);
        assert_eq!(result.hidden, 1);
        assert!(
            result
                .suggestions
                .iter()
                .all(|entry| entry.name.starts_with('a'))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tab_cycles_and_accept_descends_into_directory() {
        let root = fixture();
        let mut autofill = PathAutofill::new(root.clone());
        autofill.set_enabled(true);
        let input = format!("{}/", root.display());
        let first = autofill.on_tab(&input, false).unwrap();
        assert!(first.text.ends_with("Alpha/"));
        let second = autofill.on_tab(&first.text, false).unwrap();
        assert!(second.text.ends_with("beta/"));
        let third = autofill.on_tab(&second.text, false).unwrap();
        assert!(third.text.ends_with("apple.txt"));
        let back = autofill.on_tab(&third.text, true).unwrap();
        assert!(back.text.ends_with("beta/"));
        let back_again = autofill.on_tab(&back.text, true).unwrap();
        assert!(back_again.text.ends_with("Alpha/"));
        let accepted = autofill.on_accept(&back_again.text).unwrap();
        assert_eq!(accepted.text, back_again.text);
        assert_eq!(accepted.committed_len, accepted.text.chars().count());
        assert!(autofill.on_tab(&accepted.text, false).is_none());
        autofill.on_input("ordinary word");
        assert!(autofill.on_tab("ordinary word", false).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pattern_preview_treats_match_as_ghost() {
        let root = fixture();
        let mut autofill = PathAutofill::new(root.clone());
        autofill.set_enabled(true);
        let input = format!("{}/a*", root.display());
        let preview = autofill.on_tab(&input, false).unwrap();
        assert!(preview.text.starts_with('/'));
        assert_eq!(preview.committed_len, 0);
        assert!(preview.text.ends_with("apple.txt") || preview.text.ends_with("avocado.md"));
        let accepted = autofill.on_accept(&preview.text).unwrap();
        assert_eq!(accepted.text, preview.text);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disabled_autofill_ignores_tab() {
        let mut autofill = PathAutofill::new(PathBuf::from("/tmp"));
        autofill.set_enabled(false);
        assert!(autofill.on_tab("/tmp/", false).is_none());
        assert!(autofill.on_accept("/tmp/x").is_none());
    }
}
