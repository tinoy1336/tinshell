//! Shared `Open — <target>` row.

use crate::types::{LauncherRow, RowAction, RowCategory};

pub fn xdg_open_row(
    target: &str,
    title: Option<String>,
    description: String,
    icon: &str,
    category: RowCategory,
    preview: bool,
) -> LauncherRow {
    let mut row = LauncherRow::new(
        format!("open:{target}"),
        title.unwrap_or_else(|| format!("Open — {target}")),
        category,
    )
    .description(description)
    .icon(icon)
    .action(RowAction::Open(target.to_string()));
    if preview {
        row = row.preview();
    }
    row
}
