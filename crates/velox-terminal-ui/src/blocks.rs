//! The blocks of the conversation, as styled lines: what each kind of message looks like.

use velox_protocol::LoginNotice;

use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;

fn indent() -> Vec<Span> {
    vec![Span::new("  ", Style::PLAIN)]
}

/// What the user typed, marked at its start.
pub(crate) fn user(text: &str) -> Vec<Line> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let marker = if index == 0 {
                Span::new("> ", Style::part(Part::Prompt).bold())
            } else {
                Span::new("  ", Style::PLAIN)
            };
            Line::new(vec![marker, Span::new(line, Style::PLAIN)]).with_hang(indent())
        })
        .collect()
}

/// A steer the run has not taken yet: marked, and set apart from what has been said.
pub(crate) fn queued(text: &str) -> Vec<Line> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let marker = if index == 0 { "↳ " } else { "  " };
            Line::new(vec![
                Span::new(marker, Style::of(Role::Muted)),
                Span::new(line, Style::of(Role::Muted)),
            ])
            .with_hang(indent())
        })
        .collect()
}

/// The lines of an assistant answer, set under a marker that tells the answer from the tool
/// cards and reasoning around it. `marked` says whether the answer's marker has been placed: the
/// first line with text takes it, and every line is indented under it.
pub(crate) fn answer(lines: Vec<Line>, marked: &mut bool) -> Vec<Line> {
    lines
        .into_iter()
        .map(|line| {
            if line.width() == 0 {
                return line;
            }
            let lead = if std::mem::replace(marked, true) {
                Span::new("  ", Style::PLAIN)
            } else {
                Span::new("● ", Style::of(Role::Accent))
            };
            let mut spans = vec![lead];
            spans.extend(line.spans);
            let mut hang = indent();
            hang.extend(line.hang);
            Line::new(spans).with_hang(hang)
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

/// Something the user asked for was done.
pub(crate) fn notice(text: &str) -> Line {
    Line::styled(text, Style::of(Role::Muted))
}

/// A plugin left a notice for the agent. Its text is for the model, so only who it is from shows.
pub(crate) fn agent_notice(plugin: &str) -> Line {
    notice(&format!("· notice from {plugin}"))
}

/// What a provider says while the user logs in: the page to sign in at, a code to enter there,
/// or how it is going.
pub(crate) fn login(said: &LoginNotice) -> Vec<Line> {
    match said {
        LoginNotice::AuthUrl { url, instructions } => {
            let mut lines = vec![notice("Open this page to sign in:"), link(url)];
            lines.extend(instructions.as_deref().map(notice));
            lines
        }
        LoginNotice::DeviceCode { url, code } => vec![
            notice(&format!("Open {url} and enter this code:")),
            Line::styled(code, Style::of(Role::Accent).bold()),
        ],
        LoginNotice::Progress { message } => vec![notice(message)],
    }
}

fn link(url: &str) -> Line {
    Line::styled(url, Style::of(Role::Accent).underline())
}

/// The run was aborted.
pub(crate) fn aborted() -> Line {
    Line::styled("aborted", Style::of(Role::Muted))
}

/// The run failed.
pub(crate) fn failure(text: &str) -> Line {
    Line::styled(&format!("error: {text}"), Style::of(Role::Error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_user_typed_is_marked_with_the_prompt() {
        let lines = user("first\nsecond");

        insta::assert_snapshot!(
            lines
                .iter()
                .map(Line::annotated)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn an_answer_is_marked_once_and_indented_under_the_marker() {
        let mut marked = false;
        let first = answer(vec![Line::plain("one"), Line::blank()], &mut marked);
        let rest = answer(vec![Line::plain("two")], &mut marked);

        let text = |lines: &[Line]| lines.iter().map(Line::text).collect::<Vec<_>>();
        assert_eq!(text(&first), ["● one", ""]);
        assert_eq!(text(&rest), ["  two"]);
    }

    #[test]
    fn a_queued_steer_is_marked_like_a_message_but_muted() {
        let lines = queued("first\nsecond");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["↳ first", "  second"]
        );
    }

    #[test]
    fn a_multiline_message_is_marked_once_and_indented_after() {
        let lines = user("first\nsecond");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["> first", "  second"]
        );
    }
}
