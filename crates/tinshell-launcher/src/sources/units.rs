//! Curated unit conversion source.

use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};
use crate::units::unit_conversions;

/// Rows for the curated unit table.
pub fn unit_rows(query: &str) -> Vec<LauncherRow> {
    unit_conversions(query)
        .into_iter()
        .map(|conversion| {
            let copy = conversion.title.clone();
            let mut row = LauncherRow::new(
                format!("unit:{}", conversion.title),
                conversion.title,
                RowCategory::Calc,
            )
            .icon("accessories-calculator")
            .action(RowAction::Copy(copy));
            if let Some(description) = conversion.description {
                row = row.description(description);
            }
            row
        })
        .collect()
}

/// Unit source adapter.
pub struct UnitsSource;

impl LauncherSource for UnitsSource {
    fn name(&self) -> &'static str {
        "units"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        if !crate::config::bool_value(ctx.config, "sources.units", true) {
            return Vec::new();
        }
        if query.trim_start().starts_with('!') {
            return Vec::new();
        }
        unit_rows(query.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_rows_carry_atom_calculator_category_and_copy() {
        let rows = unit_rows("1 cup to ml");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "1 cup = 250 mL");
        assert_eq!(
            rows[0].description.as_deref(),
            Some("1 cup = 250 mL  ·  metric (Canadian)")
        );
        assert_eq!(rows[0].category, RowCategory::Calc);
        assert_eq!(rows[0].icon.as_deref(), Some("accessories-calculator"));
        assert_eq!(rows[0].action, RowAction::Copy("1 cup = 250 mL".into()));
    }
}
