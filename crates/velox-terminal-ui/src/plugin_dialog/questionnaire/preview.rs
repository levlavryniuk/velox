//! An option's preview: its markdown drawn in a box, cut to the lines there is room for.

use unicode_width::UnicodeWidthStr;

use crate::markdown;
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;
use crate::wrap::wrap;

/// The fewest lines of a preview shown under the options, however little room they leave.
pub(super) const MIN_LINES: usize = 3;
/// The rows the box adds to the lines inside it: its top and bottom.
pub(super) const BORDERS: usize = 2;
/// The columns the box adds to the lines inside it: a border and a space at each side.
const SIDES: usize = 4;
/// The end of the bottom of a cut preview, after what it says.
const BOTTOM_END: &str = "───┘";

/// `markdown` in a box `width` columns wide, with at most `lines` of it inside. The bottom of a
/// box too short for all of it says how many lines are left out.
pub(super) fn boxed(markdown: &str, width: usize, lines: usize) -> Vec<Line> {
    let inner = width.saturating_sub(SIDES);
    let content = rendered(markdown, inner);
    let hidden = content.len().saturating_sub(lines);
    let border = Style::part(Part::Border);
    let across = "─".repeat(width.saturating_sub(2));
    let mut rows = vec![Line::styled(&format!("┌{across}┐"), border)];
    for line in content.into_iter().take(lines) {
        let pad = " ".repeat(inner.saturating_sub(line.width()));
        let mut spans = vec![Span::new("│ ", border)];
        spans.extend(line.spans);
        spans.push(Span::new(&pad, Style::PLAIN));
        spans.push(Span::new(" │", border));
        rows.push(Line::new(spans));
    }
    rows.push(if hidden == 0 {
        Line::styled(&format!("└{across}┘"), border)
    } else {
        cut_bottom(width, hidden)
    });
    rows
}

/// The lines of `markdown` at `width` columns, without the blank ones it starts or ends with,
/// and without the copy buttons of its code blocks: no click reaches a preview.
fn rendered(markdown: &str, width: usize) -> Vec<Line> {
    let mut lines: Vec<Line> = markdown::render_all(markdown)
        .iter()
        .filter(|line| line.copy_button.is_none())
        .flat_map(|line| wrap(line, width))
        .collect();
    while lines.last().is_some_and(Line::is_blank) {
        lines.pop();
    }
    let leading = lines.iter().take_while(|line| line.is_blank()).count();
    lines.split_off(leading)
}

/// The bottom of a box `width` columns wide that leaves `hidden` lines out, and says so.
fn cut_bottom(width: usize, hidden: usize) -> Line {
    let plural = if hidden == 1 { "" } else { "s" };
    let says = format!(" {hidden} more line{plural} ");
    let lead = width.saturating_sub(1 + says.width() + BOTTOM_END.width());
    let border = Style::part(Part::Border);
    Line::new(vec![
        Span::new(&format!("└{}", "─".repeat(lead)), border),
        Span::new(&says, Style::of(Role::Dim)),
        Span::new(BOTTOM_END, border),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::text).collect()
    }

    #[test]
    fn a_preview_that_fits_is_boxed_whole() {
        let rows = boxed("one\n\ntwo", 12, 5);

        assert_eq!(
            texts(&rows),
            [
                "┌──────────┐",
                "│ one      │",
                "│          │",
                "│ two      │",
                "└──────────┘",
            ]
        );
    }

    #[test]
    fn a_preview_too_long_is_cut_and_says_how_many_lines_are_left_out() {
        let markdown = "```\na\nb\nc\nd\n```";

        let rows = boxed(markdown, 24, 2);

        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.last().map(Line::text).as_deref(),
            Some("└───── 2 more lines ───┘")
        );
        assert_eq!(
            boxed(markdown, 24, 3).last().map(Line::text).as_deref(),
            Some("└────── 1 more line ───┘")
        );
    }

    #[test]
    fn every_row_of_the_box_is_as_wide_as_the_box() {
        let rows = boxed("A line long enough to wrap inside the box", 16, 10);

        assert!(
            rows.iter().all(|row| row.width() == 16),
            "{:?}",
            texts(&rows)
        );
    }
}
