//! Text tables for commands that list things.

use std::fmt::Write as _;

/// The `rows` under a `header`, the columns padded to line up.
pub(crate) fn table<const N: usize>(header: [&str; N], rows: &[[String; N]]) -> String {
    let header = header.map(str::to_owned);
    let widths: [usize; N] = std::array::from_fn(|column| {
        std::iter::once(&header)
            .chain(rows)
            .filter_map(|row| row.get(column))
            .map(|cell| cell.chars().count())
            .max()
            .unwrap_or_default()
    });
    let mut text = String::new();
    for row in std::iter::once(&header).chain(rows) {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        // Formatting into a string cannot fail.
        writeln!(text, "{}", cells.join("  ").trim_end()).ok();
    }
    text.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_lines_its_columns_up() {
        let rows = [
            ["files", "first-party", "0.1.0", "enabled"].map(str::to_owned),
            ["lint", "crate velox-lint 0.2", "0.2.1", "disabled"].map(str::to_owned),
        ];

        assert_eq!(
            table(["ID", "SOURCE", "VERSION", "STATE"], &rows),
            "ID     SOURCE                VERSION  STATE\n\
             files  first-party           0.1.0    enabled\n\
             lint   crate velox-lint 0.2  0.2.1    disabled"
        );
    }
}
