//! The tab strip at the top of a questionnaire of several questions: a tab per question by its
//! header, marked once it is answered, then Submit, and the queue at the right. A strip too wide
//! for the terminal shows the tab on show and as many of its neighbours as fit, with `‹` and `›`
//! where tabs are left out.

use super::Questionnaire;
use crate::footer::truncate;
use crate::picker::GUTTER;
use crate::style::{Line, Role, Span, Style};

/// The most columns a header takes on a tab.
const HEADER_COLUMNS: usize = 16;
/// What sets tabs apart.
const GAP: &str = "   ";
/// What stands for the tabs left out on the left, and on the right.
const MORE_LEFT: &str = "‹ ";
const MORE_RIGHT: &str = " ›";

/// `header` as a tab shows it: cut to its columns.
pub(super) fn header(header: &str) -> String {
    truncate(header, HEADER_COLUMNS)
}

/// The strip for a terminal `width` columns wide, with `note` at its right.
pub(super) fn strip(questionnaire: &Questionnaire, width: usize, note: &str) -> Line {
    let tabs = tabs(questionnaire);
    let widths: Vec<usize> = tabs
        .iter()
        .map(|tab| tab.iter().map(Span::width).sum())
        .collect();
    let note_width = Span::new(note, Style::PLAIN).width();
    let room =
        width.saturating_sub(GUTTER.len() + if note.is_empty() { 0 } else { note_width + 2 });
    let (first, last) = window(&widths, questionnaire.tab, room);
    let mut spans = vec![Span::new(GUTTER, Style::PLAIN)];
    if first > 0 {
        spans.push(Span::new(MORE_LEFT, Style::of(Role::Dim)));
    }
    for (index, tab) in tabs.into_iter().enumerate().take(last + 1).skip(first) {
        if index > first {
            spans.push(Span::new(GAP, Style::PLAIN));
        }
        spans.extend(tab);
    }
    if last + 1 < widths.len() {
        spans.push(Span::new(MORE_RIGHT, Style::of(Role::Dim)));
    }
    if !note.is_empty() {
        let used: usize = spans.iter().map(Span::width).sum();
        let pad = width.saturating_sub(used + note_width).max(2);
        spans.push(Span::new(&" ".repeat(pad), Style::PLAIN));
        spans.push(Span::new(note, Style::of(Role::Dim)));
    }
    Line::new(spans)
}

/// Each tab's spans: the questions' headers, with `✓` after the answered ones, then Submit. The
/// tab on show is in the accent, bold and underlined.
fn tabs(questionnaire: &Questionnaire) -> Vec<Vec<Span>> {
    let style = |index: usize| {
        if index == questionnaire.tab {
            Style::of(Role::Accent).bold().underline()
        } else {
            Style::PLAIN
        }
    };
    let mut tabs: Vec<Vec<Span>> = questionnaire
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let mut tab = vec![Span::new(&header(&question.question.header), style(index))];
            if question.is_answered() {
                tab.push(Span::new(" ✓", Style::of(Role::Success)));
            }
            tab
        })
        .collect();
    tabs.push(vec![Span::new(
        "Submit",
        style(questionnaire.questions.len()),
    )]);
    tabs
}

/// The first and last of the tabs `widths` wide to show in `room` columns: the `current` one,
/// and its neighbours one at a time, right then left, while they fit.
fn window(widths: &[usize], current: usize, room: usize) -> (usize, usize) {
    let used = |first: usize, last: usize| {
        let tabs: usize = widths
            .get(first..=last)
            .map_or(0, |shown| shown.iter().sum());
        let gaps = GAP.len() * (last - first);
        let left = if first > 0 {
            MORE_LEFT.chars().count()
        } else {
            0
        };
        let right = if last + 1 < widths.len() {
            MORE_RIGHT.chars().count()
        } else {
            0
        };
        tabs + gaps + left + right
    };
    let (mut first, mut last) = (current, current);
    loop {
        let right = last + 1 < widths.len() && used(first, last + 1) <= room;
        if right {
            last += 1;
        }
        let left = first > 0 && used(first - 1, last) <= room;
        if left {
            first -= 1;
        }
        if !right && !left {
            return (first, last);
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use velox_protocol::{Choice, Question};

    use super::*;
    use crate::keymap::Keymap;
    use crate::plugin_dialog::Form;

    fn question(header: &str) -> Question {
        let choice = |label: &str| Choice {
            label: label.to_owned(),
            description: String::new(),
            preview: None,
        };
        Question {
            question: format!("{header}?"),
            header: header.to_owned(),
            options: vec![choice("Yes"), choice("No")],
            multi_select: false,
        }
    }

    #[test]
    fn the_tab_on_show_is_accent_bold_and_underlined_and_answered_ones_are_ticked() {
        let mut questionnaire = Questionnaire::new(vec![question("Database"), question("Deploy")]);
        let one = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
        questionnaire.handle(one, 60, &Keymap::default());

        let strip = strip(&questionnaire, 60, "dialog 1 of 2");

        insta::assert_snapshot!(
            strip.annotated(),
            @" Database‹success:  ✓›   ‹accent+bold+underline: Deploy›   Submit                  ‹dim: dialog 1 of 2›"
        );
    }

    #[test]
    fn a_strip_that_fits_shows_every_tab() {
        assert_eq!(window(&[8, 8, 6], 1, 40), (0, 2));
    }

    #[test]
    fn a_strip_too_wide_keeps_the_current_tab_and_the_neighbours_that_fit() {
        // Three tabs of 10 and their gaps take 36 columns, with 2 for each marker.
        assert_eq!(window(&[10, 10, 10, 10, 10], 2, 40), (1, 3));
        assert_eq!(window(&[10, 10, 10, 10, 10], 0, 40), (0, 2));
        assert_eq!(window(&[10, 10, 10, 10, 10], 4, 40), (2, 4));
    }

    #[test]
    fn a_tab_wider_than_the_room_is_still_shown() {
        assert_eq!(window(&[30, 30], 1, 20), (1, 1));
    }
}
