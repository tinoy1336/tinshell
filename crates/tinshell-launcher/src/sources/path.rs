//! Path source: an existing path opens with xdg-open; a missing path offers
//! create rows when its parent exists.

use std::path::Path;

use crate::combiner::SourceContext;
use crate::path_util::{expand_path_in, is_glob_query, is_path_shaped};
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};

use super::applications::{AppEntry, AppIndex, command_for, display_name, file_rows};
use super::xdg_row::xdg_open_row;

/// File kind used by the path source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Directory,
    File,
    Other,
}

/// File type at a path. `follow` resolves symlinks.
pub fn file_type_at(path: &str, follow: bool) -> Option<FileKind> {
    let metadata = if follow {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    }
    .ok()?;
    if metadata.file_type().is_symlink() {
        return Some(FileKind::Other);
    }
    if metadata.is_dir() {
        Some(FileKind::Directory)
    } else if metadata.is_file() {
        Some(FileKind::File)
    } else {
        Some(FileKind::Other)
    }
}

/// Content type by common extension, for handler lookup and file rows.
pub fn content_type_for(path: &str) -> Option<String> {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase);
    let mime = match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("md") => "text/markdown",
        Some("txt") => "text/plain",
        Some("html") | Some("htm") => "text/html",
        Some("json") => "application/json",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("zip") => "application/zip",
        Some(_) => "application/octet-stream",
        None => return None,
    };
    Some(mime.to_string())
}

/// Handler name for a content type, or null when nothing handles it.
fn handler_name(index: &AppIndex, content_type: &str) -> Option<String> {
    index.handler_for_mime(content_type).map(display_name)
}

fn description(index: &AppIndex, is_directory: bool, content_type: Option<&str>) -> String {
    let fallback = if is_directory {
        "open with the file manager"
    } else {
        "open with the default application"
    };
    let Some(content_type) = content_type else {
        return fallback.to_string();
    };
    match handler_name(index, content_type) {
        Some(name) => format!("open with {name}"),
        None => {
            if is_directory {
                "no application handles directories".to_string()
            } else {
                format!("no application handles {content_type}")
            }
        }
    }
}

fn handler_accepts_file(entry: &AppEntry) -> bool {
    entry.exec.split_whitespace().any(|token| {
        token.contains("%f") || token.contains("%F") || token.contains("%u") || token.contains("%U")
    })
}

fn default_handler_row(
    index: &AppIndex,
    path: &str,
    is_directory: bool,
    content_type: Option<&str>,
) -> LauncherRow {
    let description = description(index, is_directory, content_type);
    let icon = if is_directory { "folder" } else { "file" };
    if let Some(content_type) = content_type
        && let Some(entry) = index.handler_for_mime(content_type)
        && handler_accepts_file(entry)
        && let Some(command) = command_for(entry, Some(path))
    {
        return LauncherRow::new(
            format!("open:{path}"),
            format!("Open — {path}"),
            RowCategory::Path,
        )
        .description(description)
        .icon(icon)
        .action(RowAction::Launch {
            command,
            desktop_id: entry.desktop_id.clone(),
            float: false,
            prime: false,
        });
    }
    xdg_open_row(path, None, description, icon, RowCategory::Path, false)
}

fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(index) if index > 0 => path[..index].to_string(),
        _ => "/".to_string(),
    }
}

fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn create_row(path: &str, kind: &str) -> LauncherRow {
    let is_directory = kind == "directory";
    let title = if is_directory {
        format!("Create directory — {path}")
    } else {
        format!("Create file — {path}")
    };
    let description = if is_directory {
        "make the directory, then open it"
    } else {
        "make an empty file, then open it"
    };
    LauncherRow::new(format!("create:{kind}:{path}"), title, RowCategory::Path)
        .description(description)
        .icon(if is_directory {
            "folder-new"
        } else {
            "document-new"
        })
        .action(RowAction::CreateOpen {
            path: path.to_string(),
            directory: is_directory,
        })
}

fn create_rows(input: &str, path: &str) -> Vec<LauncherRow> {
    if is_glob_query(input) {
        return Vec::new();
    }
    let parent = parent_of(path);
    if file_type_at(&parent, false) != Some(FileKind::Directory) {
        return Vec::new();
    }
    let base = basename(path);
    if base.is_empty() || base == "." || base == ".." {
        return Vec::new();
    }
    let directory = create_row(path, "directory");
    let file = create_row(path, "file");
    let has_extension = base
        .rsplit_once('.')
        .is_some_and(|(_, ext)| !ext.is_empty() && !ext.contains('/'));
    let reads_as_directory = input.trim().ends_with('/') || !has_extension;
    if reads_as_directory {
        vec![directory, file]
    } else {
        vec![file, directory]
    }
}

/// Rows for a path-shaped query.
pub fn path_rows(input: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
    let q = input.trim();
    if !is_path_shaped(q) {
        return Vec::new();
    }
    let path = expand_path_in(
        q,
        std::path::Path::new(&ctx.home),
        std::path::Path::new(&ctx.cwd),
    );
    let Some(kind) = file_type_at(&path, false) else {
        return create_rows(q, &path);
    };
    if kind == FileKind::Directory {
        let mut rows = vec![default_handler_row(
            ctx.apps,
            &path,
            true,
            Some("inode/directory"),
        )];
        rows.extend(file_rows(ctx.apps, &path, Some("inode/directory")));
        return rows;
    }
    let content_type = content_type_for(&path);
    let mut rows = vec![default_handler_row(
        ctx.apps,
        &path,
        false,
        content_type.as_deref(),
    )];
    rows.extend(file_rows(ctx.apps, &path, content_type.as_deref()));
    rows
}

/// Path source adapter.
pub struct PathSource;

impl LauncherSource for PathSource {
    fn name(&self) -> &'static str {
        "path"
    }

    fn query(&self, query: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
        path_rows(query, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_cover_common_extensions() {
        assert_eq!(content_type_for("/tmp/a.png").as_deref(), Some("image/png"));
        assert_eq!(
            content_type_for("/tmp/a.txt").as_deref(),
            Some("text/plain")
        );
        assert_eq!(content_type_for("/tmp/a").as_deref(), None);
    }

    #[test]
    fn parent_and_basename_handle_root() {
        assert_eq!(parent_of("/x"), "/");
        assert_eq!(parent_of("/a/b"), "/a");
        assert_eq!(basename("/a/b"), "b");
    }

    #[test]
    fn file_description_names_mimeapps_default_app() {
        let root = std::env::temp_dir().join(format!(
            "tinshell-launcher-path-default-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let apps = root.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("chromium.desktop"),
            "[Desktop Entry]\nType=Application\nName=Chromium\nMimeType=text/html;\nExec=chromium %u\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nMimeType=text/html;\nExec=firefox %u\n",
        )
        .unwrap();
        let mimeapps = root.join("mimeapps.list");
        std::fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=firefox.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        assert_eq!(
            description(&index, false, Some("text/html")),
            "open with Firefox"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn html_path_row_lists_only_default_browser() {
        let mut fixture = crate::combiner::test_support::Fixture::new("path-html");
        let apps = fixture.dir.join("apps");
        std::fs::write(
            apps.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nMimeType=text/html;\nExec=firefox %f\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("tinshell-annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Annotate\nExec=/repo/scripts/ensure-annotate-open.sh %f\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("tinshell-files.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Files\nMimeType=inode/directory;\nExec=/repo/scripts/ensure-files-open.sh %f\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("tinshell-media.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Media\nMimeType=image/png;audio/mpeg;video/mp4;\nExec=/repo/scripts/ensure-media-open.sh --new %f\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("tinshell-notes.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Notes\nMimeType=text/markdown;\nExec=/repo/scripts/ensure-notes-open.sh %f\n",
        )
        .unwrap();
        let mimeapps = fixture.dir.join("mimeapps.list");
        std::fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=firefox.desktop\ninode/directory=tinshell-files.desktop\n",
        )
        .unwrap();
        fixture.apps = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        std::fs::create_dir_all(fixture.dir.join("home/folder")).unwrap();
        std::fs::write(fixture.dir.join("home/page.html"), "<html></html>").unwrap();
        let ctx = fixture.context(&[]);
        let rows = path_rows("~/page.html", &ctx);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].title,
            format!("Open — {}", fixture.dir.join("home/page.html").display())
        );
        assert_eq!(rows[0].description.as_deref(), Some("open with Firefox"));
        let dir_rows = path_rows("~/folder", &ctx);
        assert_eq!(dir_rows.len(), 1);
        assert_eq!(
            dir_rows[0].description.as_deref(),
            Some("open with tinshell files")
        );
    }
}
