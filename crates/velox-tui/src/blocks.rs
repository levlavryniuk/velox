//! The blocks of the conversation, as styled lines: what each kind of message looks like.

use crate::style::{Line, Role, Span, Style};

fn indent() -> Vec<Span> {
    vec![Span::new("  ", Style::PLAIN)]
}

/// What the user typed, marked at its start.
pub(crate) fn user(text: &str) -> Vec<Line> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let marker = if index == 0 {
                Span::new("> ", Style::of(Role::Accent).bold())
            } else {
                Span::new("  ", Style::PLAIN)
            };
            Line::new(vec![marker, Span::new(line, Style::PLAIN)]).with_hang(indent())
        })
        .collect()
}

/// The model's reasoning, which is secondary to its answer.
pub(crate) fn thinking(text: &str) -> Line {
    Line::styled(text, Style::of(Role::Dim).italic()).with_hang(Vec::new())
}

/// Something went wrong that did not stop the run.
pub(crate) fn warning(text: &str) -> Line {
    Line::styled(&format!("warning: {text}"), Style::of(Role::Warning))
}

/// The run failed.
pub(crate) fn failure(text: &str) -> Line {
    Line::styled(&format!("error: {text}"), Style::of(Role::Error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_multiline_message_is_marked_once_and_indented_after() {
        let lines = user("first\nsecond");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["> first", "  second"]
        );
    }
}
