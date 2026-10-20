//! The blocks of the conversation, as styled lines: what each kind of message looks like.

use velox_protocol::{ToolCall, ToolResult};

use crate::style::{Line, Role, Span, Style};

/// How many characters of a tool call's arguments are shown.
const ARGS_LIMIT: usize = 120;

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

/// A tool call: its name and what it was given.
pub(crate) fn tool_call(call: &ToolCall) -> Line {
    let args = call.args.to_string();
    let args = match args.char_indices().nth(ARGS_LIMIT) {
        Some((cut, _)) => format!("{}…", args.get(..cut).unwrap_or(&args)),
        None => args,
    };
    Line::new(vec![
        Span::new("▸ ", Style::of(Role::Muted)),
        Span::new(&call.name, Style::PLAIN.bold()),
        Span::new(&format!(" {args}"), Style::of(Role::Muted)),
    ])
    .with_hang(indent())
}

/// Why a tool call failed, in the first line of what it said.
pub(crate) fn tool_failure(result: &ToolResult) -> Line {
    let text = result.text();
    let reason = text.lines().next().unwrap_or("failed");
    Line::styled(&format!("  ✗ {reason}"), Style::of(Role::Error)).with_hang(indent())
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
    use serde_json::json;

    use super::*;

    #[test]
    fn a_multiline_message_is_marked_once_and_indented_after() {
        let lines = user("first\nsecond");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["> first", "  second"]
        );
    }

    #[test]
    fn long_tool_arguments_are_cut() {
        let call = ToolCall {
            id: "1".to_owned(),
            name: "shell".to_owned(),
            args: json!({ "command": "x".repeat(500) }),
        };

        let line = tool_call(&call);

        assert!(line.text().starts_with("▸ shell {\"command\":\"xxx"));
        assert!(line.text().ends_with('…'));
        assert!(line.width() < 140);
    }

    #[test]
    fn a_failed_tool_shows_the_first_line_of_why() {
        let line = tool_failure(&ToolResult::error("no such file\nat line 3"));

        assert_eq!(line.text(), "  ✗ no such file");
    }
}
