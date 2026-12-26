//! The tables of `vx stats`: a coloured title, numbers aligned right, and bars to compare them by.

use clap::builder::styling::{AnsiColor, Style};

/// What a table's title and the headline look like.
pub(super) const TITLE: Style = Style::new().bold();
/// What is there to be found but not to stand out: the headers, and cells without a value.
pub(super) const QUIET: Style = Style::new().dimmed();
const BAR: Style = AnsiColor::Cyan.on_default();
const PLAIN: Style = Style::new();

/// How wide labels and numbers are at least, so that tables in a row line up with each other.
const LABEL_WIDTH: usize = 18;
const NUMBER_WIDTH: usize = 6;
/// How many cells the longest bar of a table fills.
const BAR_WIDTH: usize = 10;

/// The `rows` under a `header`, each row a label and its numbers; nothing without rows. The
/// header of the labels is the table's title, and a column that is empty in every row is left out.
///
/// `bars` holds the value each row's bar stands for, which is that of its first number. It is
/// empty for a table without bars.
pub(super) fn chart<const N: usize>(
    header: [&str; N],
    rows: &[[String; N]],
    bars: &[f64],
) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let widths: [Option<usize>; N] = std::array::from_fn(|column| {
        let cells = || rows.iter().filter_map(|row| row.get(column));
        let widest = cells().map(|cell| cell.chars().count()).max()?;
        let titled = header.get(column)?.chars().count();
        let least = if column == 0 {
            LABEL_WIDTH
        } else {
            NUMBER_WIDTH
        };
        (widest > 0).then_some(widest.max(titled).max(least))
    });
    let longest = bars.iter().copied().fold(0.0, f64::max);
    let bar_of = |value: f64| format!("  {:<BAR_WIDTH$}", bar(value, longest));

    let no_bar = if bars.is_empty() {
        String::new()
    } else {
        bar_of(0.0)
    };
    let mut lines = vec![line(header, &no_bar, widths, TITLE, |_| QUIET)];
    for (index, row) in rows.iter().enumerate() {
        let bar = bars
            .get(index)
            .map_or_default(|value| paint(BAR, &bar_of(*value)));
        let cells = row.each_ref().map(|cell| match cell.as_str() {
            "" => "–",
            cell => cell,
        });
        lines.push(line(cells, &bar, widths, PLAIN, number_style));
    }
    lines.join("\n")
}

/// One line of a table: the label, its bar, and the numbers of the columns that have a width.
fn line<const N: usize>(
    cells: [&str; N],
    bar: &str,
    widths: [Option<usize>; N],
    label: Style,
    number: impl Fn(&str) -> Style,
) -> String {
    let mut columns = cells
        .into_iter()
        .zip(widths)
        .filter_map(|(cell, width)| Some((cell, width?)));
    let mut text = columns.next().map_or_default(|(cell, width)| {
        let padded = format!("{cell:<width$}");
        paint(label, &padded)
    });
    text.push_str(bar);
    for (cell, width) in columns {
        let padded = format!("  {cell:>width$}");
        text.push_str(&paint(number(cell), &padded));
    }
    text
}

/// Keeps zeros and missing values out of the way of the numbers that say something.
fn number_style(cell: &str) -> Style {
    if cell.contains(|c| matches!(c, '1'..='9')) {
        PLAIN
    } else {
        QUIET
    }
}

/// `text` in `style`.
pub(super) fn paint(style: Style, text: &str) -> String {
    format!("{style}{text}{style:#}")
}

/// A bar for `value` where `longest` fills [`BAR_WIDTH`] cells, to an eighth of a cell. Anything
/// above zero shows.
fn bar(value: f64, longest: f64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let steps = u32::try_from(BAR_WIDTH * PARTS.len()).unwrap_or_default();
    let filled = (0..steps)
        .filter(|step| f64::from(*step) * longest < value * f64::from(steps))
        .count();
    let part = PARTS.get(filled % PARTS.len()).copied().unwrap_or_default();
    format!("{}{part}", "█".repeat(filled / PARTS.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_as_long_as_its_share_of_the_longest_and_shows_anything_above_zero() {
        assert_eq!(bar(200.0, 200.0), "██████████");
        assert_eq!(bar(50.0, 200.0), "██▌");
        assert_eq!(bar(0.001, 200.0), "▏");
        assert_eq!(bar(0.0, 200.0), "");
        assert_eq!(bar(0.0, 0.0), "");
    }

    #[test]
    fn a_column_without_values_is_left_out_and_a_missing_value_is_a_dash() {
        let rows = [["bash", "3", "", ""], ["read", "", "", "7"]].map(|row| row.map(str::to_owned));

        let text = chart(["Tools", "calls", "cost", "chars"], &rows, &[]);

        let plain = anstream::adapter::strip_str(&text).to_string();
        assert_eq!(
            plain,
            "Tools                calls   chars\n\
             bash                     3       –\n\
             read                     –       7"
        );
    }
}
