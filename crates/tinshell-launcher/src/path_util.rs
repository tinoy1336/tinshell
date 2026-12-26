//! Shared path completion and inline Tab cycling re-export.

pub use tinshell_ui::path_autofill::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, SystemTime};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-path-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bio")).unwrap();
        fs::write(dir.join("alpha.txt"), "a").unwrap();
        fs::write(dir.join("beta.txt"), "b").unwrap();
        fs::write(dir.join("bio/Chapter 1.pdf"), "c").unwrap();
        fs::write(dir.join("bio/gamma.txt"), "g").unwrap();
        fs::write(dir.join(".hidden"), "h").unwrap();
        dir
    }

    #[test]
    fn shape_and_glob_rules() {
        assert!(is_path_shaped("/tmp"));
        assert!(is_path_shaped("~/x"));
        assert!(is_path_shaped("./x"));
        assert!(is_path_shaped("../x"));
        assert!(!is_path_shaped("music"));
        assert!(is_glob_query("~/d/*.html"));
        assert!(!is_glob_query("~/d/sub"));
        assert!(glob_match("*.html", "a.html"));
        assert!(!glob_match("*.html", "a.htm"));
        assert!(glob_match("a?c", "abc"));
    }

    #[test]
    fn completion_lists_dirs_first_and_hides_dotfiles() {
        let dir = fixture();
        let results = complete_path("~/", &dir, 12);
        assert!(results[0].is_dir);
        assert!(!results.iter().any(|item| item.name == ".hidden"));
        assert!(results.iter().any(|item| item.name == "alpha.txt"));
        let hidden = complete_path("~/.", &dir, 12);
        assert!(hidden.iter().any(|item| item.name == ".hidden"));
        let dirs = complete_path_filtered("~/", &dir, 12, true);
        assert!(dirs.iter().all(|item| item.is_dir));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn glob_orders_newest_first_and_reports_hidden_count() {
        let dir = fixture();
        let old = SystemTime::now() - Duration::from_secs(100);
        fs::File::options()
            .write(true)
            .open(dir.join("alpha.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let result = glob_path("~/*.txt", &dir, 1);
        assert_eq!(result.suggestions.len(), 1);
        assert_eq!(result.suggestions[0].name, "beta.txt");
        assert_eq!(result.hidden, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn autofill_cycles_and_keeps_case_ghost() {
        let dir = fixture();
        let mut autofill = PathAutofill::new(PathBuf::from(&dir));
        let extract = |text: &str| {
            if text.starts_with('/') {
                Some(text.to_string())
            } else {
                None
            }
        };
        let text = format!("{}/bio/chapter", dir.display());
        let filled = autofill.on_tab_with(&text, false, &extract).unwrap();
        assert!(filled.text.ends_with("Chapter 1.pdf"));
        assert!(filled.committed_len < filled.text.chars().count());
        let _ = fs::remove_dir_all(dir);
    }
}
