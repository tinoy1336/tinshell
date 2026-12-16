//! Desktop entry Exec field-code expansion.

/// Launch context for field codes.
#[derive(Debug, Clone, Default)]
pub struct ExecFields {
    pub files: Vec<String>,
    pub urls: Vec<String>,
    pub name: Option<String>,
    pub icon_name: Option<String>,
    pub desktop_path: Option<String>,
}

fn expand_alone(token: &str, fields: &ExecFields) -> Option<Vec<String>> {
    match token {
        "%f" => Some(fields.files.first().cloned().into_iter().collect()),
        "%F" => Some(fields.files.clone()),
        "%u" => Some(fields.urls.first().cloned().into_iter().collect()),
        "%U" => Some(fields.urls.clone()),
        "%c" => Some(fields.name.clone().into_iter().collect()),
        "%k" => Some(fields.desktop_path.clone().into_iter().collect()),
        "%i" => Some(
            fields
                .icon_name
                .as_ref()
                .map(|name| vec!["--icon".to_string(), name.clone()])
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

fn code_text(code: char, fields: &ExecFields) -> String {
    match code {
        '%' => "%".to_string(),
        'f' => fields.files.first().cloned().unwrap_or_default(),
        'F' => fields.files.join(" "),
        'u' => fields.urls.first().cloned().unwrap_or_default(),
        'U' => fields.urls.join(" "),
        'c' => fields.name.clone().unwrap_or_default(),
        'k' => fields.desktop_path.clone().unwrap_or_default(),
        'i' => fields
            .icon_name
            .as_ref()
            .map(|name| format!("--icon {name}"))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn expand_text(token: &str, fields: &ExecFields) -> String {
    let mut out = String::new();
    let mut chars = token.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            None => out.push('%'),
            Some(code) => out.push_str(&code_text(code, fields)),
        }
    }
    out
}

/// Expand every token's field codes. Tokens that expand to nothing drop.
pub fn expand_exec(argv: &[String], fields: &ExecFields) -> Vec<String> {
    let mut out = Vec::new();
    for token in argv {
        if !token.contains('%') {
            out.push(token.clone());
            continue;
        }
        if let Some(alone) = expand_alone(token, fields) {
            out.extend(alone);
            continue;
        }
        let text = expand_text(token, fields);
        if !text.is_empty() {
            out.push(text);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn file_codes_expand_and_drop_without_a_file() {
        let fields = ExecFields::default();
        assert_eq!(
            expand_exec(&argv(&["app", "%f", "--flag"]), &fields),
            argv(&["app", "--flag"])
        );
        let with_file = ExecFields {
            files: vec!["/tmp/a b.txt".to_string()],
            urls: vec!["file:///tmp/a%20b.txt".to_string()],
            ..ExecFields::default()
        };
        assert_eq!(
            expand_exec(&argv(&["app", "%f", "%u"]), &with_file),
            argv(&["app", "/tmp/a b.txt", "file:///tmp/a%20b.txt"])
        );
        assert_eq!(
            expand_exec(
                &argv(&["app", "%F", "%U"]),
                &ExecFields {
                    files: vec!["a".into(), "b".into()],
                    urls: vec!["u1".into(), "u2".into()],
                    ..ExecFields::default()
                }
            ),
            argv(&["app", "a", "b", "u1", "u2"])
        );
    }

    #[test]
    fn name_icon_desktop_and_literal_percent_codes() {
        let fields = ExecFields {
            name: Some("My App".into()),
            icon_name: Some("icon-name".into()),
            desktop_path: Some("/usr/share/applications/x.desktop".into()),
            ..ExecFields::default()
        };
        assert_eq!(
            expand_exec(&argv(&["app", "%i", "%c", "%k", "100%%"]), &fields),
            argv(&[
                "app",
                "--icon",
                "icon-name",
                "My App",
                "/usr/share/applications/x.desktop",
                "100%"
            ])
        );
        assert_eq!(
            expand_exec(&argv(&["app", "%d", "%D", "%n", "%N", "%v", "%m"]), &fields),
            argv(&["app"])
        );
        assert_eq!(
            expand_exec(&argv(&["plain", "%x"]), &fields),
            argv(&["plain"])
        );
    }

    #[test]
    fn embedded_codes_join_multi_values() {
        let fields = ExecFields {
            files: vec!["a".into(), "b".into()],
            ..ExecFields::default()
        };
        assert_eq!(
            expand_exec(&argv(&["--files=%F", "%f.txt"]), &fields),
            argv(&["--files=a b", "a.txt"])
        );
    }
}
