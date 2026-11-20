//! A tool call as the user sees it: a header saying what was called, a body of what it printed
//! after a blank line, and a marker for how it is going.
//!
//! A plugin may render the header and the body itself; without its lines, the header is the
//! tool's name and compact arguments and the body is the text of the result. The body is
//! shortened to its last lines, which is where a command says how it ended; the whole of it
//! goes to the pager.

use serde_json::Value;
use velox_protocol::{ContentBlock, DisplayLines, ToolCall, ToolResult};

use crate::style::{Line, Role, Span, Style};

/// How many lines of a body are shown; the rest is one keypress away in the pager.
const PREVIEW_LINES: usize = 6;

/// How many characters of a call's arguments the default header shows.
const ARGS_LIMIT: usize = 120;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The spinner's frame at `tick`.
pub(crate) fn spinner(tick: usize) -> &'static str {
    SPINNER.get(tick % SPINNER.len()).copied().unwrap_or("")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Running,
    Succeeded,
    Failed,
}

/// One tool call, from the moment it starts to the moment it is committed to the conversation.
pub(crate) struct Card {
    id: String,
    header: Vec<Line>,
    body: Vec<Line>,
    status: Status,
}

impl Card {
    /// A call that is about to run. `display` is the header its plugin rendered, if it did.
    pub(crate) fn started(call: &ToolCall, display: &DisplayLines) -> Self {
        Self {
            id: call.id.clone(),
            header: header(call, display),
            body: Vec::new(),
            status: Status::Running,
        }
    }

    /// The id of the call.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.status != Status::Running
    }

    /// Replaces the body with what the call has printed so far.
    pub(crate) fn progress(&mut self, output: &ToolResult, display: &DisplayLines) {
        self.body = body(output, display);
    }

    /// Ends the call with its result.
    pub(crate) fn finish(&mut self, result: &ToolResult, display: &DisplayLines) {
        self.status = if result.is_error {
            Status::Failed
        } else {
            Status::Succeeded
        };
        self.body = body(result, display);
    }

    /// The card as it is shown while it runs and in the conversation: the header and the last lines
    /// of the body, on a surface of its own with a row of padding above and below. `tick` moves the spinner of a running call,
    /// and `pager_key` is the key that shows the whole body, when there is one.
    pub(crate) fn preview(&self, tick: usize, pager_key: Option<&str>) -> Vec<Line> {
        let padding = Line::blank();
        std::iter::once(&padding)
            .chain(&self.shortened(tick, pager_key))
            .chain(std::iter::once(&padding))
            .map(framed)
            .collect()
    }

    fn shortened(&self, tick: usize, pager_key: Option<&str>) -> Vec<Line> {
        let hidden = self.body.len().saturating_sub(PREVIEW_LINES);
        let mut lines = self.header_lines(tick);
        if !self.body.is_empty() {
            lines.push(Line::blank());
        }
        if hidden > 0 {
            let more = match pager_key {
                Some(key) if self.is_finished() => format!(" ({key} shows all)"),
                _ => String::new(),
            };
            lines.push(indented(&Line::styled(
                &format!("… {hidden} earlier lines{more}"),
                Style::of(Role::Dim),
            )));
        }
        lines.extend(self.body.iter().skip(hidden).map(indented));
        lines
    }

    /// The whole card, for the pager.
    pub(crate) fn full(&self) -> Vec<Line> {
        let mut lines = self.header_lines(0);
        if !self.body.is_empty() {
            lines.push(Line::blank());
        }
        lines.extend(self.body.iter().map(indented));
        lines
    }

    fn header_lines(&self, tick: usize) -> Vec<Line> {
        let marker = match self.status {
            Status::Running => Span::new(spinner(tick), Style::of(Role::Accent)),
            Status::Succeeded => Span::new("✓", Style::of(Role::Success)),
            Status::Failed => Span::new("✗", Style::of(Role::Error)),
        };
        self.header
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let lead = if index == 0 {
                    marker.clone()
                } else {
                    Span::new(" ", Style::PLAIN)
                };
                let mut spans = vec![lead, Span::new(" ", Style::PLAIN)];
                spans.extend(line.spans.iter().cloned());
                Line::new(spans).with_hang(hang())
            })
            .collect()
    }
}

fn hang() -> Vec<Span> {
    vec![Span::new("  ", Style::PLAIN)]
}

/// `line` on the card's surface, with a space of padding before it.
fn framed(line: &Line) -> Line {
    let pad = || Span::new(" ", Style::PLAIN);
    let mut spans = vec![pad()];
    spans.extend(line.spans.iter().cloned());
    let mut hang = vec![pad()];
    hang.extend(line.hang.iter().cloned());
    Line::new(spans)
        .with_hang(hang)
        .with_image(line.image.clone())
        .on_surface()
}

/// `line` under the header's text.
fn indented(line: &Line) -> Line {
    let mut spans = hang();
    spans.extend(line.spans.iter().cloned());
    Line::new(spans)
        .with_hang(hang())
        .with_image(line.image.clone())
}

fn header(call: &ToolCall, display: &DisplayLines) -> Vec<Line> {
    match display {
        Some(lines) if !lines.is_empty() => lines.iter().map(Line::from_styled).collect(),
        Some(_) | None => vec![default_header(call)],
    }
}

/// The tool's name and what it was given, cut to a length that fits a line.
fn default_header(call: &ToolCall) -> Line {
    let args = compact(&call.args);
    let args = match args.char_indices().nth(ARGS_LIMIT) {
        Some((cut, _)) => format!("{}…", args.get(..cut).unwrap_or(&args)),
        None => args,
    };
    Line::new(vec![
        Span::new(&call.name, Style::of(Role::Accent).bold()),
        Span::new(&format!(" {args}"), Style::of(Role::Muted)),
    ])
}

/// Arguments on one line: the value alone when there is only one string, `key=value` pairs
/// otherwise.
fn compact(args: &Value) -> String {
    match args {
        Value::Object(fields) => match fields.iter().collect::<Vec<_>>().as_slice() {
            [(_, value @ Value::String(_))] => one_line(value),
            fields => fields
                .iter()
                .map(|(key, value)| format!("{key}={}", one_line(value)))
                .collect::<Vec<_>>()
                .join(" "),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            one_line(args)
        }
    }
}

/// `value` as text with no line break in it: a string as it is, anything else as JSON. Line
/// breaks inside a string show as `↵`.
fn one_line(value: &Value) -> String {
    match value {
        Value::String(text) => text.replace('\n', "↵"),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            value.to_string()
        }
    }
}

fn body(result: &ToolResult, display: &DisplayLines) -> Vec<Line> {
    if let Some(lines) = display {
        return lines.iter().map(Line::from_styled).collect();
    }
    let role = if result.is_error {
        Role::Error
    } else {
        Role::Muted
    };
    result
        .content
        .iter()
        .flat_map(|block| match block {
            ContentBlock::Text { text } => text
                .lines()
                .map(|line| Line::styled(line, Style::of(role)))
                .collect(),
            ContentBlock::Image(image) => vec![Line::image(image.clone())],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use velox_protocol::{StyledLine, ToolOutput};

    use super::*;
    use crate::style::Ink;
    use crate::theme::Theme;

    /// The key the pager is on in the tests.
    const PAGER: Option<&str> = Some("Ctrl+O");

    fn call(args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "1".to_owned(),
            name: "shell".to_owned(),
            args,
        }
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::text).collect()
    }

    fn output_of(lines: usize) -> ToolResult {
        let text: Vec<_> = (1..=lines).map(|n| format!("line {n}")).collect();
        ToolResult::success(ToolOutput::text(text.join("\n")))
    }

    #[test]
    fn a_finished_card_means_a_status_a_header_a_body_and_a_surface() {
        let mut card = Card::started(&call(json!({ "command": "ls" })), &None);
        card.finish(&output_of(2), &None);

        let lines = card.preview(0, PAGER);

        insta::assert_snapshot!(
            lines
                .iter()
                .map(Line::annotated)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn long_tool_arguments_are_cut() {
        let card = Card::started(&call(json!({ "command": "x".repeat(500) })), &None);

        let lines = card.shortened(0, PAGER);

        let header = lines.first().unwrap();
        assert!(header.text().starts_with("⠋ shell xxx"));
        assert!(header.text().ends_with('…'));
        assert!(header.width() < 140);
    }

    #[test]
    fn a_card_is_drawn_on_a_surface_edge_to_edge_with_padding() {
        let mut card = Card::started(&call(json!({})), &None);
        card.finish(&output_of(1), &None);

        let lines = card.preview(0, PAGER);

        assert!(lines.iter().all(|line| line.fill));
        let shown: Vec<_> = lines.iter().map(Line::text).collect();
        assert_eq!(
            shown[..3],
            [" ", " ✓ shell ", " "],
            "a row of padding, the header, the gap before the body"
        );
        assert_eq!(shown.last().unwrap(), " ", "and a row of padding after it");
        let body = &lines[3];
        assert_eq!(body.spans[0].style, Style::PLAIN.on_surface());
        let filled = body.to_ansi(&Theme::truecolour("surface = \"#010203\""));
        assert!(filled.contains("48;2;1;2;3m"), "{filled}");
        assert!(
            card.full().iter().all(|line| !line.fill),
            "the pager gets no background"
        );
    }

    #[test]
    fn arguments_are_shown_as_a_value_or_as_pairs() {
        let header = |args| Card::started(&call(args), &None).shortened(0, PAGER)[0].text();

        assert_eq!(header(json!({ "command": "ls\n-la" })), "⠋ shell ls↵-la");
        assert_eq!(
            header(json!({ "path": "a.rs", "offset": 3 })),
            "⠋ shell offset=3 path=a.rs"
        );
        assert_eq!(header(json!({})), "⠋ shell ");
        assert_eq!(header(json!("raw text")), "⠋ shell raw text");
    }

    #[test]
    fn a_plugins_lines_replace_the_default_header_and_body() {
        let mut card = Card::started(
            &call(json!({})),
            &Some(vec![
                StyledLine::plain("$ make"),
                StyledLine::plain("  -j4"),
            ]),
        );
        card.finish(&output_of(1), &Some(vec![StyledLine::plain("built")]));

        assert_eq!(
            text(&card.shortened(0, PAGER)),
            ["✓ $ make", "    -j4", "", "  built"]
        );
    }

    #[test]
    fn a_long_body_shows_its_last_lines_and_the_pager_has_all_of_them() {
        let mut card = Card::started(&call(json!({})), &None);
        card.finish(&output_of(10), &None);

        let preview = text(&card.shortened(0, PAGER));

        assert_eq!(
            preview.get(2).unwrap(),
            "  … 4 earlier lines (Ctrl+O shows all)"
        );
        assert_eq!(preview.last().unwrap(), "  line 10");
        assert_eq!(preview.len(), 1 + 1 + 1 + PREVIEW_LINES);
        assert_eq!(text(&card.full()).len(), 1 + 1 + 10);
    }

    #[test]
    fn the_pager_is_offered_by_the_key_it_is_on_and_not_at_all_when_it_has_none() {
        let mut card = Card::started(&call(json!({})), &None);
        card.finish(&output_of(10), &None);

        let rebound = text(&card.shortened(0, Some("Alt+P")));
        let unbound = text(&card.shortened(0, None));

        assert_eq!(
            rebound.get(2).unwrap(),
            "  … 4 earlier lines (Alt+P shows all)"
        );
        assert_eq!(unbound.get(2).unwrap(), "  … 4 earlier lines");
    }

    #[test]
    fn a_running_card_shows_the_tail_without_offering_the_pager() {
        let mut card = Card::started(&call(json!({})), &None);
        card.progress(&output_of(10), &None);

        let preview = text(&card.shortened(0, PAGER));

        assert_eq!(preview.get(2).unwrap(), "  … 4 earlier lines");
        assert!(!card.is_finished());
    }

    #[test]
    fn a_failed_call_is_marked_and_its_text_is_an_error() {
        let mut card = Card::started(&call(json!({})), &None);
        card.finish(&ToolResult::error("no such file"), &None);

        let lines = card.shortened(0, PAGER);

        assert_eq!(text(&lines), ["✗ shell ", "", "  no such file"]);
        assert_eq!(lines[2].spans[1].style.ink, Ink::Role(Role::Error));
        assert!(card.is_finished());
    }
}
